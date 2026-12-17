//! SQLAlchemy's `tstring()`: an interpolation is a SQL element, which SQLAlchemy renders
//! into the SQL, or a Python value, which it sends as a bound parameter. Format specs and
//! conversions are ignored.

use std::path::Path;

use tstring_sql::SlotKind;

use super::rules::{
    self, Finding, IndexedPart, PartRef, RULE_CONVERSION_UNSUPPORTED, RULE_DICT_NEEDS_JSON_WRAPPER,
    RULE_FORMAT_SPEC_UNKNOWN, RULE_IN_CLAUSE, RULE_MULTI_STATEMENT, RULE_NESTED_TEMPLATE,
    interpolation_diagnostic, location_range, remove_conversion_edit, template_diagnostic,
};
use crate::TemplateStringInfo;
use crate::lint::{DiagnosticEdit, LintDiagnostic, LintSeverity};
use crate::parser::{InterpolationInfo, LanguageDetection, ModuleContext};

const SQLALCHEMY_SOURCE_OF_TRUTH: &str = "SQLAlchemy 2.1 (https://docs.sqlalchemy.org/en/21/changelog/migration_21.html#template-string-t-string-support-for-python-3-14)";

pub(super) fn lint_rules(
    path: &Path,
    template: &TemplateStringInfo,
    statement_count: Option<usize>,
    module_context: &ModuleContext,
) -> Vec<LintDiagnostic> {
    rules::findings(template, statement_count, module_context)
        .into_iter()
        .filter_map(|finding| match finding {
            Finding::Conversion(interpolation, conversion) => {
                Some(conversion_ignored(path, interpolation, conversion))
            }
            Finding::FormatSpec(interpolation, spec) => {
                Some(format_spec_ignored(path, interpolation, spec))
            }
            Finding::ExpressionTarget(interpolation, target) => (target
                == "string.templatelib.Template")
                .then(|| nested_template(path, template, interpolation)),
            // A dict literal is a plain value.
            Finding::DictLiteral(interpolation) => {
                Some(dict_needs_json_wrapper(path, interpolation, module_context))
            }
            // MySQL drivers expand a tuple parameter, others reject it.
            Finding::TupleLiteral(_) => None,
            Finding::InClause(interpolation, previous, _) => {
                (!is_sql_element(interpolation, module_context))
                    .then(|| in_clause(path, previous, interpolation))
            }
            Finding::MultiStatement => Some(multi_statement(path, template)),
        })
        .map(|mut diagnostic| {
            diagnostic.source_of_truth = Some(SQLALCHEMY_SOURCE_OF_TRUTH.to_string());
            diagnostic
        })
        .collect()
}

/// A SQL element may render as any SQL; any other interpolation is a value, or an element
/// that renders as a name, such as a mapped attribute.
pub(super) fn slot_kind(
    interpolation: &InterpolationInfo,
    module_context: &ModuleContext,
) -> SlotKind {
    if is_sql_element(interpolation, module_context) {
        SlotKind::Fragment
    } else {
        SlotKind::Unknown
    }
}

/// Whether the interpolation calls into SQLAlchemy, so is a SQL element rather than a value
/// that SQLAlchemy binds.
fn is_sql_element(interpolation: &InterpolationInfo, module_context: &ModuleContext) -> bool {
    rules::resolve_expression_target(&interpolation.expression, module_context)
        .is_some_and(|target| is_in_sqlalchemy(&target))
}

fn is_in_sqlalchemy(target: &str) -> bool {
    target
        .strip_prefix("sqlalchemy")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// How the module can write SQLAlchemy's `name`: the name it imports from SQLAlchemy,
/// else the name as an attribute of the `sqlalchemy` module it imports.
fn sqlalchemy_name(name: &str, module_context: &ModuleContext) -> Option<String> {
    let imports = &module_context.imports;
    let imported = imports
        .iter()
        .filter(|(_, target)| {
            is_in_sqlalchemy(target)
                && target
                    .rsplit_once('.')
                    .is_some_and(|(_, last)| last == name)
        })
        .map(|(local, _)| local.clone())
        .min();
    imported.or_else(|| {
        imports
            .iter()
            .filter(|(_, target)| *target == "sqlalchemy")
            .map(|(local, _)| format!("{local}.{name}"))
            .min()
    })
}

fn conversion_ignored(
    path: &Path,
    interpolation: &InterpolationInfo,
    conversion: &str,
) -> LintDiagnostic {
    let conversion_text = format!("!{conversion}");
    interpolation_diagnostic(
        path,
        RULE_CONVERSION_UNSUPPORTED,
        LintSeverity::Warning,
        format!(
            "SQLAlchemy ignores the conversion '{conversion_text}' and binds the value as is; remove the conversion"
        ),
        interpolation,
        None,
        Some(&conversion_text),
        remove_conversion_edit(interpolation, &conversion_text)
            .into_iter()
            .collect(),
    )
}

fn format_spec_ignored(
    path: &Path,
    interpolation: &InterpolationInfo,
    spec: &str,
) -> LintDiagnostic {
    let message = if spec == "i" {
        "SQLAlchemy ignores format specs, so ':i' binds the value instead of naming a table or column; interpolate a SQL element such as column(), table() or literal_column()".to_string()
    } else {
        format!("SQLAlchemy ignores format specs and binds the value as is; remove ':{spec}'")
    };
    interpolation_diagnostic(
        path,
        RULE_FORMAT_SPEC_UNKNOWN,
        LintSeverity::Warning,
        message,
        interpolation,
        None,
        Some(spec),
        Vec::new(),
    )
}

fn nested_template(
    path: &Path,
    template: &TemplateStringInfo,
    interpolation: &InterpolationInfo,
) -> LintDiagnostic {
    // The callable the template is passed to also wraps the nested t-string.
    let tstring = template.function_name.as_deref().filter(|_| {
        template.language_detection == Some(LanguageDetection::CalleeInference)
            && template.library.as_deref() == Some("sqlalchemy")
    });
    interpolation_diagnostic(
        path,
        RULE_NESTED_TEMPLATE,
        LintSeverity::Error,
        "SQLAlchemy binds a nested t-string as a parameter value, which the driver rejects; wrap it in tstring(...)",
        interpolation,
        Some("sqlalchemy.sql.elements.TString"),
        Some("string.templatelib.Template"),
        tstring
            .map(|tstring| DiagnosticEdit {
                range: location_range(&interpolation.location),
                new_text: format!("{tstring}({})", interpolation.expression),
            })
            .into_iter()
            .collect(),
    )
}

fn dict_needs_json_wrapper(
    path: &Path,
    interpolation: &InterpolationInfo,
    module_context: &ModuleContext,
) -> LintDiagnostic {
    // The fix writes names the module has imported.
    let suggested_edits = sqlalchemy_name("literal", module_context)
        .zip(sqlalchemy_name("JSON", module_context))
        .map(|(literal, json)| DiagnosticEdit {
            range: location_range(&interpolation.location),
            new_text: format!("{literal}({}, {json})", interpolation.expression),
        })
        .into_iter()
        .collect();
    interpolation_diagnostic(
        path,
        RULE_DICT_NEEDS_JSON_WRAPPER,
        LintSeverity::Error,
        "SQLAlchemy binds a dict as is, which the driver rejects; wrap it in literal(..., JSON)",
        interpolation,
        Some("sqlalchemy.literal(..., sqlalchemy.JSON)"),
        Some("dict"),
        suggested_edits,
    )
}

/// SQLAlchemy binds a value as one parameter and renders a SQL element as it is, so
/// `IN ({x})` fails when `x` is a list, and `IN {x}` runs only when `x` is an element that
/// renders its own parentheses, such as `select()` or an expanding `bindparam()`. The
/// interpolation does not show which, and no edit fits every value.
fn in_clause(
    path: &Path,
    previous: IndexedPart<'_>,
    interpolation: &InterpolationInfo,
) -> LintDiagnostic {
    let message = if matches!(previous.part, PartRef::Static(text) if text.trim_end().ends_with('('))
    {
        "SQLAlchemy binds the value as one parameter, so 'IN ({x})' fails for a list; for a list use 'IN {bindparam(\"name\", values, expanding=True)}'"
    } else {
        "SQLAlchemy binds a value as one parameter, so 'IN {x}' runs only when x is a SQL element that renders its own parentheses, such as select() or bindparam(\"name\", values, expanding=True)"
    };
    interpolation_diagnostic(
        path,
        RULE_IN_CLAUSE,
        LintSeverity::Warning,
        message,
        interpolation,
        Some("bindparam(..., expanding=True)"),
        None,
        Vec::new(),
    )
}

fn multi_statement(path: &Path, template: &TemplateStringInfo) -> LintDiagnostic {
    template_diagnostic(
        path,
        RULE_MULTI_STATEMENT,
        LintSeverity::Error,
        "SQLAlchemy executes one statement at a time; split into separate execute() calls",
        template,
        Some("single SQL statement"),
        Some("multiple SQL statements"),
    )
}
