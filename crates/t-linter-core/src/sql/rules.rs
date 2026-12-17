//! What a SQL template contains that a library may report, found the same way for every
//! library. Each library decides what a finding means: rule severity, message and fix.

use std::path::Path;

use tree_sitter::Parser;
use tstring_sql::{ConstantPosition, EnclosingToken, InOperand, ParsedSql, StaticPlaceholder};
use tstring_syntax::SourceSpan;

use crate::lint::{DiagnosticEdit, DiagnosticEditRange, LintDiagnostic, LintSeverity};
use crate::parser::{InterpolationInfo, ModuleContext};
use crate::{TemplatePart, TemplateStringInfo};

pub(super) const RULE_CONVERSION_UNSUPPORTED: &str = "sql-conversion-unsupported";
pub(super) const RULE_FORMAT_SPEC_UNKNOWN: &str = "sql-format-spec-unknown";
pub(super) const RULE_COMPOSABLE_SPEC_MISMATCH: &str = "sql-composable-spec-mismatch";
pub(super) const RULE_DICT_NEEDS_JSON_WRAPPER: &str = "sql-dict-needs-json-wrapper";
pub(super) const RULE_IN_CLAUSE: &str = "sql-in-clause";
pub(super) const RULE_INTERPOLATION_IN_NAME: &str = "sql-interpolation-in-name";
pub(super) const RULE_INTERPOLATION_IN_QUOTES: &str = "sql-interpolation-in-quotes";
pub(super) const RULE_MULTI_STATEMENT: &str = "sql-multi-statement";
pub(super) const RULE_NESTED_TEMPLATE: &str = "sql-nested-template";
pub(super) const RULE_PARAMETER_NOT_ALLOWED: &str = "sql-parameter-not-allowed";
pub(super) const RULE_STATIC_PLACEHOLDER: &str = "sql-static-placeholder";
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
    /// `IN ({x})` or `IN {x}`, where the parse shows an `IN` predicate.
    InClause(&'a InterpolationInfo, InOperand),
    /// `'%{x}%'` or `logs_{x}`: inside a string literal, a quoted identifier or a comment,
    /// or glued to a name.
    InToken(&'a InterpolationInfo, EnclosingToken),
    /// `SET x = {x}` or `INTERVAL {x} DAY`, where the parse shows a bound parameter that
    /// PostgreSQL takes only a constant in.
    ConstantPosition(&'a InterpolationInfo, ConstantPosition),
    /// More than one statement in a template that parses.
    MultiStatement,
    /// `:id` in the template's static text, which no interpolation binds.
    StaticPlaceholder(StaticPlaceholder),
}

/// `parsed` is `None` when the SQL did not parse.
pub(super) fn findings<'a>(
    template: &'a TemplateStringInfo,
    parsed: Option<&ParsedSql>,
    module_context: &ModuleContext,
) -> Vec<Finding<'a>> {
    let mut findings = Vec::new();

    for part in &template.parts {
        let TemplatePart::Interpolation(interpolation) = part else {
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

        // A set is not a dict: JSON cannot encode it, so the dict fixes would fail.
        match expression_kind(&interpolation.expression) {
            Some("dictionary" | "dictionary_comprehension") => {
                findings.push(Finding::DictLiteral(interpolation));
            }
            Some("tuple") => findings.push(Finding::TupleLiteral(interpolation)),
            _ => {}
        }

        if let Some(operand) =
            parsed.and_then(|parsed| parsed.in_operands.get(&interpolation.interpolation_index))
        {
            findings.push(Finding::InClause(interpolation, *operand));
        }

        if let Some(token) = parsed.and_then(|parsed| {
            parsed
                .enclosing_tokens
                .get(&interpolation.interpolation_index)
        }) {
            findings.push(Finding::InToken(interpolation, *token));
        }

        if let Some(position) = parsed.and_then(|parsed| {
            parsed
                .constant_positions
                .get(&interpolation.interpolation_index)
        }) {
            findings.push(Finding::ConstantPosition(interpolation, *position));
        }
    }

    if parsed.is_some_and(|parsed| parsed.statement_count > 1) {
        findings.push(Finding::MultiStatement);
    }

    findings.extend(
        parsed
            .into_iter()
            .flat_map(|parsed| parsed.static_placeholders.iter().cloned())
            .map(Finding::StaticPlaceholder),
    );

    findings
}

/// The token as a message names it.
pub(super) fn token_name(token: EnclosingToken) -> &'static str {
    match token {
        EnclosingToken::String => "a string literal",
        EnclosingToken::DollarQuotedString => "a dollar-quoted string",
        EnclosingToken::QuotedIdentifier => "a quoted identifier",
        EnclosingToken::Comment => "a comment",
        EnclosingToken::Name => "a name",
    }
}

/// The rule for an interpolation inside the token: a name has no quotes.
pub(super) fn in_token_rule(token: EnclosingToken) -> &'static str {
    match token {
        EnclosingToken::Name => RULE_INTERPOLATION_IN_NAME,
        _ => RULE_INTERPOLATION_IN_QUOTES,
    }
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

/// How the module can write `path`, a library name that importing the library makes
/// reachable: the name it imports from the library, else `path` through a module on it
/// that the module imports. A fix writes it so; `None` when the module imports neither.
pub(super) fn imported_name(path: &str, module_context: &ModuleContext) -> Option<String> {
    let (module, name) = path.rsplit_once('.')?;
    let library = module.split('.').next()?;
    let imports = &module_context.imports;
    let imported = imports
        .iter()
        .filter(|(_, target)| {
            target
                .rsplit_once('.')
                .is_some_and(|(parent, last)| last == name && is_within(parent, library))
        })
        .map(|(local, _)| local.clone())
        .min();
    imported.or_else(|| {
        imports
            .iter()
            .filter(|(_, target)| is_within(module, target))
            .map(|(local, target)| format!("{local}{}.{name}", &module[target.len()..]))
            .min()
    })
}

/// Whether the dotted `name` is `module` or a name in it.
pub(super) fn is_within(name: &str, module: &str) -> bool {
    name.strip_prefix(module)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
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

/// The kind Python's grammar gives the expression inside any grouping parentheses, such as
/// `dictionary`, `tuple`, `integer` or `identifier`; a signed number, such as `-(1)`, is
/// its number.
pub(super) fn expression_kind(expression: &str) -> Option<&'static str> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .ok()?;
    let tree = parser.parse(expression.trim(), None)?;
    let statement = tree.root_node().named_child(0)?;
    let mut node = statement.named_child(0)?;
    // Grouping parentheses do not change the value, as in `((1, 2))`, nor a sign a number's
    // kind.
    let mut signed = None;
    loop {
        node = match node.kind() {
            "parenthesized_expression" if node.named_child_count() == 1 => node.named_child(0)?,
            "unary_operator" => {
                signed.get_or_insert(node);
                node.child_by_field_name("argument")?
            }
            _ => break,
        };
    }
    let node = match (signed, node.kind()) {
        (Some(unary), kind) if !matches!(kind, "integer" | "float") => unary,
        _ => node,
    };
    (statement.kind() == "expression_statement" && statement.named_child_count() == 1)
        .then_some(node.kind())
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
    located_diagnostic(
        path,
        rule,
        severity,
        message,
        &template.location,
        expected_type,
        found_type,
    )
}

/// A diagnostic on a span of the template's SQL; the library sets its `source_of_truth`.
pub(super) fn span_diagnostic(
    path: &Path,
    rule: &str,
    severity: LintSeverity,
    message: impl Into<String>,
    template: &TemplateStringInfo,
    span: &SourceSpan,
) -> LintDiagnostic {
    located_diagnostic(
        path,
        rule,
        severity,
        message,
        &template.backend_span_to_location(span),
        None,
        None,
    )
}

fn located_diagnostic(
    path: &Path,
    rule: &str,
    severity: LintSeverity,
    message: impl Into<String>,
    location: &crate::parser::Location,
    expected_type: Option<&str>,
    found_type: Option<&str>,
) -> LintDiagnostic {
    let range = location_range(location);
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
    fn classifies_displays_by_their_grammar() {
        for (expression, kind) in [
            ("{'a': 1}", Some("dictionary")),
            ("{}", Some("dictionary")),
            (" {**base, 'a': 1} ", Some("dictionary")),
            ("{key: 1 for key in keys}", Some("dictionary_comprehension")),
            ("{1, 2}", Some("set")),
            ("{key for key in keys}", Some("set_comprehension")),
            ("{'a': 1} | extra", Some("binary_operator")),
            ("(1, 2)", Some("tuple")),
            ("((1, 2))", Some("tuple")),
            ("(value)", Some("identifier")),
            ("(f(a, b))", Some("call")),
            ("[1, 2]", Some("list")),
            ("value", Some("identifier")),
            ("-1", Some("integer")),
            ("- -1.5", Some("float")),
            ("(-1)", Some("integer")),
            ("-(x)", Some("unary_operator")),
        ] {
            assert_eq!(expression_kind(expression), kind, "{expression}");
        }
    }
}
