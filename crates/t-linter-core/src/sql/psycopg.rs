use std::path::Path;
use std::sync::OnceLock;

use serde::Deserialize;
use tstring_sql::SlotKind;
use tstring_syntax::InterpolationTypeRequirement;

use super::catalog::{CachedSqlCatalog, SqlCatalogQuery};
use super::rules::{
    self, Finding, IndexedPart, PartRef, RULE_COMPOSABLE_SPEC_MISMATCH,
    RULE_CONVERSION_UNSUPPORTED, RULE_DICT_NEEDS_JSON_WRAPPER, RULE_FORMAT_SPEC_UNKNOWN,
    RULE_IN_CLAUSE, RULE_MULTI_STATEMENT, RULE_TUPLE_PARAMETER, content_subrange,
    interpolation_diagnostic, interpolation_raw_subrange, is_identifier_byte, location_range,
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
    statement_count: Option<usize>,
    module_context: &ModuleContext,
) -> Vec<LintDiagnostic> {
    rules::findings(template, statement_count, module_context)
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
                .then(|| dict_needs_json_wrapper(path, interpolation)),
            Finding::TupleLiteral(interpolation) => {
                is_plain_parameter(interpolation).then(|| tuple_parameter(path, interpolation))
            }
            Finding::InClause(interpolation, previous, next) => is_plain_parameter(interpolation)
                .then(|| in_clause(path, template, previous, interpolation, next)),
            Finding::MultiStatement => Some(multi_statement(path, template)),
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
    let mut server_param_index = 0;
    for part in &template.parts {
        let TemplatePart::Interpolation(interpolation) = part else {
            continue;
        };
        let spec = interpolation.format_spec.trim();
        let catalog_type = if is_server_parameter(interpolation) {
            let current_index = server_param_index;
            server_param_index += 1;
            catalog
                .and_then(|(query, entry)| {
                    query
                        .parameter_interpolation_indices
                        .get(current_index)
                        .filter(|interpolation_index| {
                            **interpolation_index == interpolation.interpolation_index
                        })
                        .and_then(|_| entry.params.get(current_index))
                })
                .map(|param| (current_index + 1, param.type_name.as_str()))
        } else {
            None
        };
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

/// psycopg sends `{x}`, `:s`, `:b` and `:t` as bound parameters and writes `:l` into the
/// SQL as a literal; `:i` is a quoted name and `:q` SQL text.
pub(super) fn slot_kind(interpolation: &crate::parser::InterpolationInfo) -> SlotKind {
    match interpolation.format_spec.trim() {
        "" | "s" | "b" | "t" => SlotKind::Value,
        "l" => SlotKind::Literal,
        "i" => SlotKind::Identifier,
        "q" => SlotKind::Fragment,
        _ => SlotKind::Unknown,
    }
}

/// Whether psycopg sends the interpolation to the server as a bound parameter.
pub(super) fn is_server_parameter(interpolation: &crate::parser::InterpolationInfo) -> bool {
    matches!(interpolation.format_spec.trim(), "" | "s" | "b" | "t")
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
    let suggested_edits = interpolation
        .raw_source
        .find(&conversion_text)
        .map(|start| {
            let range =
                interpolation_raw_subrange(interpolation, start, start + conversion_text.len());
            DiagnosticEdit {
                range,
                new_text: String::new(),
            }
        })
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
) -> LintDiagnostic {
    interpolation_diagnostic(
        path,
        RULE_DICT_NEEDS_JSON_WRAPPER,
        LintSeverity::Error,
        "dict is not adapted by psycopg; wrap it in psycopg.types.json.Json or Jsonb",
        interpolation,
        Some("psycopg.types.json.Json | psycopg.types.json.Jsonb"),
        Some("dict"),
        vec![DiagnosticEdit {
            range: location_range(&interpolation.location),
            new_text: format!("Json({})", interpolation.expression),
        }],
    )
}

fn tuple_parameter(
    path: &Path,
    interpolation: &crate::parser::InterpolationInfo,
) -> LintDiagnostic {
    let mut list_expr = interpolation.expression.trim().to_string();
    if list_expr.starts_with('(') && list_expr.ends_with(')') {
        list_expr.replace_range(..1, "[");
        list_expr.replace_range(list_expr.len() - 1.., "]");
    }
    interpolation_diagnostic(
        path,
        RULE_TUPLE_PARAMETER,
        LintSeverity::Warning,
        "tuple is not a general psycopg parameter; use a list",
        interpolation,
        Some("list"),
        Some("tuple"),
        vec![DiagnosticEdit {
            range: location_range(&interpolation.location),
            new_text: list_expr,
        }],
    )
}

fn in_clause(
    path: &Path,
    template: &TemplateStringInfo,
    previous: IndexedPart<'_>,
    interpolation: &crate::parser::InterpolationInfo,
    next: IndexedPart<'_>,
) -> LintDiagnostic {
    let previous_text = match previous.part {
        PartRef::Static(text) => text,
        PartRef::Interpolation(_) => "",
    };
    let next_text = match next.part {
        PartRef::Static(text) => text,
        PartRef::Interpolation(_) => "",
    };
    let mut suggested_edits = Vec::new();
    if let Some(edit) = replace_in_prefix_edit(template, previous, previous_text) {
        suggested_edits.push(edit);
    }
    if let Some(edit) = remove_closing_paren_edit(template, next, next_text) {
        suggested_edits.push(edit);
    }
    interpolation_diagnostic(
        path,
        RULE_IN_CLAUSE,
        LintSeverity::Warning,
        "'IN ({x})' does not work with a list parameter; use '= ANY({x})' with a list",
        interpolation,
        Some("list usable with = ANY(...)"),
        None,
        suggested_edits,
    )
}

fn multi_statement(path: &Path, template: &TemplateStringInfo) -> LintDiagnostic {
    let range = location_range(&template.location);
    LintDiagnostic {
        rule: RULE_MULTI_STATEMENT.to_string(),
        severity: LintSeverity::Warning,
        language: Some("sql".to_string()),
        message:
            "multiple SQL statements in one template cannot be prepared; split into separate execute() calls"
                .to_string(),
        file: path.to_path_buf(),
        start_line: range.start_line,
        start_column: range.start_column,
        end_line: range.end_line,
        end_column: range.end_column,
        expected_type: Some("single SQL statement".to_string()),
        found_type: Some("multiple SQL statements".to_string()),
        schema_pointer: None,
        source_of_truth: None,
        suggested_edits: Vec::new(),
    }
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

fn replace_in_prefix_edit(
    template: &TemplateStringInfo,
    previous: IndexedPart<'_>,
    previous_text: &str,
) -> Option<DiagnosticEdit> {
    let trimmed = previous_text.trim_end();
    let in_start = trimmed
        .to_ascii_lowercase()
        .rfind("in")
        .filter(|start| *start == 0 || !is_identifier_byte(trimmed.as_bytes()[start - 1]))?;
    let prefix_after_in = &trimmed[in_start + 2..];
    let has_open_paren = prefix_after_in.trim_end().ends_with('(');
    let end = if has_open_paren {
        previous.content_start + trimmed.len()
    } else {
        previous.content_start + in_start + 2
    };
    let range = content_subrange(template, previous.content_start + in_start, end);
    Some(DiagnosticEdit {
        range,
        new_text: if has_open_paren {
            "= ANY(".to_string()
        } else {
            "= ANY".to_string()
        },
    })
}

fn remove_closing_paren_edit(
    template: &TemplateStringInfo,
    next: IndexedPart<'_>,
    next_text: &str,
) -> Option<DiagnosticEdit> {
    let leading_ws = next_text.len() - next_text.trim_start().len();
    let start = next.content_start + leading_ws;
    let end = start + 1;
    Some(DiagnosticEdit {
        range: content_subrange(template, start, end),
        new_text: String::new(),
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

        let kinds = template
            .parts
            .iter()
            .filter_map(|part| match part {
                TemplatePart::Interpolation(interpolation) => Some(slot_kind(interpolation)),
                TemplatePart::Static(_) => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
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
