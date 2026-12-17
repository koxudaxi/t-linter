use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;
use tstring_sql::{ConstantPosition, EnclosingToken, InOperand, ParsedSql, SlotKind};
use tstring_syntax::InterpolationTypeRequirement;

use super::catalog::{CachedSqlCatalog, SqlCatalogQuery};
use super::rules::{
    self, Finding, RULE_COMPOSABLE_SPEC_MISMATCH, RULE_CONVERSION_UNSUPPORTED,
    RULE_DICT_NEEDS_JSON_WRAPPER, RULE_FORMAT_SPEC_UNKNOWN, RULE_IN_CLAUSE, RULE_MULTI_STATEMENT,
    RULE_PARAMETER_NOT_ALLOWED, RULE_STATIC_PLACEHOLDER, RULE_TUPLE_PARAMETER,
    interpolation_diagnostic, interpolation_raw_subrange, location_range, remove_conversion_edit,
    span_diagnostic, template_diagnostic,
};
use crate::lint::{DiagnosticEdit, LintDiagnostic, LintSeverity};
use crate::parser::ModuleContext;
use crate::project_config::SqlConfig;
use crate::{TemplatePart, TemplateStringInfo};

pub const TESTED_PSYCOPG_VERSION_RANGE: &str = "3.3.0..=3.3";

const PSYCOPG_TYPE_MAP: &str = include_str!("manifests/psycopg.tmap.toml");
const TOP_SPEC_KEY: &str = "top";

#[derive(Debug, Deserialize)]
struct PsycopgTypeMap {
    #[serde(rename = "param-accepts")]
    param_accepts: std::collections::BTreeMap<String, TypeMapEntry>,
    #[serde(rename = "spec-accepts")]
    spec_accepts: std::collections::BTreeMap<String, TypeMapEntry>,
}

#[derive(Debug, Deserialize)]
struct TypeMapEntry {
    #[serde(rename = "type")]
    python_type: String,
    #[allow(dead_code)]
    imports: Option<Vec<String>>,
}

pub(super) fn lint_rules(
    path: &Path,
    template: &TemplateStringInfo,
    parsed: Option<&ParsedSql>,
    module_context: &ModuleContext,
    server_params: bool,
    runs: bool,
) -> Vec<LintDiagnostic> {
    rules::findings(template, parsed)
        .into_iter()
        .filter_map(|finding| match finding {
            Finding::Conversion(interpolation, conversion) => {
                Some(conversion_unsupported(path, interpolation, conversion))
            }
            Finding::FormatSpec(interpolation, spec) => (!is_known_format_spec(spec))
                .then(|| format_spec_unknown(path, interpolation, spec)),
            Finding::ExpressionTarget(interpolation, target) => {
                let expected_spec = composable_expected_spec(&target)?;
                (interpolation.format_spec.trim() != expected_spec)
                    .then(|| composable_spec_mismatch(path, interpolation, expected_spec, &target))
            }
            Finding::DictLiteral(interpolation) => is_plain_parameter(interpolation)
                .then(|| dict_needs_json_wrapper(path, interpolation, module_context)),
            Finding::TupleLiteral(interpolation) => {
                is_plain_parameter(interpolation).then(|| tuple_parameter(path, interpolation))
            }
            // PostgreSQL rejects `IN {x}` for any parameter, which the SQL parse reports.
            Finding::InClause(interpolation, operand) => (operand == InOperand::ListItem
                && is_plain_parameter(interpolation))
            .then(|| in_clause(path, interpolation)),
            Finding::InToken(interpolation, token) => {
                interpolation_in_token(path, interpolation, token, server_params)
            }
            Finding::ConstantPosition(interpolation, position) => (slot_kind(
                interpolation,
                server_params,
            ) == SlotKind::Value)
                .then(|| parameter_not_allowed(path, interpolation, position)),
            // psycopg sends SQL without bound parameters, such as `sql.as_string()` makes, with
            // the simple query protocol, which runs every statement in it.
            Finding::MultiStatement => template
                .parts
                .iter()
                .any(|part| {
                    matches!(part, TemplatePart::Interpolation(interpolation)
                        if slot_kind(interpolation, server_params) == SlotKind::Value)
                })
                .then(|| multi_statement(path, template)),
            // `sql.as_string()` makes SQL text that another call may bind.
            Finding::StaticPlaceholder(placeholder) => runs.then(|| {
                span_diagnostic(
                    path,
                    RULE_STATIC_PLACEHOLDER,
                    LintSeverity::Error,
                    format!(
                        "psycopg sends '{}' as written and makes parameters only from interpolations, so PostgreSQL rejects it or reads another value; interpolate the value instead",
                        placeholder.text
                    ),
                    template,
                    &placeholder.span,
                )
            }),
        })
        .map(|mut diagnostic| {
            diagnostic.source_of_truth = Some(psycopg_source_of_truth());
            diagnostic
        })
        .collect()
}

pub(super) fn interpolation_type_requirements(
    template: &TemplateStringInfo,
    config: &SqlConfig,
    catalog: Option<(&SqlCatalogQuery, &CachedSqlCatalog)>,
) -> Vec<InterpolationTypeRequirement> {
    let mut requirements = Vec::new();
    for part in &template.parts {
        let TemplatePart::Interpolation(interpolation) = part else {
            continue;
        };
        let spec = interpolation.format_spec.trim();
        // The catalog describes the interpolations that the query sends as parameters.
        let catalog_type = catalog.and_then(|(query, entry)| {
            let index = query
                .parameter_interpolation_indices
                .iter()
                .position(|index| *index == interpolation.interpolation_index)?;
            let param = entry.params.get(index)?;
            Some((index + 1, param.type_name.as_str()))
        });
        let expected_type = catalog_type
            .map(|(_, type_name)| expected_type_for_pg_type(type_name))
            .unwrap_or_else(|| expected_type_for_spec(spec, config));
        let expected_description = if let Some((index, type_name)) = catalog_type {
            format!("PostgreSQL parameter {index} ({type_name})")
        } else {
            match spec {
                "i" => "psycopg format spec ':i'",
                "q" => "psycopg format spec ':q'",
                "l" => "psycopg format spec ':l'",
                "s" => "psycopg format spec ':s'",
                "b" => "psycopg format spec ':b'",
                "t" => "psycopg format spec ':t'",
                _ => "psycopg SQL parameter",
            }
            .to_string()
        };
        requirements.push(InterpolationTypeRequirement::new(
            interpolation.interpolation_index,
            expected_type,
            expected_description,
        ));
    }
    requirements
}

fn expected_type_for_spec(spec: &str, config: &SqlConfig) -> String {
    let entry_key = match spec {
        "i" | "q" => spec,
        "s" | "b" | "t" | "l" => spec,
        _ => TOP_SPEC_KEY,
    };
    let mut expected_type = type_map_entry(entry_key)
        .or_else(|| type_map_entry(TOP_SPEC_KEY))
        .map(|entry| entry.python_type.clone())
        .unwrap_or_else(|| "object".to_string());
    if entry_key != "i" && entry_key != "q" {
        extend_union(&mut expected_type, &config.extra_param_types);
    }
    expected_type
}

fn type_map_entry(key: &str) -> Option<&'static TypeMapEntry> {
    type_map().and_then(|type_map| type_map.spec_accepts.get(key))
}

fn param_type_map_entry(type_name: &str) -> Option<&'static TypeMapEntry> {
    let normalized = normalize_pg_type_name(type_name);
    type_map().and_then(|type_map| {
        type_map
            .param_accepts
            .iter()
            .find(|(key, _)| param_key_matches(key, &normalized))
            .map(|(_, entry)| entry)
            .or_else(|| type_map.param_accepts.get("default"))
    })
}

fn type_map() -> Option<&'static PsycopgTypeMap> {
    static TYPE_MAP: OnceLock<Option<PsycopgTypeMap>> = OnceLock::new();
    TYPE_MAP
        .get_or_init(|| toml::from_str(PSYCOPG_TYPE_MAP).ok())
        .as_ref()
}

fn expected_type_for_pg_type(type_name: &str) -> String {
    param_type_map_entry(type_name)
        .map(|entry| entry.python_type.clone())
        .unwrap_or_else(|| "object".to_string())
}

fn normalize_pg_type_name(type_name: &str) -> String {
    type_name
        .trim()
        .trim_matches('"')
        .rsplit('.')
        .next()
        .unwrap_or(type_name)
        .to_ascii_lowercase()
}

fn param_key_matches(key: &str, type_name: &str) -> bool {
    if key == "default" {
        return false;
    }
    if key == "_*" {
        return type_name.starts_with('_');
    }
    key.split('|').any(|part| part.trim() == type_name)
}

/// psycopg sends `{x}`, `:s`, `:b` and `:t` as bound parameters with `server_params`, else
/// writes them into the SQL as literals, as it always writes `:l`; `:i` is a quoted name and
/// `:q` SQL text.
pub(super) fn slot_kind(
    interpolation: &crate::parser::InterpolationInfo,
    server_params: bool,
) -> SlotKind {
    match interpolation.format_spec.trim() {
        "" | "s" | "b" | "t" if server_params => SlotKind::Value,
        "" | "s" | "b" | "t" | "l" => SlotKind::Literal,
        "i" => SlotKind::Identifier,
        "q" => SlotKind::Fragment,
        _ => SlotKind::Unknown,
    }
}

/// Whether `execute()` sends the interpolation to the server as a bound parameter.
pub(super) fn is_server_parameter(interpolation: &crate::parser::InterpolationInfo) -> bool {
    slot_kind(interpolation, true) == SlotKind::Value
}

fn extend_union(expected_type: &mut String, extra_param_types: &[String]) {
    for extra_type in extra_param_types.iter().map(|value| value.trim()) {
        if extra_type.is_empty() || union_contains_type(expected_type, extra_type) {
            continue;
        }
        expected_type.push_str(" | ");
        expected_type.push_str(extra_type);
    }
}

fn union_contains_type(union: &str, needle: &str) -> bool {
    union.split('|').map(str::trim).any(|part| part == needle)
}

fn is_known_format_spec(spec: &str) -> bool {
    matches!(spec, "s" | "b" | "t" | "i" | "l" | "q")
}

fn is_plain_parameter(interpolation: &crate::parser::InterpolationInfo) -> bool {
    !matches!(interpolation.format_spec.trim(), "i" | "l" | "q")
}

fn composable_expected_spec(target: &str) -> Option<&'static str> {
    if matches!(target, "psycopg.sql.Identifier") {
        Some("i")
    } else if matches!(
        target,
        "psycopg.sql.SQL" | "psycopg.sql.Composed" | "string.templatelib.Template"
    ) {
        Some("q")
    } else if matches!(target, "psycopg.sql.Literal") {
        Some("l")
    } else {
        None
    }
}

fn conversion_unsupported(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
    conversion: &str,
) -> LintDiagnostic {
    let conversion_text = format!("!{conversion}");
    let suggested_edits = remove_conversion_edit(interpolation, &conversion_text)
        .into_iter()
        .collect();
    interpolation_diagnostic(
        path,
        RULE_CONVERSION_UNSUPPORTED,
        LintSeverity::Error,
        "psycopg rejects conversions in SQL templates (raises TypeError); remove the conversion",
        interpolation,
        None,
        Some(&conversion_text),
        suggested_edits,
    )
}

fn format_spec_unknown(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
    spec: &str,
) -> LintDiagnostic {
    interpolation_diagnostic(
        path,
        RULE_FORMAT_SPEC_UNKNOWN,
        LintSeverity::Error,
        format!("format spec '{spec}' is not supported by psycopg (allowed: s, b, t, i, l, q)"),
        interpolation,
        Some("s | b | t | i | l | q"),
        Some(spec),
        Vec::new(),
    )
}

fn composable_spec_mismatch(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
    expected_spec: &str,
    found_type: &str,
) -> LintDiagnostic {
    let expected_type = match expected_spec {
        "i" => "format spec ':i'",
        "q" => "format spec ':q'",
        "l" => "format spec ':l'",
        _ => "matching psycopg format spec",
    };
    let mut suggested_edits = Vec::new();
    if let Some(edit) = replace_format_spec_edit(interpolation, expected_spec) {
        suggested_edits.push(edit);
    }
    interpolation_diagnostic(
        path,
        RULE_COMPOSABLE_SPEC_MISMATCH,
        LintSeverity::Error,
        format!("{found_type} requires format spec ':{expected_spec}'"),
        interpolation,
        Some(expected_type),
        Some(found_type),
        suggested_edits,
    )
}

fn dict_needs_json_wrapper(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
    module_context: &ModuleContext,
) -> LintDiagnostic {
    // `import psycopg` loads `psycopg.types.json`.
    let suggested_edits = rules::imported_name("psycopg.types.json.Json", module_context)
        .map(|json| DiagnosticEdit {
            range: location_range(&interpolation.location),
            new_text: format!("{json}({})", interpolation.expression),
        })
        .into_iter()
        .collect();
    interpolation_diagnostic(
        path,
        RULE_DICT_NEEDS_JSON_WRAPPER,
        LintSeverity::Error,
        "dict is not adapted by psycopg; wrap it in psycopg.types.json.Json or Jsonb",
        interpolation,
        Some("psycopg.types.json.Json | psycopg.types.json.Jsonb"),
        Some("dict"),
        suggested_edits,
    )
}

/// psycopg sends a tuple as a composite value, which a composite, point or range target
/// accepts, so a list does not fit every use.
fn tuple_parameter(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
) -> LintDiagnostic {
    interpolation_diagnostic(
        path,
        RULE_TUPLE_PARAMETER,
        LintSeverity::Warning,
        "tuple is not a general psycopg parameter; use a list",
        interpolation,
        Some("list"),
        Some("tuple"),
        Vec::new(),
    )
}

/// psycopg binds `{x}` as one parameter, so `IN ({x})` runs for a scalar and fails for a
/// list, which takes `= ANY({x})`; no edit fits both.
fn in_clause(path: &Path, interpolation: &crate::parser::InterpolationInfo) -> LintDiagnostic {
    interpolation_diagnostic(
        path,
        RULE_IN_CLAUSE,
        LintSeverity::Warning,
        "'IN ({x})' does not work with a list parameter; use '= ANY({x})' with a list",
        interpolation,
        Some("list usable with = ANY(...)"),
        None,
        Vec::new(),
    )
}

/// PostgreSQL reads what psycopg writes for the interpolation as part of the token around
/// it. A parameter there is text, or part of a name, so the value is never used, and
/// PostgreSQL rejects a parameter whose type it cannot tell, such as a str: in a comment,
/// where the value is meant to be unused, only that fails. A literal or a name that psycopg
/// quotes ends a token that the same quote closes, or a name it is glued to: `:l` quotes a
/// str but not a number, `:i` every name.
fn interpolation_in_token(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
    token: EnclosingToken,
    server_params: bool,
) -> Option<LintDiagnostic> {
    let inside = rules::token_name(token);
    let (severity, message) = match (slot_kind(interpolation, server_params), token) {
        (SlotKind::Value, EnclosingToken::Name) => (
            LintSeverity::Error,
            "psycopg sends the value as a parameter, which PostgreSQL reads as part of the name it is glued to, so the value is never used; interpolate the whole name with ':i'".to_string(),
        ),
        (SlotKind::Literal, EnclosingToken::Name) => (
            LintSeverity::Warning,
            "psycopg writes a str as a literal in single quotes, which end the name it is glued to; interpolate the whole name with ':i'".to_string(),
        ),
        (SlotKind::Identifier, EnclosingToken::Name) => (
            LintSeverity::Warning,
            "':i' writes the name in double quotes, which end the name it is glued to, so the rest is another name, such as an alias; interpolate the whole name with ':i'".to_string(),
        ),
        (SlotKind::Value, EnclosingToken::Comment) => (
            LintSeverity::Warning,
            "psycopg still sends the value as a parameter, which PostgreSQL rejects when it cannot tell its type, such as for a str; remove it from the comment".to_string(),
        ),
        (SlotKind::Value, _) => {
            let hint = match token {
                EnclosingToken::QuotedIdentifier => "use ':i' without the quotes for a name",
                EnclosingToken::DollarQuotedString => "use ':l' to write the value into it",
                _ => "pass the whole string as the value, or join the parts with ||",
            };
            (
                LintSeverity::Error,
                format!(
                    "psycopg sends the value as a parameter, which PostgreSQL does not substitute inside {inside}; {hint}"
                ),
            )
        }
        (SlotKind::Literal, EnclosingToken::String) => (
            LintSeverity::Warning,
            "psycopg writes a str as a literal in single quotes, which end the string literal; join the parts with ||".to_string(),
        ),
        (SlotKind::Identifier, EnclosingToken::QuotedIdentifier) => (
            LintSeverity::Error,
            "':i' writes the name in double quotes, which end the quoted identifier; remove the quotes around it".to_string(),
        ),
        _ => return None,
    };
    Some(interpolation_diagnostic(
        path,
        rules::in_token_rule(token),
        severity,
        message,
        interpolation,
        None,
        None,
        Vec::new(),
    ))
}

/// PostgreSQL takes a bound parameter only where its parse analysis gives it a type, so a
/// statement it does not plan and a typed literal, which is a quoted string, reject one;
/// psycopg2 wrote the value into the SQL there. No edit fits every value: `:l` writes
/// `NULL` for `None`, and an `INTERVAL` takes a number of units only in a string.
fn parameter_not_allowed(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
    position: ConstantPosition,
) -> LintDiagnostic {
    let message = match position {
        ConstantPosition::Statement => {
            "PostgreSQL takes bound parameters only in SELECT, VALUES, INSERT, UPDATE, DELETE and MERGE, and in statements that run one, such as EXPLAIN, so it rejects the value psycopg sends as one here; write the value into the SQL with ':l'"
        }
        ConstantPosition::TypedLiteral => {
            "PostgreSQL takes only a quoted string after a type name such as INTERVAL or DATE, so it rejects the value psycopg sends as a parameter there; cast the parameter, as in CAST({x} AS date), or multiply it, as in {x} * INTERVAL '1 day'"
        }
    };
    interpolation_diagnostic(
        path,
        RULE_PARAMETER_NOT_ALLOWED,
        LintSeverity::Error,
        message,
        interpolation,
        None,
        None,
        Vec::new(),
    )
}

fn multi_statement(path: &Path, template: &TemplateStringInfo) -> LintDiagnostic {
    template_diagnostic(
        path,
        RULE_MULTI_STATEMENT,
        LintSeverity::Error,
        "PostgreSQL rejects more than one statement in a query with bound parameters; split into separate execute() calls",
        template,
        Some("single SQL statement"),
        Some("multiple SQL statements"),
    )
}

fn replace_format_spec_edit(
    interpolation: &crate::parser::InterpolationInfo,
    expected_spec: &str,
) -> Option<DiagnosticEdit> {
    if interpolation.format_spec.is_empty() {
        let insertion = interpolation.raw_source.rfind('}')?;
        return Some(DiagnosticEdit {
            range: interpolation_raw_subrange(interpolation, insertion, insertion),
            new_text: format!(":{expected_spec}"),
        });
    }
    let spec_start = interpolation.raw_source.rfind(':')? + 1;
    let spec_end = interpolation.raw_source.rfind('}')?;
    Some(DiagnosticEdit {
        range: interpolation_raw_subrange(interpolation, spec_start, spec_end),
        new_text: expected_spec.to_string(),
    })
}

fn psycopg_source_of_truth() -> String {
    format!("psycopg {TESTED_PSYCOPG_VERSION_RANGE}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TemplateStringParser;

    fn first_psycopg_template(source: &str) -> TemplateStringInfo {
        let mut parser = TemplateStringParser::new().expect("parser");
        parser
            .find_template_strings_in_file(source, Path::new("example.py"))
            .expect("templates")
            .into_iter()
            .find(|template| template.library.as_deref() == Some("psycopg"))
            .expect("psycopg template")
    }

    #[test]
    fn type_requirements_follow_psycopg_format_specs() {
        let template = first_psycopg_template(
            r#"import psycopg

conn = psycopg.connect("dbname=app")
cur = conn.cursor()
cur.execute(t"SELECT * FROM {table:i} WHERE id = {value} AND extra = {fragment:q} AND literal = {literal:l}")
"#,
        );

        let requirements = interpolation_type_requirements(&template, &SqlConfig::default(), None);

        assert_eq!(requirements.len(), 4);
        assert_eq!(
            requirements[0].expected_python_type,
            "str | psycopg.sql.Identifier"
        );
        assert_eq!(
            requirements[0].expected_description,
            "psycopg format spec ':i'"
        );
        assert!(requirements[1].expected_python_type.contains("uuid.UUID"));
        assert_eq!(
            requirements[2].expected_python_type,
            "string.templatelib.Template | psycopg.sql.SQL | psycopg.sql.Composed"
        );
        assert_eq!(
            requirements[3].expected_description,
            "psycopg format spec ':l'"
        );
    }

    #[test]
    fn slot_kinds_follow_psycopg_format_specs() {
        let template = first_psycopg_template(
            r#"import psycopg

conn = psycopg.connect("dbname=app")
conn.execute(t"SELECT {a}, {b:s}, {c:b}, {d:t}, {e:l}, {f:i}, {g:q}, {h:x}")
"#,
        );

        let kinds = |server_params| {
            template
                .parts
                .iter()
                .filter_map(|part| match part {
                    TemplatePart::Interpolation(interpolation) => {
                        Some(slot_kind(interpolation, server_params))
                    }
                    TemplatePart::Static(_) => None,
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(
            kinds(true),
            [
                SlotKind::Value,
                SlotKind::Value,
                SlotKind::Value,
                SlotKind::Value,
                SlotKind::Literal,
                SlotKind::Identifier,
                SlotKind::Fragment,
                SlotKind::Unknown,
            ]
        );
        // `sql.as_string()` writes every value as a literal.
        assert_eq!(
            kinds(false),
            [
                SlotKind::Literal,
                SlotKind::Literal,
                SlotKind::Literal,
                SlotKind::Literal,
                SlotKind::Literal,
                SlotKind::Identifier,
                SlotKind::Fragment,
                SlotKind::Unknown,
            ]
        );
    }

    #[test]
    fn extra_param_types_extend_top_union_once() {
        let template = first_psycopg_template(
            r#"import psycopg

conn = psycopg.connect("dbname=app")
cur = conn.cursor()
cur.execute(t"SELECT * FROM users WHERE money = {money} AND table_name = {table:i}")
"#,
        );
        let config = SqlConfig {
            extra_param_types: vec![
                "myapp.Money".to_string(),
                "myapp.Money".to_string(),
                "uuid.UUID".to_string(),
            ],
            ..SqlConfig::default()
        };

        let requirements = interpolation_type_requirements(&template, &config, None);

        assert!(
            requirements[0]
                .expected_python_type
                .ends_with(" | myapp.Money")
        );
        assert_eq!(
            requirements[0]
                .expected_python_type
                .matches("myapp.Money")
                .count(),
            1
        );
        assert_eq!(
            requirements[1].expected_python_type,
            "str | psycopg.sql.Identifier"
        );
    }
}
