//! SQLAlchemy's `tstring()`: an interpolation is a SQL element, which SQLAlchemy renders
//! into the SQL, or a Python value, which it sends as a bound parameter. Format specs and
//! conversions are ignored.

use std::path::Path;

use tstring_sql::SlotKind;

use super::rules::{
    self, Finding, IndexedPart, PartRef, RULE_CONVERSION_UNSUPPORTED, RULE_DICT_NEEDS_JSON_WRAPPER,
    RULE_FORMAT_SPEC_UNKNOWN, RULE_IN_CLAUSE, RULE_MULTI_STATEMENT, RULE_NESTED_TEMPLATE,
    content_subrange, interpolation_diagnostic, is_identifier_byte, location_range,
    remove_conversion_edit, template_diagnostic,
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
                Some(dict_needs_json_wrapper(path, interpolation))
            }
            // MySQL drivers expand a tuple parameter, others reject it.
            Finding::TupleLiteral(_) => None,
            Finding::InClause(interpolation, previous, next) => {
                (!is_sql_element(interpolation, module_context))
                    .then(|| in_clause(path, template, previous, interpolation, next))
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
    rules::resolve_expression_target(&interpolation.expression, module_context).is_some_and(
        |target| {
            target
                .strip_prefix("sqlalchemy")
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        },
    )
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

fn dict_needs_json_wrapper(path: &Path, interpolation: &InterpolationInfo) -> LintDiagnostic {
    interpolation_diagnostic(
        path,
        RULE_DICT_NEEDS_JSON_WRAPPER,
        LintSeverity::Error,
        "SQLAlchemy binds a dict as is, which the driver rejects; wrap it in literal(..., JSON)",
        interpolation,
        Some("sqlalchemy.literal(..., sqlalchemy.JSON)"),
        Some("dict"),
        vec![DiagnosticEdit {
            range: location_range(&interpolation.location),
            new_text: format!("literal({}, JSON)", interpolation.expression),
        }],
    )
}

/// `IN {x}` always fails, since SQLAlchemy binds one parameter where IN needs a list;
/// `IN ({x})` fails only when `x` is a list, so it is a warning.
fn in_clause(
    path: &Path,
    template: &TemplateStringInfo,
    previous: IndexedPart<'_>,
    interpolation: &InterpolationInfo,
    next: Option<IndexedPart<'_>>,
) -> LintDiagnostic {
    // The parentheses around `{x}` as ranges of the template content.
    let parentheses = match (previous.part, next) {
        (
            PartRef::Static(previous_text),
            Some(IndexedPart {
                part: PartRef::Static(next_text),
                content_start,
            }),
        ) => previous_text
            .trim_end()
            .strip_suffix('(')
            .zip(next_text.trim_start().strip_prefix(')'))
            .map(|(before_paren, _)| {
                let open = previous.content_start + before_paren.len();
                let close = content_start + next_text.len() - next_text.trim_start().len();
                (
                    (open, previous.content_start + previous_text.len()),
                    before_paren.ends_with(char::is_whitespace),
                    close,
                )
            }),
        _ => None,
    };
    let expression = interpolation.expression.trim();
    // The expression names the bind parameter only when it is a plain name.
    let suggested_edits = if is_identifier(expression) {
        let quote = if template.string_start.contains('"') {
            '\''
        } else {
            '"'
        };
        let mut edits = vec![DiagnosticEdit {
            range: location_range(&interpolation.location),
            new_text: format!(
                "bindparam({quote}{expression}{quote}, {expression}, expanding=True)"
            ),
        }];
        // The expanding parameter renders its own parentheses.
        if let Some(((open, open_end), spaced, close)) = parentheses {
            edits.push(DiagnosticEdit {
                range: content_subrange(template, open, open_end),
                new_text: if spaced {
                    String::new()
                } else {
                    " ".to_string()
                },
            });
            edits.push(DiagnosticEdit {
                range: content_subrange(template, close, close + 1),
                new_text: String::new(),
            });
        }
        edits
    } else {
        Vec::new()
    };
    let (severity, message) = if parentheses.is_some() {
        (
            LintSeverity::Warning,
            "SQLAlchemy binds the value as one parameter, so 'IN ({x})' fails for a list; use 'IN {bindparam(\"name\", values, expanding=True)}' for a list",
        )
    } else {
        (
            LintSeverity::Error,
            "SQLAlchemy binds the value as one parameter, which IN cannot expand into a list; use 'IN {bindparam(\"name\", values, expanding=True)}'",
        )
    };
    interpolation_diagnostic(
        path,
        RULE_IN_CLAUSE,
        severity,
        message,
        interpolation,
        Some("bindparam(..., expanding=True)"),
        None,
        suggested_edits,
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

fn is_identifier(expression: &str) -> bool {
    expression
        .bytes()
        .next()
        .is_some_and(|first| !first.is_ascii_digit())
        && expression.bytes().all(is_identifier_byte)
}
