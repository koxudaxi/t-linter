//! What a SQL template contains that a library may report, found the same way for every
//! library. Each library decides what a finding means: rule severity, message and fix.

use std::path::Path;

use crate::lint::{DiagnosticEdit, DiagnosticEditRange, LintDiagnostic, LintSeverity};
use crate::parser::{InterpolationInfo, ModuleContext};
use crate::{TemplatePart, TemplateStringInfo};

pub(super) const RULE_CONVERSION_UNSUPPORTED: &str = "sql-conversion-unsupported";
pub(super) const RULE_FORMAT_SPEC_UNKNOWN: &str = "sql-format-spec-unknown";
pub(super) const RULE_COMPOSABLE_SPEC_MISMATCH: &str = "sql-composable-spec-mismatch";
pub(super) const RULE_DICT_NEEDS_JSON_WRAPPER: &str = "sql-dict-needs-json-wrapper";
pub(super) const RULE_IN_CLAUSE: &str = "sql-in-clause";
pub(super) const RULE_MULTI_STATEMENT: &str = "sql-multi-statement";
pub(super) const RULE_NESTED_TEMPLATE: &str = "sql-nested-template";
pub(super) const RULE_TUPLE_PARAMETER: &str = "sql-tuple-parameter";

pub(super) enum Finding<'a> {
    /// `{x!r}`: the interpolation's conversion.
    Conversion(&'a InterpolationInfo, &'a str),
    /// `{x:spec}`: the interpolation's non-empty format spec.
    FormatSpec(&'a InterpolationInfo, &'a str),
    /// `{f(...)}`: the import target the expression calls, `string.templatelib.Template`
    /// for a nested t-string literal.
    ExpressionTarget(&'a InterpolationInfo, String),
    DictLiteral(&'a InterpolationInfo),
    TupleLiteral(&'a InterpolationInfo),
    /// `IN ({x})` or `IN {x}`: the static parts before and after the interpolation, none
    /// after `IN {x}` at the end of the template.
    InClause(
        &'a InterpolationInfo,
        IndexedPart<'a>,
        Option<IndexedPart<'a>>,
    ),
    /// More than one statement in a template that parses.
    MultiStatement,
}

pub(super) fn findings<'a>(
    template: &'a TemplateStringInfo,
    statement_count: Option<usize>,
    module_context: &ModuleContext,
) -> Vec<Finding<'a>> {
    let mut findings = Vec::new();
    let indexed = indexed_parts(template);

    for (index, part) in indexed.iter().enumerate() {
        let PartRef::Interpolation(interpolation) = part.part else {
            continue;
        };
        let spec = interpolation.format_spec.trim();

        if let Some(conversion) = interpolation.conversion.as_deref() {
            findings.push(Finding::Conversion(interpolation, conversion));
        }

        if !spec.is_empty() {
            findings.push(Finding::FormatSpec(interpolation, spec));
        }

        if let Some(target) = resolve_expression_target(&interpolation.expression, module_context) {
            findings.push(Finding::ExpressionTarget(interpolation, target));
        }

        if is_dict_literal(&interpolation.expression) {
            findings.push(Finding::DictLiteral(interpolation));
        }

        if is_tuple_literal(&interpolation.expression) {
            findings.push(Finding::TupleLiteral(interpolation));
        }

        if let Some((previous, next)) = in_clause_static_neighbors(&indexed, index) {
            findings.push(Finding::InClause(interpolation, previous, next));
        }
    }

    if statement_count.is_some_and(|count| count > 1) {
        findings.push(Finding::MultiStatement);
    }

    findings
}

#[derive(Debug, Clone, Copy)]
pub(super) enum PartRef<'a> {
    Static(&'a str),
    Interpolation(&'a InterpolationInfo),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct IndexedPart<'a> {
    pub(super) part: PartRef<'a>,
    pub(super) content_start: usize,
}

fn indexed_parts(template: &TemplateStringInfo) -> Vec<IndexedPart<'_>> {
    let mut parts = Vec::with_capacity(template.parts.len());
    let mut offset = 0;
    for part in &template.parts {
        match part {
            TemplatePart::Static(part) => {
                let end = offset + part.text.len();
                parts.push(IndexedPart {
                    part: PartRef::Static(&part.text),
                    content_start: offset,
                });
                offset = end;
            }
            TemplatePart::Interpolation(part) => {
                let end = offset + 2;
                parts.push(IndexedPart {
                    part: PartRef::Interpolation(part),
                    content_start: offset,
                });
                offset = end;
            }
        }
    }
    parts
}

pub(super) fn resolve_expression_target(
    expression: &str,
    context: &ModuleContext,
) -> Option<String> {
    let expression = expression.trim();
    if is_nested_template_literal(expression) {
        return Some("string.templatelib.Template".to_string());
    }
    let callee = expression.split_once('(')?.0.trim();
    let root = callee.split('.').next()?;
    let target = context
        .imports
        .get(root)
        .map(|import_target| {
            let suffix = callee.strip_prefix(root).unwrap_or_default();
            format!("{import_target}{suffix}")
        })
        .unwrap_or_else(|| callee.to_string());
    Some(target)
}

fn is_nested_template_literal(expression: &str) -> bool {
    let expression = expression.trim_start();
    let mut chars = expression.chars().peekable();
    let mut saw_t = false;
    while let Some(ch) = chars.peek().copied() {
        match ch.to_ascii_lowercase() {
            'r' => {
                chars.next();
            }
            't' => {
                saw_t = true;
                chars.next();
            }
            '\'' | '"' => return saw_t,
            _ => return false,
        }
    }
    false
}

fn is_dict_literal(expression: &str) -> bool {
    let expression = expression.trim();
    expression.starts_with('{') && expression.ends_with('}')
}

fn is_tuple_literal(expression: &str) -> bool {
    let expression = expression.trim();
    expression.starts_with('(') && expression.ends_with(')') && expression.contains(',')
}

fn in_clause_static_neighbors<'a>(
    parts: &[IndexedPart<'a>],
    interpolation_index: usize,
) -> Option<(IndexedPart<'a>, Option<IndexedPart<'a>>)> {
    let previous = previous_static(parts, interpolation_index)?;
    let next = next_static(parts, interpolation_index);
    let previous_text = match previous.part {
        PartRef::Static(text) => text,
        PartRef::Interpolation(_) => return None,
    };
    let next_text = match next.map(|next| next.part) {
        Some(PartRef::Static(text)) => text,
        Some(PartRef::Interpolation(_)) => return None,
        None => "",
    };

    if static_ends_with_in_open_paren(previous_text) && next_text.trim_start().starts_with(')') {
        return Some((previous, next));
    }
    if static_ends_with_in(previous_text) {
        return Some((previous, next));
    }
    None
}

fn previous_static<'a>(parts: &[IndexedPart<'a>], index: usize) -> Option<IndexedPart<'a>> {
    parts[..index]
        .iter()
        .rev()
        .copied()
        .find(|part| matches!(part.part, PartRef::Static(_)))
}

fn next_static<'a>(parts: &[IndexedPart<'a>], index: usize) -> Option<IndexedPart<'a>> {
    parts[index + 1..]
        .iter()
        .copied()
        .find(|part| matches!(part.part, PartRef::Static(_)))
}

fn static_ends_with_in_open_paren(text: &str) -> bool {
    let trimmed = text.trim_end();
    let Some(before_paren) = trimmed.strip_suffix('(').map(str::trim_end) else {
        return false;
    };
    static_ends_with_in(before_paren)
}

fn static_ends_with_in(text: &str) -> bool {
    let trimmed = text.trim_end();
    let mut end = trimmed.len();
    while end > 0 && is_identifier_byte(trimmed.as_bytes()[end - 1]) {
        end -= 1;
    }
    let word = &trimmed[end..];
    if !word.eq_ignore_ascii_case("in") {
        return false;
    }
    end == 0 || !is_identifier_byte(trimmed.as_bytes()[end - 1])
}

pub(super) fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// A diagnostic on the interpolation; the library sets its `source_of_truth`.
pub(super) fn interpolation_diagnostic(
    path: &Path,
    rule: &str,
    severity: LintSeverity,
    message: impl Into<String>,
    interpolation: &InterpolationInfo,
    expected_type: Option<&str>,
    found_type: Option<&str>,
    suggested_edits: Vec<DiagnosticEdit>,
) -> LintDiagnostic {
    LintDiagnostic {
        rule: rule.to_string(),
        severity,
        language: Some("sql".to_string()),
        message: message.into(),
        file: path.to_path_buf(),
        start_line: interpolation.location.start_line,
        start_column: interpolation.location.start_column,
        end_line: interpolation.location.end_line,
        end_column: interpolation.location.end_column,
        expected_type: expected_type.map(str::to_string),
        found_type: found_type.map(str::to_string),
        schema_pointer: None,
        source_of_truth: None,
        suggested_edits,
    }
}

/// A diagnostic on the whole template; the library sets its `source_of_truth`.
pub(super) fn template_diagnostic(
    path: &Path,
    rule: &str,
    severity: LintSeverity,
    message: impl Into<String>,
    template: &TemplateStringInfo,
    expected_type: Option<&str>,
    found_type: Option<&str>,
) -> LintDiagnostic {
    let range = location_range(&template.location);
    LintDiagnostic {
        rule: rule.to_string(),
        severity,
        language: Some("sql".to_string()),
        message: message.into(),
        file: path.to_path_buf(),
        start_line: range.start_line,
        start_column: range.start_column,
        end_line: range.end_line,
        end_column: range.end_column,
        expected_type: expected_type.map(str::to_string),
        found_type: found_type.map(str::to_string),
        schema_pointer: None,
        source_of_truth: None,
        suggested_edits: Vec::new(),
    }
}

/// Removes `!conversion` from the interpolation. It follows the expression, which may
/// contain the same text, as in `{'!r'!r}`.
pub(super) fn remove_conversion_edit(
    interpolation: &InterpolationInfo,
    conversion_text: &str,
) -> Option<DiagnosticEdit> {
    let raw_source = &interpolation.raw_source;
    let expression_end =
        raw_source.find(interpolation.expression.as_str())? + interpolation.expression.len();
    let start = expression_end + raw_source[expression_end..].find(conversion_text)?;
    Some(DiagnosticEdit {
        range: interpolation_raw_subrange(interpolation, start, start + conversion_text.len()),
        new_text: String::new(),
    })
}

/// The document range of `start..end`, byte offsets into the interpolation's raw source.
pub(super) fn interpolation_raw_subrange(
    interpolation: &InterpolationInfo,
    start: usize,
    end: usize,
) -> DiagnosticEditRange {
    let (start_line, start_column) = raw_source_position(interpolation, start);
    let (end_line, end_column) = raw_source_position(interpolation, end);
    DiagnosticEditRange {
        start_line,
        start_column,
        end_line,
        end_column,
    }
}

/// Places a raw source offset from the expression, whose location the parser records:
/// space may follow `{`, and the expression may span lines.
fn raw_source_position(interpolation: &InterpolationInfo, offset: usize) -> (usize, usize) {
    let raw_source = &interpolation.raw_source;
    let location = &interpolation.location;
    let expression_start = raw_source
        .find(interpolation.expression.as_str())
        .unwrap_or(0);
    let Some(text) = raw_source.get(expression_start..offset) else {
        return (
            location.start_line,
            location
                .start_column
                .saturating_sub(expression_start.saturating_sub(offset)),
        );
    };
    match text.rfind('\n') {
        Some(newline) => (
            location.start_line + text.matches('\n').count(),
            text.len() - newline,
        ),
        None => (location.start_line, location.start_column + text.len()),
    }
}

pub(super) fn content_subrange(
    template: &TemplateStringInfo,
    start: usize,
    end: usize,
) -> DiagnosticEditRange {
    let ((start_line, start_column), (end_line, end_column)) =
        template.map_content_range_to_document(start, end);
    DiagnosticEditRange {
        start_line,
        start_column,
        end_line,
        end_column,
    }
}

pub(super) fn location_range(location: &crate::parser::Location) -> DiagnosticEditRange {
    DiagnosticEditRange {
        start_line: location.start_line,
        start_column: location.start_column,
        end_line: location.end_line,
        end_column: location.end_column,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_in_clause_context() {
        assert!(static_ends_with_in_open_paren("WHERE id IN ("));
        assert!(static_ends_with_in("WHERE id in "));
        assert!(!static_ends_with_in("WHERE pin "));
    }

    #[test]
    fn classifies_static_literals() {
        assert!(is_dict_literal("{'a': 1}"));
        assert!(is_tuple_literal("(1, 2)"));
        assert!(!is_tuple_literal("(value)"));
    }
}
