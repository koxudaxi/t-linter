//! SQL checking for t-string templates.
//!
//! The caller says what each interpolation becomes in the SQL the database receives
//! ([`SlotKind`]). The backend renders that SQL with a stand-in for every interpolation,
//! parses it with `sqlparser` in a [`SqlDialect`], and reports errors with [`SourceSpan`]s
//! in [`TemplateInput`] terms, or what the parse shows ([`ParsedSql`]).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::ops::ControlFlow;
use std::str::FromStr;

use sqlparser::ast::{Expr, InTarget, Spanned, Visit, visit_expressions};
use sqlparser::dialect::{
    AnsiDialect, BigQueryDialect, ClickHouseDialect, DatabricksDialect, Dialect, DuckDbDialect,
    GenericDialect, HiveDialect, MsSqlDialect, MySqlDialect, OracleDialect, PostgreSqlDialect,
    RedshiftSqlDialect, SQLiteDialect, SnowflakeDialect, SparkSqlDialect, TeradataDialect,
};
use sqlparser::parser::{Parser, ParserError};
use sqlparser::tokenizer::{Location, Span, Token, TokenWithSpan, Tokenizer, Whitespace};
use tstring_syntax::{
    BackendError, BackendResult, SourcePosition, SourceSpan, TemplateInput, TemplateInterpolation,
    TemplateSegment,
};

const PARSE_ERROR_CODE: &str = "sql.parse";
/// Stand-in names start with a letter: ANSI, Hive and Oracle identifiers cannot start
/// with `_`.
const STAND_IN_NAME_PREFIX: &str = "t_linter_slot";

/// A SQL dialect, under the names `sqlparser` gives its dialects.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SqlDialect {
    #[default]
    Generic,
    PostgreSql,
    MySql,
    Sqlite,
    MsSql,
    Snowflake,
    BigQuery,
    DuckDb,
    Redshift,
    ClickHouse,
    Hive,
    Ansi,
    Databricks,
    Spark,
    Oracle,
    Teradata,
}

/// The tstring backend contract calls a backend's language variant its profile; a SQL
/// template's profile is its dialect.
pub type SqlProfile = SqlDialect;

impl SqlDialect {
    pub const ALL: [Self; 16] = [
        Self::Generic,
        Self::PostgreSql,
        Self::MySql,
        Self::Sqlite,
        Self::MsSql,
        Self::Snowflake,
        Self::BigQuery,
        Self::DuckDb,
        Self::Redshift,
        Self::ClickHouse,
        Self::Hive,
        Self::Ansi,
        Self::Databricks,
        Self::Spark,
        Self::Oracle,
        Self::Teradata,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::PostgreSql => "postgresql",
            Self::MySql => "mysql",
            Self::Sqlite => "sqlite",
            Self::MsSql => "mssql",
            Self::Snowflake => "snowflake",
            Self::BigQuery => "bigquery",
            Self::DuckDb => "duckdb",
            Self::Redshift => "redshift",
            Self::ClickHouse => "clickhouse",
            Self::Hive => "hive",
            Self::Ansi => "ansi",
            Self::Databricks => "databricks",
            Self::Spark => "spark",
            Self::Oracle => "oracle",
            Self::Teradata => "teradata",
        }
    }

    /// Other names `sqlparser` accepts for the dialect.
    const fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::PostgreSql => &["postgres"],
            Self::Spark => &["sparksql"],
            _ => &[],
        }
    }

    fn parser_dialect(self) -> Box<dyn Dialect> {
        match self {
            Self::Generic => Box::new(GenericDialect),
            Self::PostgreSql => Box::new(PostgreSqlDialect {}),
            Self::MySql => Box::new(MySqlDialect {}),
            Self::Sqlite => Box::new(SQLiteDialect {}),
            Self::MsSql => Box::new(MsSqlDialect {}),
            Self::Snowflake => Box::new(SnowflakeDialect),
            Self::BigQuery => Box::new(BigQueryDialect),
            Self::DuckDb => Box::new(DuckDbDialect),
            Self::Redshift => Box::new(RedshiftSqlDialect {}),
            Self::ClickHouse => Box::new(ClickHouseDialect {}),
            Self::Hive => Box::new(HiveDialect {}),
            Self::Ansi => Box::new(AnsiDialect {}),
            Self::Databricks => Box::new(DatabricksDialect),
            Self::Spark => Box::new(SparkSqlDialect),
            Self::Oracle => Box::new(OracleDialect),
            Self::Teradata => Box::new(TeradataDialect),
        }
    }

    /// The bound parameter that stands in for the `ordinal`th value slot (from 1).
    ///
    /// PostgreSQL and Redshift number their parameters; every other dialect parses `?` as
    /// a parameter. MSSQL's `@p1` is a name to `sqlparser` (a table variable is valid in
    /// `FROM`), so it uses `?` too.
    fn value_placeholder(self, ordinal: usize) -> String {
        match self {
            Self::PostgreSql | Self::Redshift => format!("${ordinal}"),
            _ => "?".to_string(),
        }
    }
}

impl FromStr for SqlDialect {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|dialect| {
                dialect.as_str().eq_ignore_ascii_case(value)
                    || dialect
                        .aliases()
                        .iter()
                        .any(|alias| alias.eq_ignore_ascii_case(value))
            })
            .ok_or_else(|| {
                let names = Self::ALL
                    .iter()
                    .map(|dialect| format!("{:?}", dialect.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("Unsupported SQL dialect {value:?}. Supported dialects: {names}.")
            })
    }
}

impl fmt::Display for SqlDialect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// What an interpolation becomes in the SQL the database receives.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SlotKind {
    /// A bound parameter.
    Value,
    /// A literal written into the SQL, such as a number or a quoted string.
    Literal,
    /// A name, such as a table or a column.
    Identifier,
    /// SQL text of any shape, such as a whole clause.
    Fragment,
    /// Not known: a parameter, a literal, a name, or a parenthesized subquery or list,
    /// such as an element a query builder renders.
    #[default]
    Unknown,
}

impl SlotKind {
    /// The tokens the interpolation may become, tried in order: a template is reported
    /// only when the SQL rejects every one of them where the interpolation is.
    fn stand_ins(self) -> &'static [StandIn] {
        match self {
            Self::Value => &[StandIn::Parameter],
            Self::Literal => &[StandIn::Number, StandIn::String],
            Self::Identifier | Self::Fragment => &[StandIn::Name],
            Self::Unknown => &[
                StandIn::Name,
                StandIn::Parameter,
                StandIn::Number,
                StandIn::String,
                StandIn::Subquery,
            ],
        }
    }
}

/// What a template's SQL is where it is used.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SqlShape {
    /// One or more whole statements, as when the template is executed.
    #[default]
    Statement,
    /// A statement, or a clause embedded in one: expressions, such as a condition or a
    /// column list without aliases, `ORDER BY` items, or `FROM` items with their joins.
    StatementOrClause,
}

impl SqlShape {
    /// The grammars the SQL may follow, tried in order.
    fn grammars(self) -> &'static [Grammar] {
        match self {
            Self::Statement => &[Grammar::Statements],
            Self::StatementOrClause => &[
                Grammar::Statements,
                Grammar::Expressions,
                Grammar::OrderByItems,
                Grammar::FromItems,
            ],
        }
    }
}

/// What the SQL of a template that parses shows.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ParsedSql {
    /// The number of statements; a clause counts as one.
    pub statement_count: usize,
    /// The interpolations that are on their own the right side of an `IN` or `NOT IN`
    /// predicate, by `interpolation_index`.
    pub in_operands: BTreeMap<usize, InOperand>,
    /// The interpolations inside a token that starts before them, by
    /// `interpolation_index`: the SQL reads what they become as part of that token.
    pub enclosing_tokens: BTreeMap<usize, EnclosingToken>,
}

/// How an interpolation is the right side of an `IN` predicate.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InOperand {
    /// `a IN ({x})`: the only item of a parenthesized list.
    ListItem,
    /// `a IN {x}`: the whole list, subquery or table.
    Whole,
}

/// A token whose text an interpolation is part of.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum EnclosingToken {
    /// A quoted string literal, such as `'%{x}%'` or `E'{x}'`.
    String,
    /// A dollar-quoted string, such as a function body: `$$ ... {x} ... $$`.
    DollarQuotedString,
    /// A quoted identifier, such as `"{x}"`.
    QuotedIdentifier,
    /// A comment, such as `-- {x}`.
    Comment,
}

impl EnclosingToken {
    fn of(token: &Token) -> Option<Self> {
        match token {
            Token::Word(word) => word.quote_style.map(|_| Self::QuotedIdentifier),
            Token::DollarQuotedString(_) => Some(Self::DollarQuotedString),
            Token::Whitespace(
                Whitespace::SingleLineComment { .. } | Whitespace::MultiLineComment(_),
            ) => Some(Self::Comment),
            Token::SingleQuotedString(_)
            | Token::DoubleQuotedString(_)
            | Token::TripleSingleQuotedString(_)
            | Token::TripleDoubleQuotedString(_)
            | Token::SingleQuotedByteStringLiteral(_)
            | Token::DoubleQuotedByteStringLiteral(_)
            | Token::TripleSingleQuotedByteStringLiteral(_)
            | Token::TripleDoubleQuotedByteStringLiteral(_)
            | Token::SingleQuotedRawStringLiteral(_)
            | Token::DoubleQuotedRawStringLiteral(_)
            | Token::TripleSingleQuotedRawStringLiteral(_)
            | Token::TripleDoubleQuotedRawStringLiteral(_)
            | Token::NationalStringLiteral(_)
            | Token::QuoteDelimitedStringLiteral(_)
            | Token::NationalQuoteDelimitedStringLiteral(_)
            | Token::EscapedStringLiteral(_)
            | Token::UnicodeStringLiteral(_)
            | Token::HexStringLiteral(_) => Some(Self::String),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Grammar {
    Statements,
    Expressions,
    OrderByItems,
    FromItems,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StandIn {
    Name,
    Parameter,
    Number,
    String,
    /// Fits where SQL takes a parenthesized subquery or list, such as after `IN`.
    Subquery,
}

/// Checks `template` as generic SQL whose interpolations may be values, names or
/// subqueries.
pub fn check_template(template: &TemplateInput) -> BackendResult<()> {
    check_template_with_profile(template, SqlProfile::default())
}

/// Checks `template` as SQL in the `profile` dialect whose interpolations may be values,
/// names or subqueries.
pub fn check_template_with_profile(
    template: &TemplateInput,
    profile: SqlProfile,
) -> BackendResult<()> {
    check_template_with_slots(template, profile, &[], SqlShape::Statement).map(|_| ())
}

/// Checks the SQL `template` becomes in `dialect` when each interpolation is the kind at
/// its `interpolation_index` in `slots`; interpolations past the end of `slots` are
/// [`SlotKind::Unknown`].
///
/// Each slot becomes a token of its kind: a value the dialect's bound parameter, a literal
/// a number or a string, an identifier or a fragment a name, and an unknown slot any of
/// these or a parenthesized subquery. Where the SQL is rejected, a slot whose kind allows
/// several tokens tries its next one, each once: a slot the error points at, or any slot
/// when it points at none, as when the parser abandons a reading that a slot broke and
/// reports where another reading fails. A try is kept when the SQL parses farther, so the
/// template is reported only when the tries find no fitting tokens, with the error of the
/// first rendering that got farthest.
///
/// The SQL is valid when it follows one of the `shape`'s grammars; when it follows none,
/// the error is the one it has as a statement.
///
/// Returns what the parse shows, or `None` when the SQL cannot be checked: it does not
/// parse but the template has a [`SlotKind::Fragment`] slot, which may supply any SQL, or
/// it nests deeper than the parser's recursion limit.
pub fn check_template_with_slots(
    template: &TemplateInput,
    dialect: SqlDialect,
    slots: &[SlotKind],
    shape: SqlShape,
) -> BackendResult<Option<ParsedSql>> {
    let parser_dialect = dialect.parser_dialect();
    let name_prefix = stand_in_name_prefix(template);
    let parse = |choices: &HashMap<usize, usize>, grammar| {
        let sql = RenderedSql::new(template, dialect, slots, &name_prefix, choices);
        let parsed = sql.parse(parser_dialect.as_ref(), grammar);
        (sql, parsed)
    };
    let mut statement_failure = None;
    for grammar in shape.grammars() {
        // The stand-in each interpolation holds in the rendering that got farthest, and the
        // last one it has tried, by `interpolation_index`.
        let mut choices = HashMap::new();
        let mut tried = HashMap::new();
        let mut best = match parse(&choices, *grammar) {
            (_, Ok(parsed)) => return Ok(parsed),
            (sql, Err(failure)) => (sql, failure),
        };
        while let Some(index) = best.0.slot_to_try(&best.1, &tried) {
            let choice = tried.entry(index).or_insert(0);
            *choice += 1;
            let mut next_choices = choices.clone();
            next_choices.insert(index, *choice);
            match parse(&next_choices, *grammar) {
                (_, Ok(parsed)) => return Ok(parsed),
                (sql, Err(failure)) if sql.progress(&failure) > best.0.progress(&best.1) => {
                    best = (sql, failure);
                    choices = next_choices;
                }
                _ => {}
            }
        }
        statement_failure.get_or_insert(best);
    }
    let (sql, failure) = statement_failure.expect("every shape tries statements first");
    if sql.has_fragment() {
        return Ok(None);
    }
    Err(sql.error(failure))
}

/// A prefix that no static text contains, so no stand-in name equals a name the template
/// writes: the base prefix followed by more underscores than any static text writes
/// after it.
fn stand_in_name_prefix(template: &TemplateInput) -> String {
    let longest_run = template
        .segments
        .iter()
        .filter_map(|segment| match segment {
            TemplateSegment::StaticText(text) => Some(text.to_ascii_lowercase()),
            TemplateSegment::Interpolation(_) => None,
        })
        .flat_map(|text| {
            text.match_indices(STAND_IN_NAME_PREFIX)
                .map(|(at, _)| {
                    text[at + STAND_IN_NAME_PREFIX.len()..]
                        .bytes()
                        .take_while(|byte| *byte == b'_')
                        .count()
                        + 1
                })
                .collect::<Vec<_>>()
        })
        .max()
        .unwrap_or(0);
    format!("{STAND_IN_NAME_PREFIX}{}", "_".repeat(longest_run))
}

/// The SQL a template becomes, and where each segment of the template lies in it.
struct RenderedSql<'a> {
    text: String,
    /// Character offset of each line start; `sqlparser` locations count characters.
    line_starts: Vec<usize>,
    char_len: usize,
    pieces: Vec<Piece<'a>>,
}

/// One template segment in the rendered SQL, as a range of character offsets.
struct Piece<'a> {
    start: usize,
    end: usize,
    token_index: usize,
    slot: Option<Slot<'a>>,
}

struct Slot<'a> {
    interpolation: &'a TemplateInterpolation,
    kind: SlotKind,
    /// The stand-in name, or `None` when the stand-in is not a name.
    name: Option<String>,
}

impl Slot<'_> {
    /// The interpolation as the template writes it, such as `{table}`.
    fn source(&self) -> String {
        self.interpolation
            .raw_source
            .clone()
            .unwrap_or_else(|| format!("{{{}}}", self.interpolation.expression_label()))
    }
}

struct ParseFailure {
    message: String,
    /// The offending SQL text as a range of character offsets.
    range: Option<(usize, usize)>,
}

impl<'a> RenderedSql<'a> {
    fn new(
        template: &'a TemplateInput,
        dialect: SqlDialect,
        slots: &[SlotKind],
        name_prefix: &str,
        choices: &HashMap<usize, usize>,
    ) -> Self {
        let mut text = String::new();
        let mut char_len = 0;
        let mut pieces = Vec::with_capacity(template.segments.len());
        let mut value_ordinal = 0;
        for (token_index, segment) in template.segments.iter().enumerate() {
            let start = char_len;
            let slot = match segment {
                TemplateSegment::StaticText(static_text) => {
                    text.push_str(static_text);
                    char_len += static_text.chars().count();
                    None
                }
                TemplateSegment::Interpolation(interpolation) => {
                    let index = interpolation.interpolation_index;
                    let kind = slots.get(index).copied().unwrap_or_default();
                    let choice = choices.get(&index).copied().unwrap_or(0);
                    let (stand_in, name) = match kind.stand_ins()[choice] {
                        StandIn::Name => {
                            let name = format!("{name_prefix}_{index}_");
                            (name.clone(), Some(name))
                        }
                        StandIn::Parameter => {
                            value_ordinal += 1;
                            (dialect.value_placeholder(value_ordinal), None)
                        }
                        StandIn::Number => ("1".to_string(), None),
                        StandIn::String => ("''".to_string(), None),
                        StandIn::Subquery => ("(SELECT 1)".to_string(), None),
                    };
                    text.push_str(&stand_in);
                    char_len += stand_in.chars().count();
                    Some(Slot {
                        interpolation,
                        kind,
                        name,
                    })
                }
            };
            pieces.push(Piece {
                start,
                end: char_len,
                token_index,
                slot,
            });
        }
        let line_starts = std::iter::once(0)
            .chain(
                text.chars()
                    .enumerate()
                    .filter(|(_, ch)| *ch == '\n')
                    .map(|(offset, _)| offset + 1),
            )
            .collect();
        Self {
            text,
            line_starts,
            char_len,
            pieces,
        }
    }

    /// Parses the SQL in `grammar` and returns what it shows, or `None` when it nests
    /// deeper than the parser can follow, so it is valid as far as anyone can tell.
    fn parse(
        &self,
        dialect: &dyn Dialect,
        grammar: Grammar,
    ) -> Result<Option<ParsedSql>, ParseFailure> {
        let tokens = Tokenizer::new(dialect, &self.text)
            .tokenize_with_location()
            .map_err(|error| ParseFailure {
                message: error.message,
                range: Some(self.location_range(error.location, &[])),
            })?;
        let significant_spans = tokens
            .iter()
            .filter(|token| !matches!(token.token, Token::Whitespace(_)))
            .map(|token| token.span)
            .collect::<Vec<_>>();
        let enclosing_tokens = self.enclosing_tokens(&tokens);
        let mut parser = Parser::new(dialect).with_tokens_with_locations(tokens);
        // A clause counts as one statement.
        let parsed = match grammar {
            Grammar::Statements => parser
                .parse_statements()
                .map(|statements| self.parsed(statements.len(), &statements, &significant_spans)),
            Grammar::Expressions => parser
                .parse_comma_separated(Parser::parse_expr)
                .map(|clause| self.parsed(1, &clause, &significant_spans)),
            Grammar::OrderByItems => parser
                .parse_comma_separated(Parser::parse_order_by_expr)
                .map(|clause| self.parsed(1, &clause, &significant_spans)),
            Grammar::FromItems => parser
                .parse_comma_separated(Parser::parse_table_and_joins)
                .map(|clause| self.parsed(1, &clause, &significant_spans)),
        }
        .and_then(|parsed| parser.expect_token(&Token::EOF).map(|_| parsed));
        let error = match parsed {
            Ok(parsed) => {
                return Ok(Some(ParsedSql {
                    enclosing_tokens,
                    ..parsed
                }));
            }
            Err(error) => error,
        };
        let (message, location) = match error {
            ParserError::TokenizerError(message) | ParserError::ParserError(message) => {
                split_location(message)
            }
            ParserError::RecursionLimitExceeded => return Ok(None),
        };
        let range = match location {
            Some(location) => Some(self.location_range(location, &significant_spans)),
            None => {
                // The token the parser stopped at, or the end of the SQL when it ran out.
                let span = parser.peek_token_ref().span;
                if span.start.line == 0 {
                    significant_spans.last().map(|span| self.span_range(*span))
                } else {
                    Some(self.span_range(span))
                }
            }
        };
        Err(ParseFailure { message, range })
    }

    /// What `ast`, the parse of the SQL, shows.
    fn parsed(&self, statement_count: usize, ast: &impl Visit, token_spans: &[Span]) -> ParsedSql {
        let mut in_operands = BTreeMap::new();
        let _ = visit_expressions(ast, |expr| {
            in_operands.extend(self.in_operand(expr, token_spans));
            ControlFlow::<()>::Continue(())
        });
        ParsedSql {
            statement_count,
            in_operands,
            ..ParsedSql::default()
        }
    }

    /// The interpolation that is on its own the right side of `expr`, an `IN` predicate:
    /// its only list item, or its whole subquery or table. The template writes the
    /// interpolation as a list item when the token before it is `(`.
    fn in_operand(&self, expr: &Expr, token_spans: &[Span]) -> Option<(usize, InOperand)> {
        let Expr::In { target, .. } = expr else {
            return None;
        };
        let span = match target {
            InTarget::List(items) if items.len() == 1 && is_stand_in(&items[0]) => items[0].span(),
            InTarget::Subquery(query) => query.span(),
            InTarget::Table { name, args: None } => name.span(),
            _ => return None,
        };
        // An empty range is a node `sqlparser` gives no span.
        let (start, end) = self.span_range(span);
        let (piece, slot) = self
            .slots()
            .find(|(piece, _)| piece.start <= start && start < end && end <= piece.end)?;
        let previous_token = token_spans
            .iter()
            .map(|span| self.span_range(*span))
            .take_while(|(_, token_end)| *token_end <= piece.start)
            .last();
        let operand = match previous_token {
            Some((token_start, token_end)) if self.rendered_text(token_start, token_end) == "(" => {
                InOperand::ListItem
            }
            _ => InOperand::Whole,
        };
        Some((slot.interpolation.interpolation_index, operand))
    }

    fn has_fragment(&self) -> bool {
        self.slots()
            .any(|(_, slot)| slot.kind == SlotKind::Fragment)
    }

    /// The `interpolation_index` of the slot to try next, whose kind has a stand-in after
    /// the last one `tried`: one the failure points at, or the first when it points at
    /// none, as when the parser gave up on an earlier reading.
    fn slot_to_try(&self, failure: &ParseFailure, tried: &HashMap<usize, usize>) -> Option<usize> {
        let untried = |slot: &&Slot<'a>| {
            let index = slot.interpolation.interpolation_index;
            tried.get(&index).copied().unwrap_or(0) + 1 < slot.kind.stand_ins().len()
        };
        let mut at_failure = failure
            .range
            .into_iter()
            .flat_map(|(start, end)| self.slots_in(start, end))
            .peekable();
        match at_failure.peek() {
            Some(_) => at_failure.find(untried),
            None => self.slots().map(|(_, slot)| slot).find(untried),
        }
        .map(|slot| slot.interpolation.interpolation_index)
    }

    /// Where in the template the parse failed; anywhere in an interpolation's stand-in is
    /// its start, so stand-ins of any length compare the same.
    fn progress(&self, failure: &ParseFailure) -> Option<(usize, usize)> {
        let (start, _) = failure.range?;
        let position = self.position_at(start);
        Some((position.token_index, position.offset))
    }

    /// The interpolations inside a token of `tokens` that starts before them.
    fn enclosing_tokens(&self, tokens: &[TokenWithSpan]) -> BTreeMap<usize, EnclosingToken> {
        tokens
            .iter()
            .filter_map(|token| Some((EnclosingToken::of(&token.token)?, token.span)))
            .flat_map(|(enclosing, span)| {
                let (start, end) = self.span_range(span);
                self.slots()
                    .filter(move |(piece, _)| start < piece.start && piece.start < end)
                    .map(move |(_, slot)| (slot.interpolation.interpolation_index, enclosing))
            })
            .collect()
    }

    fn error(&self, failure: ParseFailure) -> BackendError {
        let mut message = failure.message;
        let span = failure.range.map(|(start, end)| {
            // `sqlparser` prints the token's debug form in this message.
            if message.starts_with("No infix parser for token ") {
                message = format!("Unsupported operator: {}", self.rendered_text(start, end));
            }
            if self.slots_in(start, end).next().is_some() {
                self.name_interpolations_in_found_token(&mut message, start, end);
            }
            self.source_span(start, end)
        });
        BackendError::parse_at(PARSE_ERROR_CODE, self.replace_stand_in_names(message), span)
    }

    /// Writes the template's text for the offending token, interpolations included, where
    /// the message shows the rendered SQL.
    fn name_interpolations_in_found_token(&self, message: &mut String, start: usize, end: usize) {
        let rendered = self.rendered_text(start, end);
        let source = self.template_text(start, end);
        match message.rfind(&rendered).filter(|_| !rendered.is_empty()) {
            Some(at) => message.replace_range(at..at + rendered.len(), &source),
            None => message.push_str(&format!(" at {source}")),
        }
        let mut slots = self.slots_in(start, end);
        if let (Some(slot), None) = (slots.next(), slots.next())
            && message.ends_with(&source)
            && source == slot.source()
        {
            match slot.kind {
                SlotKind::Value => message.push_str(", which is passed as a value"),
                SlotKind::Literal => message.push_str(", which is passed as a literal"),
                SlotKind::Identifier => message.push_str(", which is passed as an identifier"),
                SlotKind::Fragment | SlotKind::Unknown => {}
            }
        }
    }

    /// Names every interpolation whose stand-in name appears in `message`.
    fn replace_stand_in_names(&self, mut message: String) -> String {
        for (_, slot) in self.slots() {
            if let Some(name) = &slot.name
                && message.contains(name.as_str())
            {
                message = message.replace(name.as_str(), &slot.source());
            }
        }
        message
    }

    fn slots(&self) -> impl Iterator<Item = (&Piece<'a>, &Slot<'a>)> {
        self.pieces
            .iter()
            .filter_map(|piece| piece.slot.as_ref().map(|slot| (piece, slot)))
    }

    fn slots_in(&self, start: usize, end: usize) -> impl Iterator<Item = &Slot<'a>> {
        self.slots()
            .filter(move |(piece, _)| piece.start < end.max(start + 1) && start < piece.end)
            .map(|(_, slot)| slot)
    }

    fn rendered_text(&self, start: usize, end: usize) -> String {
        self.text
            .chars()
            .skip(start)
            .take(end.saturating_sub(start))
            .collect()
    }

    /// The template's text for a range of the rendered SQL, with every interpolation the
    /// range touches written as the template writes it.
    fn template_text(&self, start: usize, end: usize) -> String {
        let mut text = String::new();
        for piece in &self.pieces {
            if piece.end <= start || end <= piece.start {
                continue;
            }
            match &piece.slot {
                Some(slot) => text.push_str(&slot.source()),
                None => text.extend(
                    self.text
                        .chars()
                        .skip(start.max(piece.start))
                        .take(end.min(piece.end) - start.max(piece.start)),
                ),
            }
        }
        text
    }

    fn char_offset(&self, location: Location) -> usize {
        let line = usize::try_from(location.line).unwrap_or(usize::MAX);
        let column = usize::try_from(location.column).unwrap_or(usize::MAX);
        line.checked_sub(1)
            .and_then(|line| self.line_starts.get(line))
            .map_or(self.char_len, |line_start| {
                line_start.saturating_add(column.saturating_sub(1))
            })
            .min(self.char_len)
    }

    fn span_range(&self, span: Span) -> (usize, usize) {
        let start = self.char_offset(span.start);
        (start, self.char_offset(span.end).max(start))
    }

    /// The token starting at `location`, or the character there when no token starts at it.
    fn location_range(&self, location: Location, token_spans: &[Span]) -> (usize, usize) {
        token_spans
            .iter()
            .find(|span| span.start == location)
            .map_or_else(
                || {
                    let start = self.char_offset(location);
                    (start, (start + 1).min(self.char_len))
                },
                |span| self.span_range(*span),
            )
    }

    /// A range of the rendered SQL in template terms. A range that touches an interpolation
    /// covers it whole: from its token to the next one.
    fn source_span(&self, start: usize, end: usize) -> SourceSpan {
        let start_position = self.position_at(start);
        if end <= start {
            return SourceSpan::point(start_position.token_index, start_position.offset);
        }
        let end_position = self
            .pieces
            .iter()
            .find(|piece| piece.start < end && end <= piece.end)
            .map_or_else(
                || self.end_position(),
                |piece| match piece.slot {
                    Some(_) => next_token(piece.token_index),
                    None => SourcePosition {
                        token_index: piece.token_index,
                        offset: end - piece.start,
                    },
                },
            );
        SourceSpan::between(start_position, end_position)
    }

    fn position_at(&self, offset: usize) -> SourcePosition {
        self.pieces
            .iter()
            .find(|piece| piece.start <= offset && offset < piece.end)
            .map_or_else(
                || self.end_position(),
                |piece| SourcePosition {
                    token_index: piece.token_index,
                    offset: match piece.slot {
                        Some(_) => 0,
                        None => offset - piece.start,
                    },
                },
            )
    }

    fn end_position(&self) -> SourcePosition {
        match self.pieces.last() {
            Some(piece) if piece.slot.is_some() => next_token(piece.token_index),
            Some(piece) => SourcePosition {
                token_index: piece.token_index,
                offset: piece.end - piece.start,
            },
            None => SourcePosition {
                token_index: 0,
                offset: 0,
            },
        }
    }
}

/// Whether `expr` is one stand-in, in grouping parentheses or not. `sqlparser` gives an
/// operator or a cast the span of its operand, so the span alone does not show it.
fn is_stand_in(expr: &Expr) -> bool {
    match expr {
        Expr::Nested(inner) => is_stand_in(inner),
        Expr::Identifier(_) | Expr::Value(_) | Expr::Subquery(_) => true,
        _ => false,
    }
}

fn next_token(token_index: usize) -> SourcePosition {
    SourcePosition {
        token_index: token_index + 1,
        offset: 0,
    }
}

/// Splits `sqlparser`'s ` at Line: L, Column: C` suffix off a message.
fn split_location(message: String) -> (String, Option<Location>) {
    let Some(at) = message.rfind(" at Line: ") else {
        return (message, None);
    };
    let location = message[at + " at Line: ".len()..]
        .split_once(", Column: ")
        .and_then(|(line, column)| Some(Location::new(line.parse().ok()?, column.parse().ok()?)));
    match location {
        Some(location) => (message[..at].to_string(), Some(location)),
        None => (message, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    enum Part<'a> {
        Text(&'a str),
        Slot(&'a str),
    }

    use Part::{Slot as S, Text as T};

    fn template(parts: &[Part<'_>]) -> TemplateInput {
        let mut interpolation_index = 0;
        TemplateInput::from_segments(
            parts
                .iter()
                .map(|part| match part {
                    Part::Text(text) => TemplateSegment::StaticText((*text).to_string()),
                    Part::Slot(source) => {
                        let expression = source
                            .trim_matches(['{', '}'])
                            .split([':', '!'])
                            .next()
                            .unwrap_or_default()
                            .to_string();
                        let segment = TemplateSegment::Interpolation(TemplateInterpolation {
                            expression,
                            conversion: None,
                            format_spec: String::new(),
                            interpolation_index,
                            raw_source: Some((*source).to_string()),
                        });
                        interpolation_index += 1;
                        segment
                    }
                })
                .collect(),
        )
    }

    fn rendered(template: &TemplateInput, dialect: SqlDialect, slots: &[SlotKind]) -> String {
        RenderedSql::new(
            template,
            dialect,
            slots,
            STAND_IN_NAME_PREFIX,
            &HashMap::new(),
        )
        .text
    }

    /// The statement count.
    fn check(
        parts: &[Part<'_>],
        dialect: SqlDialect,
        slots: &[SlotKind],
    ) -> BackendResult<Option<usize>> {
        check_template_with_slots(&template(parts), dialect, slots, SqlShape::Statement)
            .map(|parsed| parsed.map(|parsed| parsed.statement_count))
    }

    fn error(parts: &[Part<'_>], dialect: SqlDialect, slots: &[SlotKind]) -> (String, SourceSpan) {
        let error = check(parts, dialect, slots).expect_err("sql error");
        assert_eq!(error.diagnostics.len(), 1);
        let diagnostic = &error.diagnostics[0];
        assert_eq!(diagnostic.code, PARSE_ERROR_CODE);
        (
            diagnostic.message.clone(),
            diagnostic.span.clone().expect("error span"),
        )
    }

    fn position(token_index: usize, offset: usize) -> SourcePosition {
        SourcePosition {
            token_index,
            offset,
        }
    }

    #[test]
    fn dialect_names_parse_like_sqlparser_names() {
        for dialect in SqlDialect::ALL {
            assert_eq!(dialect.as_str().parse::<SqlDialect>(), Ok(dialect));
            assert_eq!(dialect.to_string(), dialect.as_str());
            assert!(
                sqlparser::dialect::dialect_from_str(dialect.as_str()).is_some(),
                "{dialect} is a sqlparser dialect name"
            );
            for alias in dialect.aliases() {
                assert_eq!(alias.parse::<SqlDialect>(), Ok(dialect));
                assert!(sqlparser::dialect::dialect_from_str(alias).is_some());
            }
        }
        assert_eq!("Postgres".parse::<SqlDialect>(), Ok(SqlDialect::PostgreSql));
        assert_eq!("SparkSQL".parse::<SqlDialect>(), Ok(SqlDialect::Spark));
        assert_eq!(SqlDialect::default(), SqlDialect::Generic);

        let error = "postgre"
            .parse::<SqlDialect>()
            .expect_err("unknown dialect");
        assert!(error.starts_with("Unsupported SQL dialect \"postgre\"."));
        assert!(error.contains("\"postgresql\""));
        assert!(error.contains("\"mssql\""));
    }

    #[test]
    fn slots_render_as_the_dialect_parameter_or_a_stand_in_name() {
        let input = template(&[
            T("SELECT "),
            S("{column}"),
            T(" FROM "),
            S("{table}"),
            T(" WHERE a = "),
            S("{a}"),
            T(" AND b = "),
            S("{b}"),
            T(" "),
            S("{rest}"),
        ]);
        let slots = [
            SlotKind::Identifier,
            SlotKind::Unknown,
            SlotKind::Value,
            SlotKind::Value,
            SlotKind::Fragment,
        ];
        let names = "SELECT t_linter_slot_0_ FROM t_linter_slot_1_";
        for dialect in SqlDialect::ALL {
            let (first, second) = match dialect {
                SqlDialect::PostgreSql | SqlDialect::Redshift => ("$1", "$2"),
                _ => ("?", "?"),
            };
            assert_eq!(
                rendered(&input, dialect, &slots),
                format!("{names} WHERE a = {first} AND b = {second} t_linter_slot_4_"),
                "{dialect}"
            );
        }
        // Slots past the end of the list are unknown.
        assert_eq!(
            rendered(&input, SqlDialect::PostgreSql, &[]),
            "SELECT t_linter_slot_0_ FROM t_linter_slot_1_ WHERE a = t_linter_slot_2_ AND b = \
             t_linter_slot_3_ t_linter_slot_4_"
        );
    }

    #[test]
    fn clauses_parse_where_a_statement_embeds_them() {
        let clause = |parts: &[Part<'_>]| {
            check_template_with_slots(
                &template(parts),
                SqlDialect::Generic,
                &[],
                SqlShape::StatementOrClause,
            )
            .map(|parsed| parsed.map(|parsed| parsed.statement_count))
        };
        let condition = [T("a = "), S("{x}"), T(" AND b IS NOT NULL")];
        assert_eq!(clause(&condition), Ok(Some(1)));
        assert!(check(&condition, SqlDialect::Generic, &[]).is_err());
        assert_eq!(
            clause(&[T("users u JOIN orders o ON o.user_id = u.id")]),
            Ok(Some(1))
        );
        assert_eq!(clause(&[T("created_at DESC NULLS LAST, id")]), Ok(Some(1)));
        assert_eq!(
            clause(&[T("SELECT * FROM t WHERE a = "), S("{x}")]),
            Ok(Some(1))
        );
        assert_eq!(clause(&[T("SELECT 1; SELECT 2")]), Ok(Some(2)));

        // SQL that is neither reports what it lacks as a statement.
        let error = clause(&[T("SELEC * FROM t")]).expect_err("typo");
        assert_eq!(
            error.diagnostics[0].message,
            "Expected: an SQL statement, found: SELEC"
        );
        assert!(clause(&[T("a = = 1")]).is_err());
    }

    #[test]
    fn literal_slots_fit_where_sql_takes_a_number_or_a_string() {
        let varchar = [T("CREATE TABLE t (name VARCHAR("), S("{length:l}"), T("))")];
        assert_eq!(
            check(&varchar, SqlDialect::PostgreSql, &[SlotKind::Literal]),
            Ok(Some(1))
        );
        assert!(check(&varchar, SqlDialect::PostgreSql, &[SlotKind::Value]).is_err());
        assert_eq!(
            check(&varchar, SqlDialect::PostgreSql, &[SlotKind::Unknown]),
            Ok(Some(1))
        );

        let comment = [T("COMMENT ON TABLE t IS "), S("{text:l}")];
        assert_eq!(
            check(&comment, SqlDialect::PostgreSql, &[SlotKind::Literal]),
            Ok(Some(1))
        );

        let (message, _) = error(
            &[T("SELECT * FROM t WHERE a = 1 "), S("{extra:l}")],
            SqlDialect::PostgreSql,
            &[SlotKind::Literal],
        );
        assert!(
            message.ends_with("{extra:l}, which is passed as a literal"),
            "{message}"
        );
    }

    #[test]
    fn stand_in_names_avoid_names_the_template_writes() {
        let input = template(&[T("SELECT T_Linter_Slot_0_ FROM "), S("{table}")]);
        assert_eq!(stand_in_name_prefix(&input), "t_linter_slot__");
        let input = template(&[T("SELECT t_linter_slot_____ FROM "), S("{table}")]);
        assert_eq!(stand_in_name_prefix(&input), "t_linter_slot______");
        let input = template(&[T("SELECT * FROM "), S("{table}")]);
        assert_eq!(stand_in_name_prefix(&input), STAND_IN_NAME_PREFIX);

        let (message, _) = error(
            &[T("SELECT t_linter_slot_0_ FROM t "), S("{alias}"), T(" x")],
            SqlDialect::Generic,
            &[SlotKind::Identifier],
        );
        assert_eq!(message, "Expected: end of statement, found: x");
    }

    #[test]
    fn value_slots_parse_where_sql_takes_a_value_in_every_dialect() {
        let cases: &[&[Part<'_>]] = &[
            &[T("SELECT * FROM users WHERE id = "), S("{id}")],
            &[
                T("INSERT INTO users (a, b) VALUES ("),
                S("{a}"),
                T(", "),
                S("{b}"),
                T(")"),
            ],
            &[
                T("UPDATE users SET a = "),
                S("{a}"),
                T(" WHERE b = "),
                S("{b}"),
            ],
            &[T("SELECT * FROM users LIMIT "), S("{limit}")],
            &[
                T("SELECT * FROM users WHERE id IN ("),
                S("{a}"),
                T(", "),
                S("{b}"),
                T(")"),
            ],
            &[T("SELECT * FROM users WHERE name LIKE "), S("{pattern}")],
            &[
                T("SELECT CASE WHEN a = "),
                S("{a}"),
                T(" THEN 1 ELSE 0 END FROM users"),
            ],
        ];
        for dialect in SqlDialect::ALL {
            for parts in cases {
                let slots = vec![SlotKind::Value; parts.len()];
                assert_eq!(
                    check(parts, dialect, &slots),
                    Ok(Some(1)),
                    "{dialect}: {}",
                    rendered(&template(parts), dialect, &slots)
                );
            }
        }
    }

    #[test]
    fn postgresql_value_slots_parse_in_psycopg_queries() {
        let cases: &[&[Part<'_>]] = &[
            &[T("SELECT * FROM users WHERE id = ANY("), S("{ids}"), T(")")],
            &[
                T("SELECT * FROM users LIMIT "),
                S("{limit}"),
                T(" OFFSET "),
                S("{offset}"),
            ],
            &[
                T("SELECT * FROM events WHERE created > now() - "),
                S("{age}"),
                T("::interval"),
            ],
            &[T("SELECT "), S("{payload}"), T("::jsonb ->> 'name'")],
            &[T("SELECT * FROM docs WHERE data @> "), S("{filter}")],
            &[
                T("INSERT INTO users (id, name) VALUES ("),
                S("{id}"),
                T(", "),
                S("{name}"),
                T(") ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name RETURNING id"),
            ],
            &[T("SELECT * FROM unnest("), S("{ids}"), T("::int[])")],
            &[T("CALL refresh("), S("{day}"), T(")")],
            &[
                T("SELECT * FROM users ORDER BY id OFFSET "),
                S("{offset}"),
                T(" ROWS FETCH FIRST "),
                S("{limit}"),
                T(" ROWS ONLY"),
            ],
        ];
        for parts in cases {
            let slots = vec![SlotKind::Value; parts.len()];
            assert_eq!(
                check(parts, SqlDialect::PostgreSql, &slots),
                Ok(Some(1)),
                "{}",
                rendered(&template(parts), SqlDialect::PostgreSql, &slots)
            );
        }
    }

    #[test]
    fn identifier_slots_parse_where_sql_takes_a_name_in_every_dialect() {
        let parts = [
            T("SELECT "),
            S("{column}"),
            T(" FROM "),
            S("{schema}"),
            T("."),
            S("{table}"),
            T(" AS "),
            S("{alias}"),
            T(" ORDER BY "),
            S("{order}"),
        ];
        for dialect in SqlDialect::ALL {
            assert_eq!(
                check(&parts, dialect, &[SlotKind::Identifier; 5]),
                Ok(Some(1)),
                "{dialect}"
            );
        }
    }

    #[test]
    fn value_slot_where_sql_takes_a_name_is_reported_on_the_interpolation() {
        let parts = [
            T("SELECT * FROM "),
            S("{table}"),
            T(" WHERE id = "),
            S("{id}"),
        ];
        for dialect in SqlDialect::ALL {
            let (message, span) = error(&parts, dialect, &[SlotKind::Value, SlotKind::Value]);
            assert_eq!(
                message, "Expected: identifier, found: {table}, which is passed as a value",
                "{dialect}"
            );
            assert_eq!(span, SourceSpan::between(position(1, 0), position(2, 0)));
        }
    }

    #[test]
    fn identifier_slot_errors_name_the_interpolation() {
        let (message, span) = error(
            &[T("SELECT a "), S("{b:i}"), T(" "), S("{c:i}"), T(" FROM t")],
            SqlDialect::PostgreSql,
            &[SlotKind::Identifier, SlotKind::Identifier],
        );
        assert_eq!(
            message,
            "Expected: end of statement, found: {c:i}, which is passed as an identifier"
        );
        assert_eq!(span, SourceSpan::between(position(3, 0), position(4, 0)));
        assert!(!message.contains("t_linter_slot"));
    }

    #[test]
    fn interpolation_at_the_end_spans_to_the_end_of_the_template() {
        let (message, span) = error(
            &[T("SELECT 1 "), S("{extra}")],
            SqlDialect::PostgreSql,
            &[SlotKind::Value],
        );
        assert_eq!(
            message,
            "Expected: end of statement, found: {extra}, which is passed as a value"
        );
        assert_eq!(span, SourceSpan::between(position(1, 0), position(2, 0)));
    }

    #[test]
    fn interpolation_glued_to_static_text_is_named_with_that_text() {
        let (message, span) = error(
            &[T("SELECT a "), S("{b}"), T("c d FROM t")],
            SqlDialect::Generic,
            &[SlotKind::Identifier],
        );
        assert_eq!(message, "Expected: end of statement, found: d");
        assert_eq!(span, SourceSpan::between(position(2, 2), position(2, 3)));

        let (message, span) = error(
            &[T("SELECT a b "), S("{c}"), T("d FROM t")],
            SqlDialect::Generic,
            &[SlotKind::Identifier],
        );
        assert_eq!(message, "Expected: end of statement, found: {c}d");
        assert_eq!(span, SourceSpan::between(position(1, 0), position(2, 1)));
    }

    #[test]
    fn static_text_errors_map_lines_and_characters_back_to_the_template() {
        let (message, span) = error(
            &[
                T("SELECT 'é' AS name\nFROM users\nWHERE id = "),
                S("{id}"),
                T("\n  AND  nme ="),
            ],
            SqlDialect::PostgreSql,
            &[SlotKind::Value],
        );
        assert_eq!(message, "Expected: an expression, found: EOF");
        // The SQL ends after `=`: the error points at it.
        assert_eq!(span, SourceSpan::between(position(2, 12), position(2, 13)));

        let (message, span) = error(
            &[
                T("SELECT 'é'\n  FROM users\n WHERE id = "),
                S("{id}"),
                T("\n  ORDER BY id DESC LIMT 1"),
            ],
            SqlDialect::PostgreSql,
            &[SlotKind::Value],
        );
        assert_eq!(message, "Expected: end of statement, found: LIMT");
        let offset = "\n  ORDER BY id DESC ".chars().count();
        assert_eq!(
            span,
            SourceSpan::between(position(2, offset), position(2, offset + 4))
        );
    }

    #[test]
    fn incomplete_sql_points_at_its_last_token() {
        let (message, span) = error(&[T("SELECT * FROM\n")], SqlDialect::Generic, &[]);
        assert_eq!(message, "Expected: identifier, found: EOF");
        assert_eq!(span, SourceSpan::between(position(0, 9), position(0, 13)));
    }

    #[test]
    fn tokenizer_errors_point_at_their_location() {
        let (message, span) = error(
            &[T("SELECT "), S("{a}"), T(", 'abc")],
            SqlDialect::Generic,
            &[],
        );
        assert_eq!(message, "Unterminated string literal");
        assert_eq!(span, SourceSpan::between(position(2, 2), position(2, 3)));
    }

    #[test]
    fn fragment_slots_hide_parse_errors_but_keep_statement_counts() {
        let fragment_clause = [
            T("SELECT * FROM users "),
            S("{filter:q}"),
            T(" AND active ORDER BY id"),
        ];
        assert_eq!(
            check(
                &fragment_clause,
                SqlDialect::PostgreSql,
                &[SlotKind::Fragment]
            ),
            Ok(None)
        );
        assert!(
            check(
                &fragment_clause,
                SqlDialect::PostgreSql,
                &[SlotKind::Identifier]
            )
            .is_err()
        );

        let fragment_condition = [
            T("SELECT * FROM users WHERE "),
            S("{condition:q}"),
            T("; SELECT 1"),
        ];
        assert_eq!(
            check(
                &fragment_condition,
                SqlDialect::PostgreSql,
                &[SlotKind::Fragment]
            ),
            Ok(Some(2))
        );
    }

    #[test]
    fn statement_counts_follow_the_parsed_sql() {
        for (sql, count) in [
            ("", 0),
            ("  -- comment only\n", 0),
            ("SELECT 1", 1),
            ("-- leading comment\nSELECT 1;", 1),
            ("SELECT 1; SELECT 2", 2),
            ("SELECT 1;\nSELECT 2;\n", 2),
        ] {
            assert_eq!(
                check(&[T(sql)], SqlDialect::PostgreSql, &[]),
                Ok(Some(count)),
                "{sql:?}"
            );
        }
    }

    #[test]
    fn unknown_slots_are_tried_as_values_where_sql_rejects_a_name() {
        // Snowflake takes only a number or a parameter after LIMIT.
        let parts = [T("SELECT * FROM users LIMIT "), S("{limit}")];
        assert_eq!(check(&parts, SqlDialect::Snowflake, &[]), Ok(Some(1)));
        let (message, span) = error(&parts, SqlDialect::Snowflake, &[SlotKind::Identifier]);
        assert_eq!(
            message,
            "Expected: end of statement, found: {limit}, which is passed as an identifier"
        );
        assert_eq!(span, SourceSpan::between(position(1, 0), position(2, 0)));

        // Unknown slots that fit neither form are reported.
        let (message, span) = error(
            &[T("SELECT a "), S("{b}"), T(" "), S("{c}"), T(" FROM t")],
            SqlDialect::Generic,
            &[],
        );
        assert_eq!(message, "Expected: end of statement, found: {c}");
        assert_eq!(span, SourceSpan::between(position(3, 0), position(4, 0)));
    }

    #[test]
    fn unknown_slots_are_tried_as_subqueries_where_sql_takes_one() {
        for sql in [
            "SELECT * FROM t WHERE id IN ",
            "SELECT * FROM t WHERE id = ANY ",
        ] {
            assert_eq!(
                check(&[T(sql), S("{ids}")], SqlDialect::PostgreSql, &[]),
                Ok(Some(1)),
                "{sql}"
            );
        }
        let (message, _) = error(
            &[T("SELECT * FROM t WHERE id = 1 "), S("{x}")],
            SqlDialect::PostgreSql,
            &[],
        );
        assert_eq!(message, "Expected: end of statement, found: {x}");
    }

    #[test]
    fn slots_are_tried_where_the_parser_gave_up_on_an_earlier_reading() {
        // The parser rejects a name in AGAINST (...), gives up on MATCH ... AGAINST, and
        // reports AGAINST.
        let parts = [
            T("SELECT * FROM t WHERE MATCH (title) AGAINST ("),
            S("{q}"),
            T(" IN BOOLEAN MODE)"),
        ];
        for dialect in [SqlDialect::MySql, SqlDialect::Generic] {
            assert_eq!(check(&parts, dialect, &[]), Ok(Some(1)), "{dialect}");
            let (message, _) = error(&parts, dialect, &[SlotKind::Identifier]);
            assert_eq!(message, "Expected: end of statement, found: AGAINST");
        }

        // Real errors stay where they are.
        let (message, _) = error(
            &[
                T("SELECT "),
                S("{a}"),
                T(" FROM t WHERE b = "),
                S("{c}"),
                T(" LIMT 1"),
            ],
            SqlDialect::Generic,
            &[],
        );
        assert_eq!(message, "Expected: end of statement, found: LIMT");
    }

    #[test]
    fn errors_come_from_the_first_rendering_that_got_farthest() {
        // Every stand-in of {name} fails there; the subquery one as `Expected: )`.
        let (message, span) = error(
            &[
                T("SELECT * FROM users WHERE id = "),
                S("{uid}"),
                T(" "),
                S("{name}"),
            ],
            SqlDialect::Generic,
            &[],
        );
        assert_eq!(message, "Expected: end of statement, found: {name}");
        assert_eq!(span, SourceSpan::between(position(3, 0), position(4, 0)));
    }

    #[test]
    fn enclosing_tokens_are_strings_quoted_names_and_comments_around_interpolations() {
        let enclosing = |parts: &[Part<'_>], dialect: SqlDialect, slots: &[SlotKind]| {
            check_template_with_slots(&template(parts), dialect, slots, SqlShape::Statement)
                .map(|parsed| parsed.map(|parsed| parsed.enclosing_tokens.into_iter().collect()))
        };
        let token = |token| Ok(Some(vec![(0, token)]));
        let none = Ok(Some(Vec::new()));
        for (parts, dialect, expected) in [
            (
                &[T("SELECT * FROM t WHERE name LIKE '%"), S("{x}"), T("%'")][..],
                SqlDialect::PostgreSql,
                token(EnclosingToken::String),
            ),
            (
                &[T("SELECT E'a\\n"), S("{x}"), T("'")],
                SqlDialect::PostgreSql,
                token(EnclosingToken::String),
            ),
            (
                &[T("SELECT \"a"), S("{x}"), T("\"")],
                SqlDialect::MySql,
                token(EnclosingToken::String),
            ),
            (
                &[
                    T("CREATE FUNCTION f() RETURNS int AS $$ SELECT "),
                    S("{x}"),
                    T(" $$ LANGUAGE sql"),
                ],
                SqlDialect::PostgreSql,
                token(EnclosingToken::DollarQuotedString),
            ),
            (
                &[T("SELECT * FROM \""), S("{x}"), T("\"")],
                SqlDialect::PostgreSql,
                token(EnclosingToken::QuotedIdentifier),
            ),
            (
                &[T("SELECT * FROM `"), S("{x}"), T("`")],
                SqlDialect::MySql,
                token(EnclosingToken::QuotedIdentifier),
            ),
            (
                &[T("SELECT * FROM [t_"), S("{x}"), T("]")],
                SqlDialect::MsSql,
                token(EnclosingToken::QuotedIdentifier),
            ),
            (
                &[T("SELECT 1 -- "), S("{x}")],
                SqlDialect::PostgreSql,
                token(EnclosingToken::Comment),
            ),
            (
                &[T("SELECT 1 /* "), S("{x}"), T(" */")],
                SqlDialect::Sqlite,
                token(EnclosingToken::Comment),
            ),
            (
                &[T("SELECT 1 # "), S("{x}"), T("\n")],
                SqlDialect::MySql,
                token(EnclosingToken::Comment),
            ),
            // On their own, or glued to a name, interpolations are tokens of their own or
            // part of a name.
            (
                &[T("SELECT '%' || "), S("{x}"), T(" || '%'")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
            (
                &[T("SELECT a_"), S("{x}"), T(" FROM t")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
            (
                &[T("SELECT * FROM t WHERE a = "), S("{x}")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
        ] {
            assert_eq!(enclosing(parts, dialect, &[]), expected, "{dialect}");
        }
        // A literal stand-in that is a string is a token of its own.
        assert_eq!(
            enclosing(
                &[T("SELECT * FROM t WHERE a = "), S("{x:l}")],
                SqlDialect::PostgreSql,
                &[SlotKind::Literal]
            ),
            none
        );
    }

    #[test]
    fn in_operands_are_interpolations_that_fill_the_right_side_of_in() {
        let in_operands = |parts: &[Part<'_>], dialect: SqlDialect, slots: &[SlotKind]| {
            check_template_with_slots(&template(parts), dialect, slots, SqlShape::Statement)
                .map(|parsed| parsed.map(|parsed| parsed.in_operands.into_iter().collect()))
        };
        let operand = |operand| Ok(Some(vec![(0, operand)]));
        let none = Ok(Some(Vec::new()));
        for dialect in SqlDialect::ALL {
            // After IN, a name parses as a table in the generic and SQLite dialects and as a
            // list without parentheses in ClickHouse; the other dialects take the subquery
            // stand-in. Each is the whole right side.
            for (parts, expected) in [
                (
                    &[T("SELECT * FROM t WHERE id IN "), S("{ids}")][..],
                    operand(InOperand::Whole),
                ),
                (
                    &[
                        T("SELECT * FROM t WHERE id NOT IN "),
                        S("{ids}"),
                        T(" AND a"),
                    ],
                    operand(InOperand::Whole),
                ),
                (
                    &[T("SELECT * FROM t WHERE id IN ("), S("{ids}"), T(")")],
                    operand(InOperand::ListItem),
                ),
                (
                    &[T("SELECT * FROM t WHERE id NOT IN ( "), S("{ids}"), T(" )")],
                    operand(InOperand::ListItem),
                ),
                (
                    &[
                        T("SELECT * FROM t WHERE id IN ("),
                        S("{a}"),
                        T(", "),
                        S("{b}"),
                        T(")"),
                    ],
                    none.clone(),
                ),
                (
                    &[T("SELECT * FROM t WHERE id IN (SELECT "), S("{x}"), T(")")],
                    none.clone(),
                ),
                (
                    &[T("SELECT * FROM t WHERE "), S("{x}"), T(" IN (1)")],
                    none.clone(),
                ),
                (
                    &[T("SELECT position('a' IN "), S("{s}"), T(")")],
                    none.clone(),
                ),
                (
                    &[T("SELECT * FROM t WHERE id IN (-"), S("{x}"), T(")")],
                    none.clone(),
                ),
                (
                    &[
                        T("SELECT * FROM t WHERE id IN (CAST("),
                        S("{x}"),
                        T(" AS INTEGER))"),
                    ],
                    none.clone(),
                ),
                (
                    &[T("SELECT position('a' IN ("), S("{s}"), T("))")],
                    none.clone(),
                ),
            ] {
                assert_eq!(in_operands(parts, dialect, &[]), expected, "{dialect}");
            }
        }

        // A parameter fills a list; PostgreSQL rejects it as the whole right side.
        assert_eq!(
            in_operands(
                &[T("SELECT * FROM t WHERE id IN ("), S("{ids}"), T(")")],
                SqlDialect::PostgreSql,
                &[SlotKind::Value],
            ),
            operand(InOperand::ListItem)
        );
        assert!(
            in_operands(
                &[T("SELECT * FROM t WHERE id IN "), S("{ids}")],
                SqlDialect::PostgreSql,
                &[SlotKind::Value],
            )
            .is_err()
        );
        // IN outside a predicate.
        assert_eq!(
            in_operands(
                &[
                    T("GRANT SELECT ON ALL TABLES IN SCHEMA "),
                    S("{s:i}"),
                    T(" TO u")
                ],
                SqlDialect::PostgreSql,
                &[SlotKind::Identifier],
            ),
            none
        );
    }

    #[test]
    fn dialects_decide_which_syntax_parses() {
        let backticks = [T("SELECT `id` FROM `users` WHERE id = "), S("{id}")];
        assert_eq!(check(&backticks, SqlDialect::MySql, &[]), Ok(Some(1)));
        assert!(check(&backticks, SqlDialect::PostgreSql, &[]).is_err());

        let brackets = [T("SELECT TOP 5 [id] FROM [users]")];
        assert_eq!(check(&brackets, SqlDialect::MsSql, &[]), Ok(Some(1)));
        assert!(check(&brackets, SqlDialect::Generic, &[]).is_err());

        let force_index = [T("SELECT a DIV 2 FROM t FORCE INDEX (i)")];
        assert_eq!(check(&force_index, SqlDialect::MySql, &[]), Ok(Some(1)));
        assert!(check(&force_index, SqlDialect::Generic, &[]).is_err());

        let json = [
            T("SELECT data::jsonb ->> 'name' FROM users WHERE id = "),
            S("{id}"),
        ];
        assert_eq!(
            check(&json, SqlDialect::PostgreSql, &[SlotKind::Value]),
            Ok(Some(1))
        );

        let upsert = [
            T("INSERT INTO t (a) VALUES ("),
            S("{a}"),
            T(") ON CONFLICT (a) DO NOTHING"),
        ];
        assert_eq!(
            check(&upsert, SqlDialect::Sqlite, &[SlotKind::Value]),
            Ok(Some(1))
        );
    }

    #[test]
    fn operators_the_dialect_lacks_are_named_by_their_text() {
        let (message, span) = error(&[T("SELECT a DIV 2 FROM t")], SqlDialect::Generic, &[]);
        assert_eq!(message, "Unsupported operator: DIV");
        assert_eq!(span, SourceSpan::between(position(0, 9), position(0, 12)));
        assert_eq!(
            check(&[T("SELECT a DIV 2 FROM t")], SqlDialect::MySql, &[]),
            Ok(Some(1))
        );
    }

    #[test]
    fn plain_check_is_generic_sql_with_unknown_slots() {
        assert_eq!(
            check_template(&template(&[
                T("SELECT * FROM "),
                S("{table}"),
                T(" WHERE id = "),
                S("{id}")
            ])),
            Ok(())
        );
        assert!(check_template(&template(&[T("SELECT * FROM")])).is_err());
        assert_eq!(
            check_template_with_profile(
                &template(&[T("SELECT TOP 5 [id] FROM [users]")]),
                SqlDialect::MsSql
            ),
            Ok(())
        );
    }

    #[test]
    fn deeply_nested_sql_is_unchecked_not_a_stack_overflow() {
        let depth = 20_000;
        let sql = format!("SELECT {}1{}", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(check(&[T(&sql)], SqlDialect::Generic, &[]), Ok(None));
    }
}
