//! SQLAlchemy's `tstring()`: an interpolation is a SQL element, which SQLAlchemy renders
//! into the SQL, or a Python value, which it sends as a bound parameter. Format specs and
//! conversions are ignored.

use std::path::Path;

use tstring_sql::{EnclosingToken, InOperand, ParsedSql, SlotKind, SqlDialect};

use super::rules::{
    self, Finding, RULE_CONVERSION_UNSUPPORTED, RULE_DICT_NEEDS_JSON_WRAPPER,
    RULE_FORMAT_SPEC_UNKNOWN, RULE_IN_CLAUSE, RULE_MULTI_STATEMENT, RULE_NESTED_TEMPLATE,
    RULE_STATIC_PLACEHOLDER, interpolation_diagnostic, location_range, remove_conversion_edit,
    span_diagnostic, template_diagnostic,
};
use crate::TemplateStringInfo;
use crate::lint::{DiagnosticEdit, LintDiagnostic, LintSeverity};
use crate::parser::{BoundValue, InterpolationInfo, LanguageDetection, ModuleContext, Scalars};

const SQLALCHEMY_SOURCE_OF_TRUTH: &str = "SQLAlchemy 2.1 (https://docs.sqlalchemy.org/en/21/changelog/migration_21.html#template-string-t-string-support-for-python-3-14)";

pub(super) fn lint_rules(
    path: &Path,
    dialect: SqlDialect,
    template: &TemplateStringInfo,
    parsed: Option<&ParsedSql>,
    module_context: &ModuleContext,
) -> Vec<LintDiagnostic> {
    rules::findings(template, parsed)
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
            // psycopg2, PostgreSQL's default driver, writes values into the SQL.
            Finding::ConstantPosition(..) => None,
            Finding::InClause(interpolation, operand) => {
                (!is_sql_element(interpolation)).then(|| in_clause(path, interpolation, operand))
            }
            // A SQL element renders its SQL there as written.
            Finding::InToken(interpolation, token) => {
                (!is_sql_element(interpolation))
                    .then(|| interpolation_in_token(path, dialect, interpolation, token))
            }
            Finding::MultiStatement => Some(multi_statement(path, dialect, template)),
            Finding::StaticPlaceholder(placeholder) => Some(span_diagnostic(
                path,
                RULE_STATIC_PLACEHOLDER,
                LintSeverity::Error,
                format!(
                    "SQLAlchemy sends '{}' as written and binds only interpolations, so the driver rejects it or reads another value; interpolate the value instead",
                    placeholder.text
                ),
                template,
                &placeholder.span,
            )),
        })
        .map(|mut diagnostic| {
            diagnostic.source_of_truth = Some(SQLALCHEMY_SOURCE_OF_TRUTH.to_string());
            diagnostic
        })
        .collect()
}

/// A name holds what the module binds it to: a builtin scalar, or what each expression
/// assigned to it renders as, where SQL text may be any clause. Bindings that disagree, or
/// one the module does not show, leave it any element.
pub(super) fn slot_kind(interpolation: &InterpolationInfo, dialect: SqlDialect) -> SlotKind {
    let value_kind = |scalars| value_kind(scalars, dialect);
    let Some(values) = &interpolation.bound_values else {
        return expression_kind(
            &interpolation.expression,
            interpolation.import_target.as_deref(),
            value_kind,
        );
    };
    values
        .iter()
        .map(|value| match value {
            BoundValue::Expression {
                expression,
                import_target,
            } => match expression_kind(expression, import_target.as_deref(), value_kind) {
                SlotKind::Fragment => SlotKind::Element,
                kind => kind,
            },
            BoundValue::Scalar(scalars) => value_kind(*scalars),
        })
        .reduce(
            |kind, other| match (value_scalars(kind), value_scalars(other)) {
                _ if kind == other => kind,
                (Some(scalars), Some(others)) => value_kind(scalars | others),
                _ => SlotKind::Element,
            },
        )
        .unwrap_or(SlotKind::Element)
}

/// What a Python value becomes: a bound parameter, or `NULL` for `None`. Drivers that
/// write values into the SQL, as psycopg2 and the MySQL drivers do, write a number or a
/// string in place of the parameter.
fn value_kind(scalars: Scalars, dialect: SqlDialect) -> SlotKind {
    match scalars {
        Scalars { none: true, .. } => SlotKind::Unknown,
        _ if runs_on_sqlite3_only(dialect) => SlotKind::Value,
        Scalars {
            number: true,
            string: true,
            ..
        } => SlotKind::ValueOrLiteral,
        Scalars { number: true, .. } => SlotKind::ValueOrNumber,
        Scalars { string: true, .. } => SlotKind::ValueOrString,
        _ => SlotKind::Value,
    }
}

/// The scalars a value `value_kind` gives `kind` may be; any of them, `None` too, for
/// [`SlotKind::Unknown`], which an element may be as well.
fn value_scalars(kind: SlotKind) -> Option<Scalars> {
    match kind {
        SlotKind::Value => Some(Scalars::default()),
        SlotKind::ValueOrNumber => Some(Scalars::NUMBER),
        SlotKind::ValueOrString => Some(Scalars::STRING),
        SlotKind::ValueOrLiteral => Some(Scalars::NUMBER | Scalars::STRING),
        SlotKind::Unknown => Some(Scalars::NUMBER | Scalars::STRING | Scalars::NONE),
        _ => None,
    }
}

/// An element made from SQL text renders as that text and a `func` call as a call; any
/// other SQLAlchemy element renders as one value, name, `FROM` item, or parenthesized
/// subquery or list, and a Python literal binds as a value. A name, an attribute or another
/// call may hold any element, such as the `text()` or `tstring()` clauses a statement is
/// composed from.
fn expression_kind(
    expression: &str,
    import_target: Option<&str>,
    value_kind: impl Fn(Scalars) -> SlotKind,
) -> SlotKind {
    let target = match rules::resolve_expression_target(expression, import_target) {
        Some(target) if rules::is_within(&target, "sqlalchemy") => target,
        // A nested template, such as `{t'AND ...'}`, is SQL text.
        Some(target) if target == "string.templatelib.Template" => return SlotKind::Element,
        _ => return python_literal(expression).map_or(SlotKind::Element, value_kind),
    };
    let (module, name) = target.rsplit_once('.').unwrap_or_default();
    if matches!(
        module,
        "sqlalchemy" | "sqlalchemy.sql" | "sqlalchemy.sql.expression" | "sqlalchemy.sql.elements"
    ) && matches!(
        name,
        "text" | "TextClause" | "tstring" | "TString" | "literal_column"
    ) {
        SlotKind::Fragment
    } else if [
        "sqlalchemy.func",
        "sqlalchemy.sql.func",
        "sqlalchemy.sql.expression.func",
        "sqlalchemy.sql.functions",
    ]
    .iter()
    .any(|module| rules::is_within(&target, module))
    {
        SlotKind::Call
    } else {
        SlotKind::Unknown
    }
}

/// The scalars of the expression when it is a Python literal, which SQLAlchemy binds as a
/// value: a signed number, `True` or `False`, a string, `None`, or a display or
/// comprehension, which is none of them.
fn python_literal(expression: &str) -> Option<Scalars> {
    Some(match rules::expression_kind(expression)? {
        "integer" | "float" | "true" | "false" => Scalars::NUMBER,
        "string" | "concatenated_string" => Scalars::STRING,
        "none" => Scalars::NONE,
        "list"
        | "list_comprehension"
        | "dictionary"
        | "dictionary_comprehension"
        | "set"
        | "set_comprehension"
        | "tuple" => Scalars::default(),
        _ => return None,
    })
}

/// Whether SQLAlchemy runs the dialect's SQL only through sqlite3 or drivers built on it,
/// such as aiosqlite, which execute one statement per call and bind each value as a
/// parameter. Other dialects have drivers that run several statements in a call and write
/// values into the SQL, such as mysqlclient for MySQL and psycopg2 for PostgreSQL, or are
/// not known to lack them, so what fails there depends on the driver.
fn runs_on_sqlite3_only(dialect: SqlDialect) -> bool {
    dialect == SqlDialect::Sqlite
}

/// Whether the interpolation calls into SQLAlchemy, or is a name the module binds only to
/// such calls, so is a SQL element rather than a value that SQLAlchemy binds.
fn is_sql_element(interpolation: &InterpolationInfo) -> bool {
    let calls_sqlalchemy = |expression: &str, import_target: &Option<String>| {
        rules::resolve_expression_target(expression, import_target.as_deref())
            .is_some_and(|target| rules::is_within(&target, "sqlalchemy"))
    };
    match &interpolation.bound_values {
        Some(values) => values.iter().all(|value| {
            matches!(value, BoundValue::Expression { expression, import_target }
                if calls_sqlalchemy(expression, import_target))
        }),
        None => calls_sqlalchemy(&interpolation.expression, &interpolation.import_target),
    }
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
    let suggested_edits = rules::imported_name("sqlalchemy.literal", module_context)
        .zip(rules::imported_name("sqlalchemy.JSON", module_context))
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
fn in_clause(path: &Path, interpolation: &InterpolationInfo, operand: InOperand) -> LintDiagnostic {
    let message = match operand {
        InOperand::ListItem => {
            "SQLAlchemy binds the value as one parameter, so 'IN ({x})' fails for a list; for a list use 'IN {bindparam(\"name\", values, expanding=True)}'"
        }
        InOperand::Whole => {
            "SQLAlchemy binds a value as one parameter, so 'IN {x}' runs only when x is a SQL element that renders its own parentheses, such as select() or bindparam(\"name\", values, expanding=True)"
        }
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

/// The database reads the placeholder of a bound value as part of the token around it, so
/// the value is never used, and sqlite3 rejects the parameter the SQL does not take, in a
/// comment too, where the value is meant to be unused. Drivers that write values into the
/// SQL write a number there that runs, and run a comment.
fn interpolation_in_token(
    path: &Path,
    dialect: SqlDialect,
    interpolation: &InterpolationInfo,
    token: EnclosingToken,
) -> LintDiagnostic {
    let sqlite3 = runs_on_sqlite3_only(dialect);
    let unless = if sqlite3 {
        ""
    } else {
        ", unless the driver writes values into the SQL, as PyMySQL and psycopg2 do, and the value is a number"
    };
    let message = match token {
        EnclosingToken::Comment => format!(
            "SQLAlchemy still binds the value as a parameter, which {} when the SQL does not use it; remove it from the comment",
            if sqlite3 {
                "sqlite3 rejects"
            } else {
                "drivers such as sqlite3 reject"
            }
        ),
        EnclosingToken::Name => format!(
            "SQLAlchemy binds the value as a parameter, which the database reads as part of the name it is glued to{unless}; interpolate a SQL element such as table() or literal_column() for the whole name"
        ),
        _ => {
            let hint = match token {
                EnclosingToken::QuotedIdentifier => {
                    "interpolate a SQL element such as column() or table() without the quotes"
                }
                _ => "pass the whole string as the value",
            };
            format!(
                "SQLAlchemy binds the value as a parameter, which the database does not substitute inside {}{unless}; {hint}",
                rules::token_name(token)
            )
        }
    };
    interpolation_diagnostic(
        path,
        rules::in_token_rule(token),
        if sqlite3 {
            LintSeverity::Error
        } else {
            LintSeverity::Warning
        },
        message,
        interpolation,
        None,
        None,
        Vec::new(),
    )
}

/// SQLAlchemy sends the statements to the driver in one call.
fn multi_statement(
    path: &Path,
    dialect: SqlDialect,
    template: &TemplateStringInfo,
) -> LintDiagnostic {
    let (severity, message) = if runs_on_sqlite3_only(dialect) {
        (
            LintSeverity::Error,
            "SQLAlchemy sends the statements in one call, and sqlite3 executes one statement at a time; split into separate execute() calls",
        )
    } else {
        (
            LintSeverity::Warning,
            "SQLAlchemy sends the statements in one call, which drivers such as PyMySQL, asyncpg and sqlite3 reject; split into separate execute() calls",
        )
    };
    template_diagnostic(
        path,
        RULE_MULTI_STATEMENT,
        severity,
        message,
        template,
        Some("single SQL statement"),
        Some("multiple SQL statements"),
    )
}

#[cfg(test)]
mod tests {
    use super::python_literal;

    #[test]
    fn python_literals_follow_the_grammar() {
        for (expression, literal) in [
            ("1", true),
            ("-1.5", true),
            ("'a'", true),
            ("rb'a'", true),
            ("f'{x}'", true),
            ("'a' 'b'", true),
            ("[1, 2]", true),
            ("{'a': 1}", true),
            ("(1, 2)", true),
            ("((1, 2))", true),
            ("None", true),
            ("x", false),
            ("-x", false),
            ("(x)", false),
            ("users.c.id", false),
            ("f(x)", false),
            ("1 + x", false),
            ("- -1", true),
            ("(-1)", true),
            ("'a(b)'", true),
            ("[f(x)]", true),
        ] {
            assert_eq!(
                python_literal(expression).is_some(),
                literal,
                "{expression}"
            );
        }
    }
}
