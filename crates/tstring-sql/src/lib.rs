//! SQL checking for t-string templates.
//!
//! The caller says what each interpolation becomes in the SQL the database receives
//! ([`SlotKind`]). The backend renders that SQL with a stand-in for every interpolation,
//! parses it with `sqlparser` in a [`SqlDialect`], and reports errors with [`SourceSpan`]s
//! in [`TemplateInput`] terms, or what the parse shows ([`ParsedSql`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::ControlFlow;
use std::str::FromStr;

use sqlite3_parser::FallibleIterator as _;
use sqlparser::ast::{
    Expr, Ident, InTarget, Spanned, Statement, Value, ValueWithSpan, Visit, Visitor,
};
use sqlparser::dialect::{
    AnsiDialect, BigQueryDialect, ClickHouseDialect, DatabricksDialect, Dialect, DuckDbDialect,
    GenericDialect, HiveDialect, MsSqlDialect, MySqlDialect, OracleDialect, PostgreSqlDialect,
    RedshiftSqlDialect, SQLiteDialect, SnowflakeDialect, SparkSqlDialect, TeradataDialect,
};
use sqlparser::keywords::Keyword;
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

    /// The database or SQL variant the dialect stands for, as a message names it.
    #[must_use]
    pub const fn database_name(self) -> &'static str {
        match self {
            Self::Generic => "Generic SQL",
            Self::PostgreSql => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::Sqlite => "SQLite",
            Self::MsSql => "SQL Server",
            Self::Snowflake => "Snowflake",
            Self::BigQuery => "BigQuery",
            Self::DuckDb => "DuckDB",
            Self::Redshift => "Redshift",
            Self::ClickHouse => "ClickHouse",
            Self::Hive => "Hive",
            Self::Ansi => "ANSI SQL",
            Self::Databricks => "Databricks",
            Self::Spark => "Spark SQL",
            Self::Oracle => "Oracle",
            Self::Teradata => "Teradata",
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

    /// Whether a single-quoted string may be an object name, which `sqlparser` takes in
    /// every dialect, as in `DROP TABLE 'users'`.
    ///
    /// PostgreSQL takes a string only where its grammar takes one token, such as an enum
    /// label or `LANGUAGE 'plpgsql'`, never as a name that may be qualified. SQLite takes a
    /// string wherever it takes a name, DuckDB reads `FROM 'data.csv'` as a file, and MySQL
    /// takes a string as a collation, character set or user name, which `sqlparser` reads as
    /// an object name; the generic dialect is any of them.
    fn takes_string_object_names(self) -> bool {
        self != Self::PostgreSql
    }

    /// The databases' own grammars, which judge SQL that `sqlparser` rejects: SQLite's,
    /// which `sqlite3-parser` generates from SQLite's Lemon grammar, and PostgreSQL's,
    /// which `pg_query` builds from the PostgreSQL server's source. The generic dialect
    /// names no database, so SQL that SQLite takes is valid in it. PostgreSQL's grammar
    /// reads a name before a string as a typed literal, as in `date '2024-01-01'`, which
    /// would take two interpolations side by side, `id = {a} {b}`, as one.
    fn exact_grammars(self) -> &'static [ExactGrammar] {
        match self {
            Self::Sqlite => &[SQLITE_GRAMMAR],
            Self::PostgreSql => &[POSTGRESQL_GRAMMAR],
            Self::Generic => &[SQLITE_GRAMMAR],
            _ => &[],
        }
    }

    /// Whether the dialect takes PostgreSQL's `DO`, which `sqlparser` 0.64 lacks and later
    /// releases parse in the PostgreSQL dialect only.
    fn takes_do(self) -> bool {
        self == Self::PostgreSql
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
    /// A number, a string, or either, that the driver binds as a parameter or writes into
    /// the SQL as a literal.
    ValueOrNumber,
    ValueOrString,
    ValueOrLiteral,
    /// A name, such as a table or a column.
    Identifier,
    /// SQL text of any shape, such as a whole clause.
    Fragment,
    /// A function call, such as `count(*)`, which `OVER`, `FILTER` or `WITHIN GROUP` may
    /// follow.
    Call,
    /// Anything [`SlotKind::Unknown`] may be, or, in statements, SQL text that starts a
    /// query or an `UPDATE`, continues the statement where it is, or is empty, such as a
    /// variable that may hold a query builder's raw SQL.
    Element,
    /// Not known: a parameter, a literal, a name, `NULL`, or a parenthesized subquery or
    /// list, such as an element a query builder renders.
    #[default]
    Unknown,
}

impl SlotKind {
    /// The tokens the interpolation may become, tried in order: a template is reported
    /// only when the SQL rejects every one of them where the interpolation is. Nothing
    /// comes last: a slot is tried as nothing only where the SQL rejects it.
    /// Whether the interpolation is passed as a value, which may also be written as a literal.
    fn is_value(self) -> bool {
        matches!(
            self,
            Self::Value | Self::ValueOrNumber | Self::ValueOrString | Self::ValueOrLiteral
        )
    }

    fn stand_ins(self) -> &'static [StandIn] {
        match self {
            Self::Value => &[StandIn::Parameter],
            Self::Literal => &[StandIn::Number, StandIn::String],
            Self::ValueOrNumber => &[StandIn::Parameter, StandIn::Number],
            Self::ValueOrString => &[StandIn::Parameter, StandIn::String],
            Self::ValueOrLiteral => &[StandIn::Parameter, StandIn::Number, StandIn::String],
            Self::Identifier | Self::Fragment => &[StandIn::Name],
            Self::Call => &[StandIn::Call],
            Self::Element => &[
                StandIn::Name,
                StandIn::Parameter,
                StandIn::Number,
                StandIn::String,
                StandIn::Select,
                StandIn::Query,
                StandIn::Update,
                StandIn::Subquery,
                StandIn::Null,
                StandIn::Nothing,
            ],
            Self::Unknown => &[
                StandIn::Name,
                StandIn::Parameter,
                StandIn::Number,
                StandIn::String,
                StandIn::Subquery,
                StandIn::Null,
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
    /// column list without aliases, `ORDER BY` items, `FROM` items with their joins, a
    /// clause that continues a query, such as `WHERE ...` or `AND ...`, or the head of a
    /// statement that the SQL after it completes, such as `WITH ... AS (...)`, when its
    /// first token is the keyword that starts it.
    StatementOrClause,
}

impl SqlShape {
    /// The grammars the SQL may follow, tried in order: a clause that its first token
    /// starts before statements, so its error is the one reported.
    fn grammars(self) -> &'static [Grammar] {
        match self {
            Self::Statement => &[Grammar::Statements],
            Self::StatementOrClause => &[
                Grammar::After(Host::From),
                Grammar::After(Host::Where),
                Grammar::After(Host::OrderBy),
                Grammar::After(Host::Join),
                Grammar::After(Host::Update),
                Grammar::After(Host::Insert),
                Grammar::After(Host::InsertedRow),
                Grammar::After(Host::Select),
                Grammar::After(Host::SelectList),
                Grammar::After(Host::Call),
                Grammar::Statements,
                Grammar::Before(Tail::Query),
                Grammar::Before(Tail::Row),
                Grammar::Before(Tail::Set),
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
    /// The interpolations inside a token that starts before them, or glued to a name, by
    /// `interpolation_index`: the SQL reads what they become as part of that token.
    pub enclosing_tokens: BTreeMap<usize, EnclosingToken>,
    /// The bound parameters that the template's static text writes, such as `:id`, `$1`
    /// or `?`, in template order. Not a parameter of a statement that names its own, as
    /// `PREPARE` and the body of `CREATE FUNCTION` do, nor `@name`, which is a variable in
    /// MySQL and MSSQL.
    pub static_placeholders: Vec<StaticPlaceholder>,
    /// The interpolations whose stand-in is a bound parameter where PostgreSQL takes a
    /// constant, by `interpolation_index`.
    pub constant_positions: BTreeMap<usize, ConstantPosition>,
    /// A word close to a keyword that the database reads as a name where `sqlparser`
    /// stopped, in SQL that only the database's own grammar takes.
    pub misspelt_keyword: Option<MisspeltKeyword>,
}

/// A word of the template's text that the database reads as a name, close to one of its
/// keywords, as `DEFUALT` is to `DEFAULT`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MisspeltKeyword {
    /// The word as the template writes it.
    pub word: String,
    /// The keyword, in upper case.
    pub keyword: &'static str,
    /// The database, as a message names it, such as `SQLite`.
    pub database: &'static str,
    pub span: SourceSpan,
}

/// Where a bound parameter stands that PostgreSQL takes only a constant in.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConstantPosition {
    /// A statement that takes no parameters: one other than `SELECT`, `VALUES`, `INSERT`,
    /// `UPDATE`, `DELETE` and `MERGE`, and than `EXPLAIN`, `DECLARE`, `CREATE TABLE AS`
    /// and `CALL`, which run one or take expressions, such as `SET` or `CREATE ROLE`.
    Statement,
    /// The value of a typed literal, such as `INTERVAL {x} DAY` or `DATE {x}`, which is a
    /// quoted string.
    TypedLiteral,
}

/// A bound parameter that a template's static text writes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StaticPlaceholder {
    /// The parameter as the template writes it, such as `:id`.
    pub text: String,
    pub span: SourceSpan,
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
    /// A name or keyword without quotes that the interpolation is glued to, such as
    /// `logs_{day}`.
    Name,
}

impl EnclosingToken {
    fn of(token: &Token) -> Option<Self> {
        match token {
            Token::Word(word) => Some(match word.quote_style {
                Some(_) => Self::QuotedIdentifier,
                None => Self::Name,
            }),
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
    /// Statements after the host query's tokens, such as `WHERE ...` after
    /// `SELECT 1 FROM t`; only for SQL whose first token continues the host.
    After(Host),
    /// Statements before the tail's tokens, such as `WITH t AS (...)` before `SELECT 1`;
    /// only for SQL whose first token starts a statement the tail completes. A failure
    /// may name a tail token, so it is never reported.
    Before(Tail),
}

impl Grammar {
    fn fits_start(self, first_token: Option<&Token>) -> bool {
        match self {
            Self::After(host) => first_token.is_some_and(|token| host.continues_with(token)),
            Self::Before(tail) => first_token.is_some_and(|token| tail.completes(token)),
            _ => true,
        }
    }

    /// Whether the grammar parses statements, alone or around a clause's host or tail,
    /// rather than the items of a clause, which a statement around them would let SQL
    /// leave.
    fn parses_statements(self) -> bool {
        matches!(self, Self::Statements | Self::After(_) | Self::Before(_))
    }

    /// The kind a slot has in the grammar: an [`SlotKind::Element`] is one operand inside
    /// an expression, an `ORDER BY` item or a `FROM` item, where nothing in its place would
    /// let `SELEC * FROM {x}` parse as the expression `SELEC * FROM`.
    fn slot_kind(self, kind: SlotKind) -> SlotKind {
        match (self, kind) {
            (Self::Expressions | Self::OrderByItems | Self::FromItems, SlotKind::Element) => {
                SlotKind::Unknown
            }
            _ => kind,
        }
    }
}

/// A query that a clause continues. A misspelt keyword, such as `WHER`, starts no clause,
/// so the SQL is reported as a statement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Host {
    From,
    Where,
    OrderBy,
    Join,
    Update,
    Insert,
    InsertedRow,
    Select,
    SelectList,
    Call,
}

impl Host {
    fn sql(self) -> &'static str {
        match self {
            Self::From => "SELECT 1 FROM t_linter_host",
            Self::Where => "SELECT 1 FROM t_linter_host WHERE TRUE",
            Self::OrderBy => "SELECT 1 FROM t_linter_host ORDER BY 1",
            Self::Join => "SELECT 1 FROM t_linter_host JOIN t_linter_host_2",
            Self::Update => "UPDATE t_linter_host",
            Self::Insert => "INSERT INTO t_linter_host",
            Self::InsertedRow => "INSERT INTO t_linter_host VALUES (1)",
            Self::Select => "SELECT",
            Self::SelectList => "SELECT 1",
            Self::Call => "SELECT t_linter_host()",
        }
    }

    /// Whether a clause starting with `token` continues the host.
    fn continues_with(self, token: &Token) -> bool {
        let keyword = match token {
            Token::Comma => return matches!(self, Self::OrderBy | Self::SelectList),
            Token::Word(word) => word.keyword,
            _ => return false,
        };
        match self {
            Self::From => matches!(
                keyword,
                Keyword::WHERE
                    | Keyword::JOIN
                    | Keyword::INNER
                    | Keyword::LEFT
                    | Keyword::RIGHT
                    | Keyword::FULL
                    | Keyword::CROSS
                    | Keyword::NATURAL
                    | Keyword::GROUP
                    | Keyword::HAVING
                    | Keyword::ORDER
                    | Keyword::LIMIT
                    | Keyword::OFFSET
                    | Keyword::FETCH
                    | Keyword::UNION
                    | Keyword::INTERSECT
                    | Keyword::EXCEPT
                    | Keyword::WINDOW
            ),
            Self::Where => matches!(keyword, Keyword::AND | Keyword::OR),
            Self::OrderBy => matches!(keyword, Keyword::ASC | Keyword::DESC | Keyword::NULLS),
            Self::Join => matches!(keyword, Keyword::ON | Keyword::USING),
            Self::Update => keyword == Keyword::SET,
            Self::Insert => matches!(keyword, Keyword::VALUES | Keyword::DEFAULT),
            // `ON CONFLICT ...`, `ON DUPLICATE KEY UPDATE ...`.
            Self::InsertedRow => matches!(keyword, Keyword::ON | Keyword::RETURNING),
            Self::Select => keyword == Keyword::DISTINCT,
            Self::SelectList => keyword == Keyword::FROM,
            Self::Call => matches!(keyword, Keyword::OVER | Keyword::FILTER | Keyword::WITHIN),
        }
    }

    /// The host's tokens, which have no location, so errors point into the template.
    fn tokens(self, dialect: &dyn Dialect) -> Vec<TokenWithSpan> {
        unlocated_tokens(dialect, self.sql())
    }
}

/// SQL that completes the head of a statement, such as a query after a `WITH` clause.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Tail {
    Query,
    Row,
    Set,
}

impl Tail {
    fn sql(self) -> &'static str {
        match self {
            Self::Query => "SELECT 1",
            Self::Row => "VALUES (1)",
            Self::Set => "SET t_linter_tail = 1",
        }
    }

    /// Whether the tail completes a statement starting with `token`: `WITH ...` or
    /// `EXPLAIN ...` before a query, `INSERT INTO t (a, b)` before its rows, and
    /// `UPDATE t` before `SET`.
    fn completes(self, token: &Token) -> bool {
        let Token::Word(word) = token else {
            return false;
        };
        match self {
            Self::Query => matches!(word.keyword, Keyword::WITH | Keyword::EXPLAIN),
            Self::Row => matches!(word.keyword, Keyword::INSERT | Keyword::REPLACE),
            Self::Set => word.keyword == Keyword::UPDATE,
        }
    }

    fn tokens(self, dialect: &dyn Dialect) -> Vec<TokenWithSpan> {
        unlocated_tokens(dialect, self.sql())
    }
}

/// The tokens of `sql`, which is valid SQL in every dialect, without locations.
fn unlocated_tokens(dialect: &dyn Dialect, sql: &str) -> Vec<TokenWithSpan> {
    Tokenizer::new(dialect, sql)
        .tokenize()
        .expect("t-linter's SQL tokenizes")
        .into_iter()
        .map(TokenWithSpan::wrap)
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StandIn {
    Name,
    Parameter,
    Number,
    String,
    /// Fits where SQL takes a parenthesized subquery or list, such as after `IN`.
    Subquery,
    /// `NULL`, which also fits after `IS`.
    Null,
    /// A call of a stand-in name.
    Call,
    /// `SELECT 1`, which `FROM` or a clause may follow.
    Select,
    /// `SELECT 1 FROM t`, which a clause may follow.
    Query,
    /// `UPDATE t`, which `SET` follows.
    Update,
    /// Nothing, for SQL text that is empty or that the statement goes on with.
    Nothing,
}

/// Checks the SQL `template` becomes in `dialect` when each interpolation is the kind at
/// its `interpolation_index` in `slots`; interpolations past the end of `slots` are
/// [`SlotKind::Unknown`].
///
/// Each slot becomes a token of its kind: a value the dialect's bound parameter, or part of
/// the name it is glued to, a literal a number or a string, an identifier or a fragment a
/// name, a call a call of a name, an unknown slot any of these, a parenthesized subquery or
/// `NULL`, and an element slot any token an unknown slot may be or, in statements, a query
/// or `UPDATE` head or nothing. Where the SQL is rejected, a slot whose kind allows several
/// tokens tries its next one, each once: a slot the error points at, or a slot beside it
/// when it points at none or at slots that have tried every token, as when the parser
/// abandons a reading that a slot broke and reports where another reading fails. A try is
/// kept when the SQL parses farther, so the template is reported only when the tries find
/// no fitting tokens, with the error of the first rendering that got farthest.
///
/// The SQL is valid when it follows one of the `shape`'s grammars; when it follows none,
/// the error is the farthest one it has as a clause its first token starts, else the one
/// it has as statements. `sqlparser` lacks parts of some databases' grammars, such as
/// SQLite's `PRAGMA` values, so before an error is reported, the same tries run with the
/// database's own grammar where one is at hand (`SqlDialect::exact_grammar`), in the
/// grammars that parse statements: the SQL is valid when it accepts a rendering, and the
/// parse shows its statement count, enclosing tokens and a misspelt keyword only.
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
    let name_prefix = &stand_in_name_prefix(template);
    let render_in = |dialect, grammar| {
        move |choices: &HashMap<usize, usize>| {
            RenderedSql::new(template, dialect, grammar, slots, name_prefix, choices)
        }
    };
    let render = |grammar| render_in(dialect, grammar);
    // No slot's first stand-in is a keyword, so stand-ins do not start a clause.
    let first_token =
        render(Grammar::Statements)(&HashMap::new()).first_token(parser_dialect.as_ref());
    let grammars = || {
        shape
            .grammars()
            .iter()
            .copied()
            .filter(|grammar| grammar.fits_start(first_token.as_ref()))
    };
    // The failure to report: the farthest as a clause the first token starts, else as
    // statements.
    let mut reported: Option<(Grammar, RenderedSql<'_>, ParseFailure)> = None;
    for grammar in grammars() {
        let (sql, failure) = match search(render(grammar), |sql| {
            sql.parse(parser_dialect.as_ref(), grammar)
        }) {
            ControlFlow::Break(parsed) => return Ok(parsed),
            ControlFlow::Continue(best) => best,
        };
        match (grammar, &reported) {
            (Grammar::After(_) | Grammar::Statements, None) => {
                reported = Some((grammar, sql, failure));
            }
            (Grammar::After(_), Some((_, best, best_failure)))
                if sql.progress(&failure) > best.progress(best_failure) =>
            {
                reported = Some((grammar, sql, failure));
            }
            _ => {}
        }
    }
    let (grammar, sql, failure) = reported.expect("every shape tries statements");
    if sql.has_fragment() {
        return Ok(None);
    }
    let exact_grammars = dialect.exact_grammars();
    for exact in exact_grammars {
        for exact_grammar in grammars().filter(|grammar| grammar.parses_statements()) {
            let render = render_in(exact.dialect, exact_grammar);
            if let ControlFlow::Break(parsed) = search_every(render, |sql| {
                sql.parse_exact(parser_dialect.as_ref(), exact_grammar, exact.parse)
            }) {
                return Ok(parsed.map(|parsed| ParsedSql {
                    misspelt_keyword: sql.misspelt_keyword(
                        parser_dialect.as_ref(),
                        grammar,
                        &failure,
                        *exact,
                    ),
                    ..parsed
                }));
            }
        }
    }
    if exact_grammars.iter().all(|exact| exact.dialect != dialect)
        && grammar == Grammar::Statements
        && sql.fails_at_statement_kind(parser_dialect.as_ref(), &failure)
    {
        // `sqlparser` lacks the statement, and the database's own grammar is not at hand.
        return Ok(None);
    }
    Err(sql.error(failure))
}

/// Whether the static text beside the segment at `token_index` ends or starts with a
/// letter, digit or underscore, which a name the segment becomes joins.
fn joins_name(template: &TemplateInput, token_index: usize) -> bool {
    let static_text = |index: Option<usize>| match index.and_then(|i| template.segments.get(i)) {
        Some(TemplateSegment::StaticText(text)) => text.as_str(),
        _ => "",
    };
    let is_name_char = |ch: char| ch.is_alphanumeric() || ch == '_';
    static_text(token_index.checked_sub(1))
        .chars()
        .next_back()
        .is_some_and(is_name_char)
        || static_text(Some(token_index + 1))
            .chars()
            .next()
            .is_some_and(is_name_char)
}

/// Tries the renderings `render` makes of the template, by the stand-in each interpolation
/// holds, until `parse` accepts one: every slot first holds its first stand-in, and where
/// the SQL is rejected, [`RenderedSql::slot_to_try`] picks a slot to hold its next one. A
/// try is kept when the SQL parses farther. Breaks with what `parse` returns for the
/// rendering it accepts, else goes on with the first rendering that got farthest and its
/// failure.
fn search<'a>(
    render: impl Fn(&HashMap<usize, usize>) -> RenderedSql<'a>,
    parse: impl Fn(&RenderedSql<'a>) -> Result<Option<ParsedSql>, ParseFailure>,
) -> ControlFlow<Option<ParsedSql>, (RenderedSql<'a>, ParseFailure)> {
    // The stand-in each interpolation holds in the rendering that got farthest, and the
    // last one it has tried, by `interpolation_index`.
    let mut choices = HashMap::new();
    let mut tried = HashMap::new();
    let first = render(&choices);
    let mut best = match parse(&first) {
        Ok(parsed) => return ControlFlow::Break(parsed),
        Err(failure) => (first, failure),
    };
    // The interpolations the rendering that got farthest has failed at.
    let mut rejected = best.0.slots_at(&best.1).collect::<HashSet<_>>();
    while let Some(index) = best.0.slot_to_try(&best.1, &tried, &rejected) {
        let choice = tried.entry(index).or_insert(0);
        *choice += 1;
        let mut next_choices = choices.clone();
        next_choices.insert(index, *choice);
        let sql = render(&next_choices);
        match parse(&sql) {
            Ok(parsed) => return ControlFlow::Break(parsed),
            Err(failure) if sql.progress(&failure) > best.0.progress(&best.1) => {
                rejected.extend(sql.slots_at(&failure));
                best = (sql, failure);
                choices = next_choices;
            }
            Err(_) => {}
        }
    }
    ControlFlow::Continue(best)
}

/// The renderings [`search_every`] tries at most.
const EVERY_RENDERING: usize = 256;

/// Tries [`search`]'s renderings, then every combination of the stand-ins the slots may
/// hold but nothing, when there are at most [`EVERY_RENDERING`] of them, until `parse`
/// accepts one. A database's parser may give no error position, as `pg_query` does not,
/// and then no failure says which slot to try next: in `PASSWORD {pw:l} VALID UNTIL
/// {expiry:l}` both slots must hold a string. A slot holds nothing only where [`search`]
/// tries it, after the SQL fails at the slot.
fn search_every<'a>(
    render: impl Fn(&HashMap<usize, usize>) -> RenderedSql<'a>,
    parse: impl Fn(&RenderedSql<'a>) -> Result<Option<ParsedSql>, ParseFailure>,
) -> ControlFlow<Option<ParsedSql>> {
    if let ControlFlow::Break(parsed) = search(&render, &parse) {
        return ControlFlow::Break(parsed);
    }
    let counts = render(&HashMap::new())
        .slots()
        .map(|(_, slot)| {
            let stand_ins = slot.kind.stand_ins().iter();
            let count = stand_ins.take_while(|s| **s != StandIn::Nothing).count();
            (slot.interpolation.interpolation_index, count)
        })
        .filter(|(_, count)| *count > 1)
        .collect::<Vec<_>>();
    let renderings = counts
        .iter()
        .try_fold(1usize, |product, (_, count)| product.checked_mul(*count));
    if renderings.is_none_or(|renderings| renderings > EVERY_RENDERING) {
        return ControlFlow::Continue(());
    }
    let mut choices = counts
        .iter()
        .map(|(index, _)| (*index, 0))
        .collect::<HashMap<_, _>>();
    loop {
        if let Ok(parsed) = parse(&render(&choices)) {
            return ControlFlow::Break(parsed);
        }
        // The next combination, counting with each slot as a digit.
        let mut carried = true;
        for (index, count) in &counts {
            let choice = choices.entry(*index).or_insert(0);
            *choice += 1;
            if *choice < *count {
                carried = false;
                break;
            }
            *choice = 0;
        }
        if carried {
            return ControlFlow::Continue(());
        }
    }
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
    dialect: SqlDialect,
    text: String,
    /// Character offset of each line start; `sqlparser` locations count characters.
    line_starts: Vec<usize>,
    char_len: usize,
    pieces: Vec<Piece<'a>>,
}

/// One template segment in the rendered SQL, as a range of character offsets.
#[derive(Clone)]
struct Piece<'a> {
    start: usize,
    end: usize,
    token_index: usize,
    slot: Option<Slot<'a>>,
}

#[derive(Clone)]
struct Slot<'a> {
    interpolation: &'a TemplateInterpolation,
    kind: SlotKind,
    /// The stand-in name, or `None` when the stand-in is not a name.
    name: Option<String>,
    /// Whether the slot is written as the dialect's parameter, not glued to a name.
    parameter: bool,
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
        grammar: Grammar,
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
                    let kind = grammar.slot_kind(slots.get(index).copied().unwrap_or_default());
                    let choice = choices.get(&index).copied().unwrap_or(0);
                    let chosen = kind.stand_ins()[choice];
                    let (stand_in, name) = match chosen {
                        StandIn::Name => {
                            let name = format!("{name_prefix}_{index}_");
                            (name.clone(), Some(name))
                        }
                        // A parameter glued to a name, as in `logs_{day}`, is read as part
                        // of it, as PostgreSQL reads `logs_$1`, in every dialect.
                        StandIn::Parameter if joins_name(template, token_index) => {
                            value_ordinal += 1;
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
                        StandIn::Null => ("NULL".to_string(), None),
                        // The whole call is the name, so a message names the interpolation
                        // for it, and an IN operand tells it from `{f}()`.
                        StandIn::Call => {
                            let call = format!("{name_prefix}_{index}_()");
                            (call.clone(), Some(call))
                        }
                        StandIn::Select => ("SELECT 1".to_string(), None),
                        StandIn::Query => ("SELECT 1 FROM t_linter_query".to_string(), None),
                        StandIn::Update => ("UPDATE t_linter_query".to_string(), None),
                        StandIn::Nothing => (String::new(), None),
                    };
                    text.push_str(&stand_in);
                    char_len += stand_in.chars().count();
                    let parameter = chosen == StandIn::Parameter && name.is_none();
                    Some(Slot {
                        interpolation,
                        kind,
                        name,
                        parameter,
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
        Self {
            dialect,
            line_starts: line_starts(&text),
            text,
            char_len,
            pieces,
        }
    }

    /// The SQL with `replacement` in place of the text from `start` to `end`, which is
    /// static text.
    fn replaced(&self, start: usize, end: usize, replacement: &str) -> Self {
        let replacement_len = replacement.chars().count();
        let moved = |offset: usize| {
            if offset < end {
                offset
            } else {
                offset - end + start + replacement_len
            }
        };
        let text = self
            .text
            .chars()
            .take(start)
            .chain(replacement.chars())
            .chain(self.text.chars().skip(end))
            .collect::<String>();
        Self {
            dialect: self.dialect,
            line_starts: line_starts(&text),
            text,
            char_len: moved(self.char_len),
            pieces: self
                .pieces
                .iter()
                .map(|piece| Piece {
                    start: moved(piece.start),
                    end: moved(piece.end),
                    ..piece.clone()
                })
                .collect(),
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
        let (host, tail) = match grammar {
            Grammar::After(host) => (host.tokens(dialect), Vec::new()),
            Grammar::Before(tail) => (Vec::new(), tail.tokens(dialect)),
            _ => (Vec::new(), Vec::new()),
        };
        let tokens = host
            .into_iter()
            .chain(tokens)
            .chain(tail)
            .collect::<Vec<_>>();
        // A clause counts as one statement.
        let parsed = match grammar {
            Grammar::Statements | Grammar::After(_) | Grammar::Before(_) => self.parse_tokens(
                dialect,
                tokens,
                &significant_spans,
                |parser| parse_statements(parser, self.dialect),
                Vec::len,
            ),
            Grammar::Expressions => self.parse_tokens(
                dialect,
                tokens,
                &significant_spans,
                |parser| parser.parse_comma_separated(Parser::parse_expr),
                |_| 1,
            ),
            Grammar::OrderByItems => self.parse_tokens(
                dialect,
                tokens,
                &significant_spans,
                |parser| parser.parse_comma_separated(Parser::parse_order_by_expr),
                |_| 1,
            ),
            Grammar::FromItems => self.parse_tokens(
                dialect,
                tokens,
                &significant_spans,
                |parser| parser.parse_comma_separated(Parser::parse_table_and_joins),
                |_| 1,
            ),
        };
        parsed.map(|parsed| {
            parsed.map(|parsed| ParsedSql {
                enclosing_tokens,
                ..parsed
            })
        })
    }

    /// Parses the SQL in `grammar`, which parses statements, with `exact_parser`, a
    /// database's [`ExactGrammar::parse`], after the host's SQL or before the tail's.
    fn parse_exact(
        &self,
        dialect: &dyn Dialect,
        grammar: Grammar,
        exact_parser: ExactParse,
    ) -> Result<Option<ParsedSql>, ParseFailure> {
        let (host, tail) = match grammar {
            Grammar::After(host) => (format!("{} ", host.sql()), String::new()),
            // On a new line, past a line comment that ends the template.
            Grammar::Before(tail) => (String::new(), format!("\n{}", tail.sql())),
            _ => (String::new(), String::new()),
        };
        let sql = format!("{host}{}{tail}", self.text);
        // A bound parameter is an expression, which fits in a cast wherever SQL takes it,
        // while libpg_query also takes `$1` where PostgreSQL takes only a constant, as
        // normalized queries write it, such as `SET x = $1`, `PASSWORD $1` or `id $1`, a
        // typed literal. Grouping parentheses would not do: `id ($1)` calls `id`. A
        // parameter glued to a name is part of the name. A failure in a cast is at no token
        // of the SQL.
        let parsed = exact_parser(&sql).and_then(|statement_count| {
            if !self
                .slots()
                .any(|(_, slot)| slot.parameter && slot.kind.is_value())
            {
                return Ok(statement_count);
            }
            let in_casts = self
                .pieces
                .iter()
                .map(|piece| {
                    let text = self.rendered_text(piece.start, piece.end);
                    match &piece.slot {
                        Some(slot) if slot.parameter && slot.kind.is_value() => {
                            format!("CAST({text} AS text)")
                        }
                        _ => text,
                    }
                })
                .collect::<String>();
            exact_parser(&format!("{host}{in_casts}{tail}"))
                .map(|_| statement_count)
                .map_err(|(message, _)| (message, None))
        });
        match parsed {
            Ok(statement_count) => Ok(Some(ParsedSql {
                statement_count,
                enclosing_tokens: Tokenizer::new(dialect, &self.text)
                    .tokenize_with_location()
                    .map(|tokens| self.enclosing_tokens(&tokens))
                    .unwrap_or_default(),
                ..ParsedSql::default()
            })),
            // A failure in the tail is at the end of the SQL.
            Err((message, offset)) => Err(ParseFailure {
                message,
                range: offset
                    .and_then(|offset| sql.get(..offset))
                    .and_then(|before| before.chars().count().checked_sub(host.len()))
                    .map(|start| {
                        let start = start.min(self.char_len);
                        (start, start)
                    }),
            }),
        }
    }

    /// Parses `tokens` to their end with `parse`, which returns the statements or the
    /// clause items that `count` counts as statements.
    fn parse_tokens<'d, T: Visit>(
        &self,
        dialect: &'d dyn Dialect,
        tokens: Vec<TokenWithSpan>,
        significant_spans: &[Span],
        parse: impl Fn(&mut Parser<'d>) -> Result<T, ParserError>,
        count: impl FnOnce(&T) -> usize,
    ) -> Result<Option<ParsedSql>, ParseFailure> {
        let parse_all = |tokens: Vec<TokenWithSpan>| {
            let mut parser = Parser::new(dialect).with_tokens_with_locations(tokens);
            let ast =
                parse(&mut parser).and_then(|ast| parser.expect_token(&Token::EOF).map(|_| ast));
            (parser, ast)
        };
        let (parser, error) = match parse_all(tokens) {
            (parser, Ok(ast)) => {
                let (parsed, string_identifiers) =
                    self.parsed(count(&ast), &ast, significant_spans);
                let tokens = parser.into_tokens();
                return match self.string_object_name(&string_identifiers, &tokens, |tokens| {
                    parse_all(tokens).1.is_ok()
                }) {
                    Some(failure) => Err(failure),
                    None => Ok(Some(parsed)),
                };
            }
            (parser, Err(error)) => (parser, error),
        };
        let (message, location) = match error {
            ParserError::TokenizerError(message) | ParserError::ParserError(message) => {
                split_location(message)
            }
            ParserError::RecursionLimitExceeded => return Ok(None),
        };
        let range = match location {
            Some(location) => Some(self.location_range(location, significant_spans)),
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

    /// The failure of SQL that `sqlparser` reads with a single-quoted string as an object
    /// name, such as `DROP TABLE 'users'`, in a dialect that takes no string there: a
    /// string of `string_identifiers`, the identifiers the parse read from strings, where
    /// the parser also takes the string as the first part of a qualified name,
    /// `'users'.part`, as it does in object names and not in the one-token names a grammar
    /// may write as strings, such as enum labels. `parses` tells whether tokens parse as
    /// the SQL did.
    fn string_object_name(
        &self,
        string_identifiers: &[Span],
        tokens: &[TokenWithSpan],
        parses: impl Fn(Vec<TokenWithSpan>) -> bool,
    ) -> Option<ParseFailure> {
        if self.dialect.takes_string_object_names() {
            return None;
        }
        let (_, token) = tokens.iter().enumerate().find(|(at, token)| {
            matches!(token.token, Token::SingleQuotedString(_))
                && string_identifiers.contains(&token.span)
                && parses(
                    [
                        &tokens[..=*at],
                        &[Token::Period, Token::make_word("t_linter_part", None)]
                            .map(TokenWithSpan::wrap),
                        &tokens[at + 1..],
                    ]
                    .concat(),
                )
        })?;
        Some(ParseFailure {
            message: format!("Expected: identifier, found: {}", token.token),
            range: Some(self.span_range(token.span)),
        })
    }

    /// What `ast`, the parse of the SQL, shows, and the spans of the identifiers in it that
    /// `sqlparser` read from single-quoted strings.
    fn parsed(
        &self,
        statement_count: usize,
        ast: &impl Visit,
        token_spans: &[Span],
    ) -> (ParsedSql, Vec<Span>) {
        let mut walk = AstWalk {
            sql: self,
            token_spans,
            in_operands: BTreeMap::new(),
            string_identifiers: Vec::new(),
            static_placeholders: Vec::new(),
            constant_positions: BTreeMap::new(),
            statements_with_own_parameters: 0,
            statements_take_parameters: Vec::new(),
        };
        let _ = ast.visit(&mut walk);
        let parsed = ParsedSql {
            statement_count,
            in_operands: walk.in_operands,
            static_placeholders: walk.static_placeholders,
            constant_positions: walk.constant_positions,
            ..ParsedSql::default()
        };
        (parsed, walk.string_identifiers)
    }

    /// The interpolation that is on its own the right side of `expr`, an `IN` predicate:
    /// its only list item, or its whole subquery or table. The template writes the
    /// interpolation as a list item when the token before it is `(`.
    fn in_operand(&self, expr: &Expr, token_spans: &[Span]) -> Option<(usize, InOperand)> {
        let Expr::In { target, .. } = expr else {
            return None;
        };
        let span = match target {
            InTarget::List(items) if items.len() == 1 && is_stand_in(&items[0], self) => {
                items[0].span()
            }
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

    /// The SQL's first token other than whitespace and comments.
    fn first_token(&self, dialect: &dyn Dialect) -> Option<Token> {
        Tokenizer::new(dialect, &self.text)
            .tokenize()
            .ok()?
            .into_iter()
            .find(|token| !matches!(token, Token::Whitespace(_)))
    }

    /// Whether `failure` is at the keyword that names the statement's kind, a kind that
    /// `sqlparser` knows in another dialect but not in this one: the statement's first
    /// word, such as `LISTEN`, or the object type after `CREATE`, `ALTER` or `DROP` and
    /// `OR REPLACE`, `TEMPORARY` or `UNIQUE`, such as MySQL's `CREATE FUNCTION`. Another
    /// dialect knows the kind when it parses past the keyword. A misspelt word, or a
    /// clause's keyword such as `WHERE`, starts no statement in any dialect.
    fn fails_at_statement_kind(&self, dialect: &dyn Dialect, failure: &ParseFailure) -> bool {
        let Some((failure_start, _)) = failure.range else {
            return false;
        };
        let Ok(tokens) = Tokenizer::new(dialect, &self.text).tokenize_with_location() else {
            return false;
        };
        let read = tokens
            .iter()
            .filter(|token| !matches!(token.token, Token::Whitespace(_)))
            .map(|token| (&token.token, self.span_range(token.span)))
            .take_while(|(_, (start, _))| *start <= failure_start)
            .collect::<Vec<_>>();
        let statement = match read
            .iter()
            .rposition(|(token, _)| matches!(token, Token::SemiColon))
        {
            Some(semicolon) => &read[semicolon + 1..],
            None => &read[..],
        };
        let keyword = |token: &Token| match token {
            Token::Word(word) if word.quote_style.is_none() => Some(word.keyword),
            _ => None,
        };
        let Some(((kind, (start, _)), before)) = statement.split_last() else {
            return false;
        };
        if *start != failure_start || matches!(keyword(kind), None | Some(Keyword::NoKeyword)) {
            return false;
        }
        let at_kind = match before.split_first() {
            None => true,
            Some(((first, _), modifiers)) => {
                matches!(
                    keyword(first),
                    Some(Keyword::CREATE | Keyword::ALTER | Keyword::DROP)
                ) && modifiers.iter().all(|(token, _)| {
                    matches!(
                        keyword(token),
                        Some(
                            Keyword::OR
                                | Keyword::REPLACE
                                | Keyword::TEMP
                                | Keyword::TEMPORARY
                                | Keyword::UNIQUE
                        )
                    )
                })
            }
        };
        at_kind
            && SqlDialect::ALL
                .into_iter()
                .filter(|other| *other != self.dialect)
                .any(|other| {
                    match self.parse(other.parser_dialect().as_ref(), Grammar::Statements) {
                        Ok(_) => true,
                        Err(other_failure) => other_failure
                            .range
                            .is_some_and(|(other_start, _)| other_start > failure_start),
                    }
                })
    }

    /// The word of the static text that `failure`, `sqlparser`'s in `grammar`, is at, or
    /// the one just before it when it is at another token, when it is close to one of the
    /// database's keywords but not one, so the database read it as a name: an edit away,
    /// or two in a word of six letters or more, and with the keyword in its place
    /// `sqlparser` reads past the failure. Of the keywords that are, the closest.
    fn misspelt_keyword(
        &self,
        dialect: &dyn Dialect,
        grammar: Grammar,
        failure: &ParseFailure,
        exact: ExactGrammar,
    ) -> Option<MisspeltKeyword> {
        let (failure_start, _) = failure.range?;
        let tokens = Tokenizer::new(dialect, &self.text)
            .tokenize_with_location()
            .ok()?;
        let read = tokens
            .iter()
            .filter(|token| !matches!(token.token, Token::Whitespace(_)))
            .map(|token| (&token.token, self.span_range(token.span)))
            .take_while(|(_, (start, _))| *start <= failure_start)
            .collect::<Vec<_>>();
        let (token, (start, end)) = match read.as_slice() {
            [.., at @ (Token::Word(_), (start, _))] if *start == failure_start => *at,
            [.., before, (_, (start, _))] if *start == failure_start => *before,
            [.., before] => *before,
            [] => return None,
        };
        let Token::Word(word) = token else {
            return None;
        };
        if word.quote_style.is_some()
            || self.slots_in(start, end).next().is_some()
            || (exact.is_keyword)(&word.value)
        {
            return None;
        }
        let word_len = word.value.chars().count();
        let max_edits = if word_len < 6 { 1 } else { 2 };
        let upper = word.value.to_uppercase();
        let mut keywords = sqlparser::keywords::ALL_KEYWORDS
            .iter()
            .map(|keyword| {
                (
                    edit_distance(&upper, keyword),
                    keyword.len().abs_diff(word_len),
                    *keyword,
                )
            })
            .filter(|(edits, _, _)| *edits <= max_edits)
            .collect::<Vec<_>>();
        keywords.sort_unstable();
        // Where `sqlparser` reads past the failure: after the keyword when the failure is
        // at the word, else after the token the failure is at.
        let past = |keyword: &str| {
            if failure_start < end {
                start + keyword.chars().count()
            } else {
                failure_start - end + start + keyword.chars().count() + 1
            }
        };
        let keyword = keywords
            .into_iter()
            .map(|(_, _, keyword)| keyword)
            .filter(|keyword| (exact.is_keyword)(keyword))
            .find(
                |keyword| match self.replaced(start, end, keyword).parse(dialect, grammar) {
                    Ok(_) => true,
                    Err(failure) => failure.range.is_some_and(|(at, _)| at >= past(keyword)),
                },
            )?;
        Some(MisspeltKeyword {
            word: word.value.clone(),
            keyword,
            database: exact.dialect.database_name(),
            span: self.source_span(start, end),
        })
    }

    fn has_fragment(&self) -> bool {
        self.slots()
            .any(|(_, slot)| slot.kind == SlotKind::Fragment)
    }

    /// The `interpolation_index` of the slot to try next, whose kind has a stand-in after
    /// the last one `tried`: one the failure points at, or, when it points at static text or
    /// at slots that have no stand-in left, as when the parser gave up on an earlier reading
    /// or an earlier try moved the error past the slot, one of the slots beside it, such as
    /// a statement head before a parameter. There a slot is tried as nothing only when
    /// it is one of the `rejected` slots, which a failure has pointed at: nothing in place
    /// of another slot would let a misspelt keyword after it, as in `= {x} ODER BY`, parse
    /// in its place and move the error past the keyword.
    fn slot_to_try(
        &self,
        failure: &ParseFailure,
        tried: &HashMap<usize, usize>,
        rejected: &HashSet<usize>,
    ) -> Option<usize> {
        let next = |slot: &&Slot<'a>| {
            let index = slot.interpolation.interpolation_index;
            let choice = tried.get(&index).copied().unwrap_or(0) + 1;
            slot.kind.stand_ins().get(choice).copied()
        };
        failure
            .range
            .into_iter()
            .flat_map(|(start, end)| self.slots_in(start, end))
            .find(|slot| next(slot).is_some())
            .or_else(|| {
                self.slots_beside(failure).find(|slot| {
                    next(slot).is_some_and(|stand_in| {
                        stand_in != StandIn::Nothing
                            || rejected.contains(&slot.interpolation.interpolation_index)
                    })
                })
            })
            .map(|slot| slot.interpolation.interpolation_index)
    }

    /// The slots beside a failure: the last one before it, whose stand-in the parser read
    /// the failing text after, and the first one after it, which the parser looks ahead
    /// to. Slots farther away would cost a parse of the whole template for each of
    /// their stand-ins, so the tries for a misspelt keyword would grow with the square of
    /// the slot count.
    fn slots_beside(&self, failure: &ParseFailure) -> impl Iterator<Item = &Slot<'a>> {
        let start = failure.range.map_or(usize::MAX, |(start, _)| start);
        let before = self.slots().filter(|(piece, _)| piece.start < start).last();
        let after = self.slots().find(|(piece, _)| start <= piece.start);
        before.into_iter().chain(after).map(|(_, slot)| slot)
    }

    /// The `interpolation_index` of each slot the failure points at.
    fn slots_at(&self, failure: &ParseFailure) -> impl Iterator<Item = usize> {
        failure
            .range
            .into_iter()
            .flat_map(|(start, end)| self.slots_in(start, end))
            .map(|slot| slot.interpolation.interpolation_index)
    }

    /// Where in the template the parse failed; anywhere in an interpolation's stand-in is
    /// its start, so stand-ins of any length compare the same.
    fn progress(&self, failure: &ParseFailure) -> Option<(usize, usize)> {
        let (start, _) = failure.range?;
        let position = self.position_at(start);
        Some((position.token_index, position.offset))
    }

    /// The interpolations inside a token of `tokens` that starts before them, or, for a
    /// name, that takes in static text next to them.
    fn enclosing_tokens(&self, tokens: &[TokenWithSpan]) -> BTreeMap<usize, EnclosingToken> {
        tokens
            .iter()
            .filter_map(|token| Some((EnclosingToken::of(&token.token)?, token.span)))
            .flat_map(|(enclosing, span)| {
                let (start, end) = self.span_range(span);
                self.slots()
                    .filter(move |(piece, _)| match enclosing {
                        EnclosingToken::Name => {
                            (start < piece.start
                                && piece.start < end
                                && self.is_static_at(piece.start - 1))
                                || (start < piece.end
                                    && piece.end < end
                                    && self.is_static_at(piece.end))
                        }
                        _ => start < piece.start && piece.start < end,
                    })
                    .map(move |(_, slot)| (slot.interpolation.interpolation_index, enclosing))
            })
            .collect()
    }

    /// Whether the character at `offset` is the template's static text.
    fn is_static_at(&self, offset: usize) -> bool {
        self.pieces
            .iter()
            .find(|piece| piece.start <= offset && offset < piece.end)
            .is_some_and(|piece| piece.slot.is_none())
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
                kind if kind.is_value() => message.push_str(", which is passed as a value"),
                SlotKind::Literal => message.push_str(", which is passed as a literal"),
                SlotKind::Identifier => message.push_str(", which is passed as an identifier"),
                _ => {}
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

/// One walk over the parse of `sql`, for what [`RenderedSql::parsed`] returns.
struct AstWalk<'s, 'a> {
    sql: &'s RenderedSql<'a>,
    token_spans: &'s [Span],
    in_operands: BTreeMap<usize, InOperand>,
    string_identifiers: Vec<Span>,
    static_placeholders: Vec<StaticPlaceholder>,
    constant_positions: BTreeMap<usize, ConstantPosition>,
    /// How many statements around the node name their own parameters.
    statements_with_own_parameters: usize,
    /// Whether PostgreSQL takes parameters in each statement around the node, innermost
    /// last.
    statements_take_parameters: Vec<bool>,
}

impl AstWalk<'_, '_> {
    /// The interpolation whose stand-in is `value`, a placeholder.
    fn parameter_stand_in(&self, value: &ValueWithSpan) -> Option<usize> {
        let Value::Placeholder(_) = value.value else {
            return None;
        };
        let (start, end) = self.sql.span_range(value.span);
        self.sql
            .slots()
            .find(|(piece, _)| piece.start <= start && end <= piece.end)
            .map(|(_, slot)| slot.interpolation.interpolation_index)
    }
}

impl Visitor for AstWalk<'_, '_> {
    type Break = ();

    fn pre_visit_statement(&mut self, statement: &Statement) -> ControlFlow<Self::Break> {
        if names_own_parameters(statement) {
            self.statements_with_own_parameters += 1;
        }
        self.statements_take_parameters
            .push(takes_parameters(statement));
        ControlFlow::Continue(())
    }

    fn post_visit_statement(&mut self, statement: &Statement) -> ControlFlow<Self::Break> {
        if names_own_parameters(statement) {
            self.statements_with_own_parameters -= 1;
        }
        self.statements_take_parameters.pop();
        ControlFlow::Continue(())
    }

    fn pre_visit_value(&mut self, value: &ValueWithSpan) -> ControlFlow<Self::Break> {
        let Value::Placeholder(text) = &value.value else {
            return ControlFlow::Continue(());
        };
        match self.parameter_stand_in(value) {
            Some(index) => {
                if self.statements_take_parameters.last() == Some(&false) {
                    self.constant_positions
                        .insert(index, ConstantPosition::Statement);
                }
            }
            // `@name` is a variable in MySQL and SQL Server, and a parameter in SQLite.
            None if (self.sql.dialect == SqlDialect::Sqlite || !text.starts_with('@'))
                && self.statements_with_own_parameters == 0 =>
            {
                let (start, end) = self.sql.span_range(value.span);
                self.static_placeholders.push(StaticPlaceholder {
                    text: text.clone(),
                    span: self.sql.source_span(start, end),
                });
            }
            None => {}
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        self.in_operands
            .extend(self.sql.in_operand(expr, self.token_spans));
        let typed_literal_value = match expr {
            Expr::Interval(interval) => match interval.value.as_ref() {
                Expr::Value(value) => Some(value),
                _ => None,
            },
            Expr::TypedString(typed) => Some(&typed.value),
            _ => None,
        };
        if let Some(index) = typed_literal_value.and_then(|value| self.parameter_stand_in(value)) {
            // In a statement that takes no parameters, the statement is the position.
            self.constant_positions
                .entry(index)
                .or_insert(ConstantPosition::TypedLiteral);
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_ident(&mut self, ident: &Ident) -> ControlFlow<Self::Break> {
        if ident.quote_style == Some('\'') {
            self.string_identifiers.push(ident.span);
        }
        ControlFlow::Continue(())
    }
}

/// Whether `expr` is one stand-in of `sql`, in grouping parentheses or not. `sqlparser`
/// gives an operator or a cast the span of its operand, and a call the span of its name, so
/// the span alone does not show it: a call is one when it is a call stand-in, not `{f}()`.
fn is_stand_in(expr: &Expr, sql: &RenderedSql<'_>) -> bool {
    match expr {
        Expr::Nested(inner) => is_stand_in(inner, sql),
        Expr::Identifier(_) | Expr::Value(_) | Expr::Subquery(_) => true,
        Expr::Function(call) => sql
            .slots()
            .any(|(_, slot)| slot.name.as_deref() == Some(call.to_string().as_str())),
        _ => false,
    }
}

/// Whether the statement's placeholders are its own parameters: `PREPARE`'s, or a
/// function's or procedure's in its body.
fn names_own_parameters(statement: &Statement) -> bool {
    matches!(
        statement,
        Statement::Prepare { .. }
            | Statement::CreateFunction(_)
            | Statement::CreateProcedure { .. }
    )
}

/// Whether PostgreSQL takes bound parameters in the statement, as its parse analysis does
/// for the statements it plans, and for `EXPLAIN`, `DECLARE`, `CREATE TABLE AS`, `EXECUTE`
/// and `CALL`, which plan one or take expressions; its other statements, such as `SET`,
/// `CREATE ROLE` or `CREATE VIEW`, reject them.
fn takes_parameters(statement: &Statement) -> bool {
    match statement {
        Statement::Query(_)
        | Statement::Insert(_)
        | Statement::Update(_)
        | Statement::Delete(_)
        | Statement::Merge(_)
        | Statement::Explain { .. }
        | Statement::Declare { .. }
        | Statement::Execute { .. }
        | Statement::Call(_) => true,
        Statement::CreateTable(table) => table.query.is_some(),
        _ => false,
    }
}

fn next_token(token_index: usize) -> SourcePosition {
    SourcePosition {
        token_index: token_index + 1,
        offset: 0,
    }
}

/// The statements of the SQL, as [`Parser::parse_statements`] parses them, with `None` for
/// each `DO` in a dialect that takes it.
fn parse_statements(
    parser: &mut Parser<'_>,
    dialect: SqlDialect,
) -> Result<Vec<Option<Statement>>, ParserError> {
    let mut statements = Vec::new();
    let mut delimited = true;
    loop {
        while parser.consume_token(&Token::SemiColon) {
            delimited = true;
        }
        match &parser.peek_token_ref().token {
            Token::EOF => break,
            Token::Word(word) if !delimited && word.keyword == Keyword::END => break,
            _ if !delimited => {
                return parser.expected_ref("end of statement", parser.peek_token_ref());
            }
            _ => {}
        }
        statements.push(if dialect.takes_do() && parser.parse_keyword(Keyword::DO) {
            parse_do_options(parser)?;
            None
        } else {
            Some(parser.parse_statement()?)
        });
        delimited = false;
    }
    Ok(statements)
}

/// The options of PostgreSQL's `DO` after the keyword: the code, a string, and `LANGUAGE`
/// with a name or a string, in any order, at least one.
fn parse_do_options(parser: &mut Parser<'_>) -> Result<(), ParserError> {
    for options in 0.. {
        let language = parser.parse_keyword(Keyword::LANGUAGE);
        match parser.peek_token_ref().token {
            Token::SingleQuotedString(_)
            | Token::DollarQuotedString(_)
            | Token::EscapedStringLiteral(_)
            | Token::UnicodeStringLiteral(_) => {
                parser.next_token();
            }
            _ if language => {
                parser.parse_identifier()?;
            }
            _ if options == 0 => {
                return parser.expected_ref("string literal", parser.peek_token_ref());
            }
            _ => break,
        }
    }
    Ok(())
}

/// A database's parse of SQL: the statement count of SQL its grammar takes, or its error
/// and the byte offset of the token the error is at, when it says.
type ExactParse = fn(&str) -> Result<usize, (String, Option<usize>)>;

/// A database's own grammar.
#[derive(Clone, Copy)]
struct ExactGrammar {
    /// The dialect the SQL is rendered in for the database, as its parameters are written,
    /// which names the database in messages.
    dialect: SqlDialect,
    parse: ExactParse,
    /// Whether a word is one of the database's keywords, in any case.
    is_keyword: fn(&str) -> bool,
}

const SQLITE_GRAMMAR: ExactGrammar = ExactGrammar {
    dialect: SqlDialect::Sqlite,
    parse: parse_sqlite,
    is_keyword: is_sqlite_keyword,
};

const POSTGRESQL_GRAMMAR: ExactGrammar = ExactGrammar {
    dialect: SqlDialect::PostgreSql,
    parse: parse_postgresql,
    is_keyword: is_postgresql_keyword,
};

/// [`ExactGrammar::is_keyword`] for SQLite, with the guard of SQLite's lexer, as the
/// lookup takes words of two bytes or more.
fn is_sqlite_keyword(word: &str) -> bool {
    word.len() >= 2
        && word.is_ascii()
        && sqlite3_parser::dialect::keyword_token(word.as_bytes()).is_some()
}

/// [`ExactGrammar::parse`] with SQLite's grammar.
fn parse_sqlite(sql: &str) -> Result<usize, (String, Option<usize>)> {
    let bump = sqlite3_parser::Bump::new();
    let mut parser = sqlite3_parser::lexer::sql::Parser::new(&bump, sql.as_bytes());
    let mut statement_count = 0;
    loop {
        match parser.next() {
            Ok(Some(_)) => statement_count += 1,
            Ok(None) => return Ok(statement_count),
            Err(error) => {
                // Lines count from 1, and columns from 1 in bytes.
                let offset = match &error {
                    sqlite3_parser::lexer::sql::Error::ParserError(_, Some(position)) => sql
                        .split_inclusive('\n')
                        .take(position.line - 1)
                        .map(str::len)
                        .sum::<usize>()
                        .checked_add(position.column - 1),
                    _ => None,
                };
                return Err((error.to_string(), offset));
            }
        }
    }
}

/// [`ExactGrammar::parse`] with PostgreSQL's grammar. `pg_query` gives no error position
/// (pganalyze/pg_query.rs#90), so [`search_every`] tries the combinations of stand-ins.
fn parse_postgresql(sql: &str) -> Result<usize, (String, Option<usize>)> {
    pg_query::split_with_parser(sql)
        .map(|statements| statements.len())
        .map_err(|error| (error.to_string(), None))
}

fn is_postgresql_keyword(word: &str) -> bool {
    matches!(
        pg_query::scan_tokens(word).as_deref(),
        Ok([token]) if token.keyword_kind != pg_query::protobuf::KeywordKind::NoKeyword as i32
    )
}

/// The edits that turn `a` into `b`: inserting, deleting or replacing a character, or
/// swapping two adjacent ones.
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.chars().collect::<Vec<_>>(), b.chars().collect::<Vec<_>>());
    // Distances from prefixes of `a` to each prefix of `b`, for the last two rows too.
    let mut rows = [Vec::new(), Vec::new(), (0..=b.len()).collect::<Vec<_>>()];
    for i in 1..=a.len() {
        rows.rotate_left(1);
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let replaced = rows[1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            row[j] = replaced.min(rows[1][j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(rows[0][j - 2] + 1);
            }
        }
        rows[2] = row;
    }
    rows[2][b.len()]
}

/// The character offset of each line start of `text`.
fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(
            text.chars()
                .enumerate()
                .filter(|(_, ch)| *ch == '\n')
                .map(|(offset, _)| offset + 1),
        )
        .collect()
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
            Grammar::Statements,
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

    /// The statement count of SQL that may be a statement or a clause.
    fn clause(
        parts: &[Part<'_>],
        dialect: SqlDialect,
        slots: &[SlotKind],
    ) -> BackendResult<Option<usize>> {
        check_template_with_slots(
            &template(parts),
            dialect,
            slots,
            SqlShape::StatementOrClause,
        )
        .map(|parsed| parsed.map(|parsed| parsed.statement_count))
    }

    fn clause_error(
        parts: &[Part<'_>],
        dialect: SqlDialect,
        slots: &[SlotKind],
    ) -> (String, SourceSpan) {
        let error = clause(parts, dialect, slots).expect_err("sql error");
        let diagnostic = &error.diagnostics[0];
        (
            diagnostic.message.clone(),
            diagnostic.span.clone().expect("error span"),
        )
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
    fn clauses_that_continue_a_query_parse_after_it() {
        let cases: &[&[Part<'_>]] = &[
            &[T("WHERE u.id = "), S("{uid}")],
            &[T("AND active = 1")],
            &[T("OR u.name = "), S("{name}")],
            &[T("JOIN users u2 ON u2.id = u.id")],
            &[T("LEFT JOIN users u2 ON u2.id = u.id")],
            &[T("ORDER BY u.name DESC NULLS LAST, u.id")],
            &[T("GROUP BY u.active HAVING count(*) > "), S("{n}")],
            &[T("LIMIT 5 OFFSET 0")],
            &[T("UNION ALL SELECT id FROM users")],
            &[T("DESC")],
            &[T("ON u2.id = u.id")],
            &[T("SET name = "), S("{name}")],
            &[T("VALUES ("), S("{a}"), T(", "), S("{b}"), T(")")],
            &[T(", u.name")],
            &[T("-- only active users\nWHERE u.active = 1")],
            &[
                T("FROM users u JOIN orders o ON o.uid = u.id WHERE u.id = "),
                S("{uid}"),
            ],
            &[T("FROM users")],
            &[T("ON CONFLICT (id) DO UPDATE SET name = excluded.name")],
            &[T("ON DUPLICATE KEY UPDATE name = VALUES(name)")],
            &[T("RETURNING id")],
            &[T("DISTINCT u.id")],
            &[T("OVER (PARTITION BY u.id ORDER BY u.created)")],
            // The head of a statement that the SQL after it completes.
            &[
                T("WITH recent AS (SELECT id FROM users WHERE id > "),
                S("{n}"),
                T(")"),
            ],
            &[T("INSERT INTO users (id, name)")],
            &[T("UPDATE users")],
        ];
        for dialect in [
            SqlDialect::Generic,
            SqlDialect::Sqlite,
            SqlDialect::PostgreSql,
        ] {
            for parts in cases {
                assert_eq!(
                    clause(parts, dialect, &[]),
                    Ok(Some(1)),
                    "{dialect}: {}",
                    rendered(&template(parts), dialect, &[])
                );
            }
            assert_eq!(
                clause(&[T("WHERE x = 1; SELECT 2")], dialect, &[]),
                Ok(Some(2))
            );
        }
        // A statement is no clause.
        assert!(check(&[T("WHERE x = 1")], SqlDialect::Generic, &[]).is_err());
        assert_eq!(
            clause(&[T("EXPLAIN QUERY PLAN")], SqlDialect::Sqlite, &[]),
            Ok(Some(1))
        );

        // A misspelt keyword starts no clause, so the SQL is reported as a statement.
        for (sql, found) in [
            ("SELEC * FROM t", "SELEC"),
            ("DELET FROM t", "DELET"),
            ("WHER x = 1", "WHER"),
            ("AN active = 1", "AN"),
            ("ODER BY id", "ODER"),
            ("JION users u2 ON u2.id = u.id", "JION"),
            ("WIHT recent AS (SELECT 1)", "WIHT"),
        ] {
            let (message, _) = clause_error(&[T(sql)], SqlDialect::Generic, &[]);
            assert_eq!(
                message,
                format!("Expected: an SQL statement, found: {found}")
            );
        }

        // The error in a clause is the clause's, in the template.
        let (message, span) = clause_error(
            &[T("WHERE u.id = = "), S("{uid}")],
            SqlDialect::Generic,
            &[],
        );
        assert_eq!(message, "Expected: an expression, found: =");
        assert_eq!(span, SourceSpan::between(position(0, 13), position(0, 14)));
        let (message, span) = clause_error(&[T("AND active =")], SqlDialect::Generic, &[]);
        assert_eq!(message, "Expected: an expression, found: EOF");
        assert_eq!(span, SourceSpan::between(position(0, 11), position(0, 12)));
        // Of the clauses a keyword starts, the one that got farthest: `ON` after a join
        // stops at `DO`.
        let (message, _) = clause_error(
            &[T("ON CONFLICT (id) DO NOTHNG")],
            SqlDialect::PostgreSql,
            &[],
        );
        assert_eq!(message, "Expected: UPDATE, found: NOTHNG");

        // The head of a statement reports its error as a statement, never naming the SQL
        // that completes it.
        let (message, span) = clause_error(
            &[T("INSERT INTO users (id, name")],
            SqlDialect::Generic,
            &[],
        );
        assert_eq!(message, "Expected: ), found: EOF");
        assert_eq!(span, SourceSpan::between(position(0, 23), position(0, 27)));
        let (message, _) = clause_error(
            &[T("WITH recent AS (SELEC id FROM users)")],
            SqlDialect::Generic,
            &[],
        );
        assert_eq!(
            message,
            "Expected: SELECT, VALUES, or a subquery in the query body, found: SELEC"
        );
    }

    #[test]
    fn element_slots_may_be_sql_text_that_composes_a_statement() {
        let slots = [SlotKind::Element; 3];
        for parts in [
            &[
                T("SELECT * FROM t u "),
                S("{joins}"),
                T(" "),
                S("{where}"),
                T(" "),
                S("{limit}"),
            ][..],
            &[
                T("SELECT * FROM t ORDER BY "),
                S("{column}"),
                T(" "),
                S("{direction}"),
            ],
            &[
                T("SELECT * FROM t WHERE id = 1 "),
                S("{extra}"),
                T(" ORDER BY id"),
            ],
            &[S("{base}"), T(" WHERE id = 1")],
            &[S("{head}"), T(" FROM t WHERE id = 1")],
            &[S("{base}"), T(" JOIN u ON u.id = t.id WHERE t.id = 1")],
            &[S("{head}"), T(" SET name = 1 WHERE id = 1")],
            // A head that may be empty or a `WITH` clause.
            &[S("{prefix}"), T(" SELECT * FROM t")],
            &[S("{prefix}"), T(" SELECT * FROM t "), S("{where}")],
        ] {
            assert_eq!(
                clause(parts, SqlDialect::Generic, &slots),
                Ok(Some(1)),
                "{}",
                rendered(&template(parts), SqlDialect::Generic, &slots)
            );
        }

        // In an expression, an element is one operand: `SELEC * FROM` is no statement.
        let (message, _) = clause_error(
            &[T("SELEC * FROM "), S("{users}")],
            SqlDialect::Generic,
            &slots,
        );
        assert_eq!(message, "Expected: an SQL statement, found: SELEC");
        let (message, _) = clause_error(
            &[T("SELECT * FROM t WHERE id = = "), S("{x}")],
            SqlDialect::Generic,
            &slots,
        );
        assert_eq!(message, "Expected: an expression, found: =");
        // A misspelt keyword after an element is not read in its place.
        let (message, _) = clause_error(
            &[T("SELECT * FROM t WHERE id = "), S("{x}"), T(" ODER BY id")],
            SqlDialect::Generic,
            &slots,
        );
        assert_eq!(message, "Expected: end of statement, found: ODER");
        // An element read as a query head leaves a misspelt keyword after it.
        let (message, _) = clause_error(
            &[S("{prefix}"), T(" SELEC * FROM t")],
            SqlDialect::Generic,
            &slots,
        );
        assert_eq!(message, "Expected: end of statement, found: *");
    }

    #[test]
    fn unknown_slots_may_be_null_and_call_slots_calls() {
        let is = [T("SELECT * FROM t WHERE a IS "), S("{x}")];
        assert_eq!(check(&is, SqlDialect::PostgreSql, &[]), Ok(Some(1)));

        let over = [T("SELECT "), S("{f}"), T(" OVER (ORDER BY id) FROM t")];
        assert_eq!(
            check(&over, SqlDialect::Generic, &[SlotKind::Call]),
            Ok(Some(1))
        );
        assert!(check(&over, SqlDialect::Generic, &[]).is_err());
        // Errors name the interpolation for the whole call.
        let (message, span) = error(
            &[T("SELECT 1 "), S("{func.count()}")],
            SqlDialect::Generic,
            &[SlotKind::Call],
        );
        assert_eq!(message, "Expected: end of statement, found: {func.count()}");
        assert_eq!(span, SourceSpan::between(position(1, 0), position(2, 0)));

        // A call stand-in is an IN operand; a call the template writes after a name is not.
        let in_operands = |parts: &[Part<'_>], slots: &[SlotKind]| {
            check_template_with_slots(
                &template(parts),
                SqlDialect::Generic,
                slots,
                SqlShape::Statement,
            )
            .map(|parsed| parsed.map(|parsed| parsed.in_operands.into_iter().collect::<Vec<_>>()))
        };
        assert_eq!(
            in_operands(
                &[T("SELECT * FROM t WHERE id IN ("), S("{f}"), T(")")],
                &[SlotKind::Call]
            ),
            Ok(Some(vec![(0, InOperand::ListItem)]))
        );
        assert_eq!(
            in_operands(
                &[T("SELECT * FROM t WHERE id IN ("), S("{f}"), T("())")],
                &[SlotKind::Identifier]
            ),
            Ok(Some(Vec::new()))
        );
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
    fn postgresql_object_names_are_never_strings() {
        for sql in [
            "SELECT * FROM public.'users'",
            "SELECT * FROM t JOIN 'u' ON true",
            "INSERT INTO users ('id') VALUES (1)",
            "UPDATE users SET 'id' = 1",
            "ALTER TABLE users RENAME TO 'u2'",
            "CREATE INDEX 'i' ON users (id)",
            "GRANT SELECT ON users TO 'bob'",
            "CREATE TYPE 'mood' AS ENUM ('sad')",
            "SELECT users.'id' FROM users",
        ] {
            let (message, _) = error(&[T(sql)], SqlDialect::PostgreSql, &[]);
            assert!(
                message.starts_with("Expected: identifier, found: '"),
                "{sql}: {message}"
            );
        }
        let (message, span) = error(&[T("DROP TABLE 'users'")], SqlDialect::PostgreSql, &[]);
        assert_eq!(message, "Expected: identifier, found: 'users'");
        assert_eq!(span, SourceSpan::between(position(0, 11), position(0, 18)));
        let (message, span) = error(
            &[T("DROP TABLE "), S("{table:l}")],
            SqlDialect::PostgreSql,
            &[SlotKind::Literal],
        );
        assert_eq!(
            message,
            "Expected: identifier, found: {table:l}, which is passed as a literal"
        );
        assert_eq!(span, SourceSpan::between(position(1, 0), position(2, 0)));
        let (message, _) = clause_error(&[T("JOIN 'u' ON true")], SqlDialect::PostgreSql, &[]);
        assert_eq!(message, "Expected: identifier, found: 'u'");

        // PostgreSQL takes a string as one token where `sqlparser` reads an identifier.
        for sql in [
            "CREATE TYPE mood AS ENUM ('sad', 'ok')",
            "ALTER TYPE mood ADD VALUE 'happy' BEFORE 'ok'",
            "ALTER TYPE mood RENAME VALUE 'sad' TO 'blue'",
            "CREATE FUNCTION f() RETURNS int LANGUAGE 'sql' RETURN 1",
            "COPY t TO STDOUT (FORMAT 'csv')",
            "SET ROLE 'admin'",
            "SET SESSION AUTHORIZATION 'bob'",
            "SET NAMES 'UTF8'",
            "CREATE EXTENSION hstore VERSION '1.4'",
            "SELECT EXTRACT('year' FROM now())",
            "CREATE SERVER s TYPE 'x' VERSION '1' FOREIGN DATA WRAPPER w OPTIONS (host 'h')",
            "CREATE FOREIGN TABLE ft (a int OPTIONS (column_name 'x')) SERVER s",
            "CREATE USER MAPPING FOR u SERVER s OPTIONS (user 'x')",
            "LOAD 'plugin'",
        ] {
            assert_eq!(
                check(&[T(sql)], SqlDialect::PostgreSql, &[]),
                Ok(Some(1)),
                "{sql}"
            );
        }
        assert_eq!(
            check(
                &[T("ALTER TYPE mood ADD VALUE "), S("{label:l}")],
                SqlDialect::PostgreSql,
                &[SlotKind::Literal]
            ),
            Ok(Some(1))
        );

        // Other dialects take a string as a name somewhere `sqlparser` reads an object name.
        for (sql, dialect) in [
            ("DROP TABLE 'users'", SqlDialect::Sqlite),
            ("DROP TABLE 'users'", SqlDialect::Generic),
            ("SELECT * FROM 'data.csv'", SqlDialect::DuckDb),
            ("SELECT 'a' COLLATE 'utf8mb4_bin'", SqlDialect::MySql),
        ] {
            assert_eq!(check(&[T(sql)], dialect, &[]), Ok(Some(1)), "{dialect}");
        }
    }

    #[test]
    fn postgresql_do_blocks_are_statements() {
        for (sql, count) in [
            ("DO $$ BEGIN RAISE NOTICE 'hi'; END $$", 1),
            ("DO $body$ BEGIN PERFORM $$x$$; END $body$;", 1),
            ("DO LANGUAGE plpgsql $$ BEGIN NULL; END $$", 1),
            ("DO $$ BEGIN NULL; END $$ LANGUAGE plpgsql", 1),
            ("DO LANGUAGE 'plpgsql' 'BEGIN RAISE NOTICE ''hi''; END'", 1),
            ("DO E'BEGIN NULL; END'", 1),
            ("DO $$ BEGIN NULL; END $$; SELECT 1", 2),
            (
                "SELECT 1;\nDO $$ BEGIN NULL; END $$;\nDO $$ BEGIN NULL; END $$",
                3,
            ),
        ] {
            assert_eq!(
                check(&[T(sql)], SqlDialect::PostgreSql, &[]),
                Ok(Some(count)),
                "{sql}"
            );
        }
        for (sql, message) in [
            ("DO", "Expected: string literal, found: EOF"),
            ("DO 1", "Expected: string literal, found: 1"),
            (
                "DO $$ BEGIN NULL; END $$ SELECT 1",
                "Expected: end of statement, found: SELECT",
            ),
            (
                "DO $$ BEGIN NULL; END $$ LANGUAGE",
                "Expected: identifier, found: EOF",
            ),
        ] {
            assert_eq!(
                error(&[T(sql)], SqlDialect::PostgreSql, &[]).0,
                message,
                "{sql}"
            );
        }
        // Later `sqlparser` releases take `DO` in the PostgreSQL dialect only.
        let (message, _) = error(&[T("DO $$ BEGIN NULL; END $$")], SqlDialect::Generic, &[]);
        assert_eq!(message, "Expected: an SQL statement, found: DO");

        // The code is a string: an interpolation in it is part of the string.
        let code = [T("DO "), S("{code}")];
        assert_eq!(
            check(&code, SqlDialect::PostgreSql, &[SlotKind::Literal]),
            Ok(Some(1))
        );
        let (message, _) = error(&code, SqlDialect::PostgreSql, &[SlotKind::Value]);
        assert_eq!(
            message,
            "Expected: string literal, found: {code}, which is passed as a value"
        );
        let parsed = check_template_with_slots(
            &template(&[
                T("DO $$ BEGIN PERFORM "),
                S("{x}"),
                T("; END $$; SELECT "),
                S("{y}"),
            ]),
            SqlDialect::PostgreSql,
            &[SlotKind::Value, SlotKind::Value],
            SqlShape::Statement,
        );
        assert_eq!(
            parsed.map(|parsed| parsed.map(|parsed| (
                parsed.statement_count,
                parsed.enclosing_tokens.into_iter().collect::<Vec<_>>()
            ))),
            Ok(Some((2, vec![(0, EnclosingToken::DollarQuotedString)])))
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
            // Glued to letters, an interpolation is part of a name.
            (
                &[T("SELECT a_"), S("{x}"), T(" FROM t")],
                SqlDialect::PostgreSql,
                token(EnclosingToken::Name),
            ),
            (
                &[T("SELECT * FROM "), S("{x}"), T("_archive")],
                SqlDialect::Sqlite,
                token(EnclosingToken::Name),
            ),
            // On their own, interpolations are tokens of their own.
            (
                &[T("SELECT '%' || "), S("{x}"), T(" || '%'")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
            (
                &[T("SELECT * FROM t WHERE a = "), S("{x}")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
            (
                &[T("SELECT * FROM "), S("{schema}"), T("."), S("{table}")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
            (
                &[T("SELECT "), S("{f}"), T("(1)")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
            // Next to another interpolation, which may hold its own spacing.
            (
                &[T("TRUNCATE TABLE "), S("{table}"), S("{cascade}")],
                SqlDialect::PostgreSql,
                none.clone(),
            ),
        ] {
            assert_eq!(enclosing(parts, dialect, &[]), expected, "{dialect}");
        }
        // PostgreSQL reads `logs_$1` as one name.
        assert_eq!(
            enclosing(
                &[T("SELECT * FROM logs_"), S("{day}")],
                SqlDialect::PostgreSql,
                &[SlotKind::Value]
            ),
            token(EnclosingToken::Name)
        );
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
    fn placeholders_the_static_text_writes_are_told_from_stand_ins() {
        let placeholders = |parts: &[Part<'_>], dialect: SqlDialect, slots: &[SlotKind]| {
            check_template_with_slots(&template(parts), dialect, slots, SqlShape::Statement).map(
                |parsed| {
                    parsed.map(|parsed| {
                        parsed
                            .static_placeholders
                            .into_iter()
                            .map(|placeholder| (placeholder.text, placeholder.span))
                            .collect::<Vec<_>>()
                    })
                },
            )
        };
        let at = |text: &str, start: usize| {
            Ok(Some(vec![(
                text.to_string(),
                SourceSpan::between(position(0, start), position(0, start + text.len())),
            )]))
        };
        let none = Ok(Some(Vec::new()));
        let value = [SlotKind::Value];
        let filter = "SELECT * FROM t WHERE id = ";
        for (sql, dialect) in [
            (":uid", SqlDialect::Generic),
            (":uid", SqlDialect::PostgreSql),
            ("$1", SqlDialect::PostgreSql),
            ("?", SqlDialect::Sqlite),
            ("?", SqlDialect::MySql),
            (":1", SqlDialect::Oracle),
        ] {
            let parts = [T(&format!("{filter}{sql} AND name = ")), S("{name}")];
            assert_eq!(
                placeholders(&parts, dialect, &value),
                at(sql, filter.len()),
                "{dialect}: {sql}"
            );
        }
        // The stand-in of an unknown slot that parses as a parameter is no placeholder.
        assert_eq!(
            placeholders(
                &[T("SELECT * FROM t LIMIT "), S("{n}")],
                SqlDialect::Snowflake,
                &[]
            ),
            none
        );

        // Casts, PostgreSQL's `?` operators, strings and comments write no parameter, nor
        // does a statement with parameters of its own, nor a MySQL variable.
        for (sql, dialect) in [
            (
                "SELECT data::jsonb ? 'a', data ?| array['a'] FROM t WHERE note = ':x' -- :y",
                SqlDialect::PostgreSql,
            ),
            (
                "PREPARE p (int) AS SELECT * FROM t WHERE id = $1",
                SqlDialect::PostgreSql,
            ),
            ("SELECT * FROM t WHERE id = @id", SqlDialect::MySql),
        ] {
            assert_eq!(placeholders(&[T(sql)], dialect, &[]), none, "{sql}");
        }
    }

    #[test]
    fn a_misspelt_keyword_after_many_interpolations_is_found_beside_them() {
        let count = 300;
        let names = (0..count)
            .map(|at| format!("c{at}"))
            .collect::<Vec<_>>()
            .join(", ");
        let head = format!("INSERT INTO t ({names}) VALUES (");
        let mut parts = vec![T(&head)];
        for at in 0..count {
            if at > 0 {
                parts.push(T(", "));
            }
            parts.push(S("{v}"));
        }
        parts.push(T(") RETURNIG id"));
        let error = check_template_with_slots(
            &template(&parts),
            SqlDialect::PostgreSql,
            &vec![SlotKind::Element; count],
            SqlShape::StatementOrClause,
        )
        .unwrap_err();
        assert_eq!(error.message, "Expected: end of statement, found: RETURNIG");
    }

    #[test]
    fn parameters_where_postgresql_takes_a_constant_are_found() {
        let positions = |sql: &str, slots: &[SlotKind]| {
            let mut parts = Vec::new();
            for (at, text) in sql.split("{x}").enumerate() {
                if at > 0 {
                    parts.push(S("{x}"));
                }
                parts.push(T(text));
            }
            check_template_with_slots(
                &template(&parts),
                SqlDialect::PostgreSql,
                slots,
                SqlShape::Statement,
            )
            .map(|parsed| parsed.map(|parsed| parsed.constant_positions.into_iter().collect()))
        };
        let value = [SlotKind::Value];
        let at = |position| Ok(Some(vec![(0, position)]));
        let none = Ok(Some(Vec::new()));
        for sql in [
            "SET statement_timeout = {x}",
            "SET LOCAL app.tenant_id = {x}",
            "CREATE ROLE app LOGIN PASSWORD {x}",
            "CREATE TABLE t (a int DEFAULT {x})",
            "CREATE VIEW v AS SELECT * FROM t WHERE a = {x}",
            "COPY (SELECT * FROM t WHERE a = {x}) TO STDOUT",
            "SET search_path = {x}; SELECT 1",
            "SET x = 1; SET y = {x}",
        ] {
            assert_eq!(
                positions(sql, &value),
                at(ConstantPosition::Statement),
                "{sql}"
            );
        }
        for sql in [
            "SELECT * FROM t WHERE ts > now() - INTERVAL {x} DAY",
            "SELECT * FROM t WHERE d = DATE {x}",
            "SELECT TIMESTAMP {x}",
        ] {
            assert_eq!(
                positions(sql, &value),
                at(ConstantPosition::TypedLiteral),
                "{sql}"
            );
        }
        for sql in [
            "SELECT * FROM t WHERE a = {x}",
            "INSERT INTO t VALUES ({x}) RETURNING id",
            "UPDATE t SET a = {x}",
            "DELETE FROM t WHERE a = {x}",
            "VALUES ({x})",
            "WITH c AS (SELECT {x}) SELECT * FROM c",
            "EXPLAIN SELECT * FROM t WHERE a = {x}",
            "CREATE TABLE t2 AS SELECT * FROM t WHERE a = {x}",
            "CALL p({x})",
            "SET x = 1; SELECT {x}",
            "SELECT * FROM t WHERE ts > now() - {x} * INTERVAL '1 day'",
            "SELECT CAST({x} AS date)",
        ] {
            assert_eq!(positions(sql, &value), none, "{sql}");
        }
        // A literal is a constant.
        assert_eq!(
            positions("SET statement_timeout = {x}", &[SlotKind::Literal]),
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
    fn sqlite_grammar_judges_sql_that_sqlparser_rejects() {
        for (sql, count) in [
            ("PRAGMA journal_mode=WAL", 1),
            ("PRAGMA foreign_keys = ON", 1),
            ("PRAGMA cache_size=-64000", 1),
            ("PRAGMA table_info(users);", 1),
            ("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL", 2),
            (
                "CREATE TRIGGER IF NOT EXISTS t_ad AFTER DELETE ON m BEGIN \
                 DELETE FROM m_fts WHERE rowid = old.rowid; END;",
                1,
            ),
            (
                "CREATE VIRTUAL TABLE IF NOT EXISTS m_fts USING fts5(key UNINDEXED, tags)",
                1,
            ),
        ] {
            // The generic dialect names no database: SQLite's grammar judges it too.
            for dialect in [SqlDialect::Sqlite, SqlDialect::Generic] {
                assert_eq!(
                    check(&[T(sql)], dialect, &[]),
                    Ok(Some(count)),
                    "{dialect:?}: {sql}"
                );
            }
            // `sqlparser` alone does not parse it.
            assert!(
                !matches!(check(&[T(sql)], SqlDialect::MySql, &[]), Ok(Some(_))),
                "{sql}"
            );
        }

        // The tries choose stand-ins by SQLite's errors: a negative PRAGMA value is a number.
        let pragma = [T("PRAGMA /* \u{e9} */ cache_size = -"), S("{n}")];
        assert_eq!(check(&pragma, SqlDialect::Sqlite, &[]), Ok(Some(1)));
        assert!(check(&pragma, SqlDialect::Sqlite, &[SlotKind::Identifier]).is_err());

        // `interval` is a name in SQLite; a clause is judged after its host, and a statement
        // head before its tail.
        let interval = [
            T("SELECT id, interval FROM jobs WHERE chat_id = "),
            S("{chat_id}"),
        ];
        assert_eq!(check(&interval, SqlDialect::Sqlite, &[]), Ok(Some(1)));
        for parts in [
            &[T("WHERE interval > "), S("{n}")][..],
            &[T("WITH j AS (SELECT interval FROM jobs)")][..],
            &[T("WITH j AS (SELECT interval FROM jobs) -- the jobs")][..],
        ] {
            assert_eq!(
                clause(parts, SqlDialect::Sqlite, &[SlotKind::Element]),
                Ok(Some(1))
            );
        }
        // Clause items are judged by `sqlparser` alone.
        assert!(clause(&[T("interval > 1")], SqlDialect::Sqlite, &[]).is_err());

        // What the parse shows keeps the enclosing tokens.
        let parsed = check_template_with_slots(
            &template(&[
                T("SELECT interval FROM jobs WHERE name LIKE '%"),
                S("{x}"),
                T("%'"),
            ]),
            SqlDialect::Sqlite,
            &[SlotKind::Element],
            SqlShape::Statement,
        )
        .expect("sql parses")
        .expect("sql is checked");
        assert_eq!(
            parsed.enclosing_tokens,
            BTreeMap::from([(0, EnclosingToken::String)])
        );

        // SQL that SQLite rejects keeps `sqlparser`'s error.
        for (parts, slots, message) in [
            (
                &[T("PRAGMA journal_mode=")][..],
                &[][..],
                "Expected: a value, found: EOF",
            ),
            (
                &[T("SELEC interval FROM jobs")][..],
                &[][..],
                "Expected: an SQL statement, found: SELEC",
            ),
            (
                &[
                    T("SELECT interval FROM jobs WHERE id = "),
                    S("{id}"),
                    T(" ODER BY id"),
                ][..],
                &[SlotKind::Element][..],
                "Expected: end of statement, found: ODER",
            ),
            (
                &[T("PRAGMA cache_size = -"), S("{n}")][..],
                &[SlotKind::Value][..],
                "Expected: a value, found: -",
            ),
        ] {
            assert_eq!(
                error(parts, SqlDialect::Sqlite, slots).0,
                message,
                "{slots:?}"
            );
        }
    }

    #[test]
    fn edit_distance_counts_insertions_deletions_replacements_and_swaps() {
        for (a, b, edits) in [
            ("DEFAULT", "DEFAULT", 0),
            ("DEFUALT", "DEFAULT", 1),
            ("SELEC", "SELECT", 1),
            ("FORM", "FROM", 1),
            ("SETT", "SET", 1),
            ("SELECTED", "SELECT", 2),
            ("WAL", "ALL", 2),
            ("", "AS", 2),
            ("CA", "ABC", 3),
        ] {
            assert_eq!(edit_distance(a, b), edits, "{a} {b}");
            assert_eq!(edit_distance(b, a), edits, "{b} {a}");
        }
    }

    #[test]
    fn misspelt_keywords_are_words_the_database_reads_as_names_where_sqlparser_stops() {
        let misspelt = |parts: &[Part<'_>], dialect, slots: &[SlotKind]| {
            check_template_with_slots(&template(parts), dialect, slots, SqlShape::Statement)
                .expect("sql parses")
                .expect("sql is checked")
                .misspelt_keyword
                .map(|misspelt| {
                    (
                        misspelt.word,
                        misspelt.keyword,
                        misspelt.database,
                        misspelt.span,
                    )
                })
        };
        assert_eq!(
            misspelt(
                &[T("CREATE TABLE t (x TEXT DEFUALT 'a')")],
                SqlDialect::Sqlite,
                &[]
            ),
            Some((
                "DEFUALT".to_string(),
                "DEFAULT",
                "SQLite",
                SourceSpan::between(position(0, 23), position(0, 30))
            ))
        );
        // Any case; the closest keyword with the database's grammar.
        assert_eq!(
            misspelt(
                &[T("GRANT selec ON logs TO "), S("{role}")],
                SqlDialect::PostgreSql,
                &[SlotKind::Identifier]
            ),
            Some((
                "selec".to_string(),
                "SELECT",
                "PostgreSQL",
                SourceSpan::between(position(0, 6), position(0, 11))
            ))
        );

        // Names where `sqlparser` stops that a keyword does not get it past, keywords,
        // interpolations, quoted names and SQL that `sqlparser` takes.
        for (case, (parts, dialect, slots)) in [
            (
                &[T("PRAGMA journal_mode=WAL")][..],
                SqlDialect::Sqlite,
                &[][..],
            ),
            (&[T("PRAGMA cache_size=x")], SqlDialect::Sqlite, &[]),
            (&[T("PRAGMA table_info(form)")], SqlDialect::Sqlite, &[]),
            (&[T("PRAGMA table_info(selected)")], SqlDialect::Sqlite, &[]),
            (&[T("PRAGMA secure_delete = FAST")], SqlDialect::Sqlite, &[]),
            (&[T("PRAGMA table_info(\"form\")")], SqlDialect::Sqlite, &[]),
            (
                &[T("SELECT form, selected FROM t")],
                SqlDialect::Sqlite,
                &[],
            ),
            (
                &[T("CREATE DATABASE form OWNER selected")],
                SqlDialect::PostgreSql,
                &[],
            ),
            (
                &[T("GRANT "), S("{privilege}"), T(" ON logs TO app")],
                SqlDialect::PostgreSql,
                &[SlotKind::Identifier],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(misspelt(parts, dialect, slots), None, "case {case}");
        }
    }

    #[test]
    fn statements_sqlparser_lacks_are_not_checked_without_a_database_grammar() {
        // Kinds of statement `sqlparser` knows in another dialect.
        for (sql, dialect) in [
            (
                "CREATE FUNCTION IF NOT EXISTS f (d DATE) RETURNS BOOLEAN DETERMINISTIC RETURN (SELECT 1)",
                SqlDialect::MySql,
            ),
            ("LISTEN jobs", SqlDialect::Generic),
            ("SELECT 1; NOTIFY jobs", SqlDialect::Generic),
        ] {
            assert_eq!(check(&[T(sql)], dialect, &[]), Ok(None), "{sql}");
        }
        // Misspelt words and clauses start no statement in any dialect, a failure past the
        // statement's kind is reported, as is a kind no dialect knows, and a database's
        // grammar judges its own statements.
        for (sql, dialect) in [
            ("SELEC 1", SqlDialect::Generic),
            ("LISTN jobs", SqlDialect::Generic),
            (
                "CREATE FUNCTON f () RETURNS INT RETURN 1",
                SqlDialect::MySql,
            ),
            ("WHERE x = 1", SqlDialect::Generic),
            ("SELECT * FROM t WHERE", SqlDialect::MySql),
            ("CREATE TABLE t (id INT DEFUALT 0)", SqlDialect::Generic),
            ("PRAGMA journal_mode=WAL", SqlDialect::MySql),
            (
                "CREATE EVENT e ON SCHEDULE EVERY 1 DAY DO DELETE FROM t",
                SqlDialect::MySql,
            ),
            ("PRAGMA journal_mode=", SqlDialect::Sqlite),
        ] {
            assert!(check(&[T(sql)], dialect, &[]).is_err(), "{sql}");
        }
    }

    #[test]
    fn postgresql_grammar_judges_sql_that_sqlparser_rejects() {
        for sql in [
            "CREATE DATABASE app OWNER app_user TEMPLATE template0 ENCODING 'UTF8'",
            "CREATE USER app WITH PASSWORD 'secret'",
            "CREATE ROLE app WITH LOGIN",
            "DROP DATABASE IF EXISTS app WITH (FORCE)",
            "DROP OWNED BY app",
            "ALTER DATABASE app RENAME TO app_old",
            "ALTER TABLE public.logs SET SCHEMA archive",
            "COMMENT ON FUNCTION normalize_phone(text) IS 'Digits only'",
            "REINDEX INDEX logs_pkey",
            "ALTER ROLE app SET search_path = app, public",
            "CREATE OR REPLACE PROCEDURE p() LANGUAGE sql AS $$ SELECT 1 $$",
            "DROP EVENT TRIGGER trg",
        ] {
            assert_eq!(
                check(&[T(sql)], SqlDialect::PostgreSql, &[]),
                Ok(Some(1)),
                "{sql}"
            );
            // `sqlparser` alone does not parse it.
            assert!(
                !matches!(check(&[T(sql)], SqlDialect::Generic, &[]), Ok(Some(_))),
                "{sql}"
            );
        }
        assert_eq!(
            check(
                &[T("CREATE DATABASE app OWNER app_user; DROP OWNED BY app")],
                SqlDialect::PostgreSql,
                &[]
            ),
            Ok(Some(2))
        );

        // psycopg's slots: `pg_query` gives no error position, so every combination of
        // the slots' stand-ins is tried.
        assert_eq!(
            check(
                &[
                    T("CREATE USER "),
                    S("{name:i}"),
                    T(" WITH PASSWORD "),
                    S("{pw:l}"),
                    T(" VALID UNTIL "),
                    S("{expiry:l}"),
                ],
                SqlDialect::PostgreSql,
                &[SlotKind::Identifier, SlotKind::Literal, SlotKind::Literal]
            ),
            Ok(Some(1))
        );
        let user = [
            T("CREATE USER "),
            S("{name:i}"),
            T(" WITH PASSWORD "),
            S("{pw}"),
        ];
        assert_eq!(
            check(
                &user,
                SqlDialect::PostgreSql,
                &[SlotKind::Identifier, SlotKind::Literal]
            ),
            Ok(Some(1))
        );
        // A value is an expression: libpg_query takes `$1` after `PASSWORD` and `NOTIFY`,
        // where PostgreSQL takes only a string.
        let (message, _) = error(
            &user,
            SqlDialect::PostgreSql,
            &[SlotKind::Identifier, SlotKind::Value],
        );
        assert_eq!(message, "Expected: end of statement, found: PASSWORD");
        let (message, _) = error(
            &[T("NOTIFY ch, "), S("{x}")],
            SqlDialect::PostgreSql,
            &[SlotKind::Value],
        );
        assert_eq!(
            message,
            "Expected: literal string, found: {x}, which is passed as a value"
        );
        assert_eq!(
            check(
                &[T("SELECT xmlelement(name foo, "), S("{x}"), T(")")],
                SqlDialect::PostgreSql,
                &[SlotKind::Value]
            ),
            Ok(Some(1))
        );

        // A value glued to a name is part of it, which the parse shows.
        let parsed = check_template_with_slots(
            &template(&[T("CREATE DATABASE logs_"), S("{day}"), T(" OWNER app")]),
            SqlDialect::PostgreSql,
            &[SlotKind::Value],
            SqlShape::Statement,
        )
        .expect("sql parses")
        .expect("sql is checked");
        assert_eq!(
            parsed.enclosing_tokens,
            BTreeMap::from([(0, EnclosingToken::Name)])
        );

        // SQL that PostgreSQL rejects keeps `sqlparser`'s error.
        for (sql, message) in [
            (
                "CREATE DATABSE app OWNER app_user",
                "Expected: an object type after CREATE, found: DATABSE",
            ),
            (
                "DROP DATABASE IF EXIST app WITH (FORCE)",
                "Expected: end of statement, found: EXIST",
            ),
        ] {
            assert_eq!(
                error(&[T(sql)], SqlDialect::PostgreSql, &[]).0,
                message,
                "{sql}"
            );
        }
    }

    #[test]
    fn sqlite_errors_are_at_the_byte_offset_of_their_token() {
        assert_eq!(parse_sqlite(""), Ok(0));
        assert_eq!(parse_sqlite("SELECT 1;;\nSELECT 2"), Ok(2));
        for (sql, offset) in [
            ("SELECT 1 FROM", Some(13)),
            ("SELECT 1;\nSELEC 2", Some(10)),
            ("SELECT 1;\nSELECT '\u{e9}' FRM t", Some(26)),
            ("SELECT 'a", None),
        ] {
            assert_eq!(
                parse_sqlite(sql).map_err(|(_, offset)| offset),
                Err(offset),
                "{sql}"
            );
        }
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
    fn slots_past_the_kinds_given_are_unknown() {
        let parses = |parts: &[Part<'_>], dialect| {
            check_template_with_slots(&template(parts), dialect, &[], SqlShape::Statement)
                .map(|parsed| parsed.is_some())
        };
        assert_eq!(
            parses(
                &[
                    T("SELECT * FROM "),
                    S("{table}"),
                    T(" WHERE id = "),
                    S("{id}")
                ],
                SqlDialect::Generic
            ),
            Ok(true)
        );
        assert!(parses(&[T("SELECT * FROM")], SqlDialect::Generic).is_err());
        assert_eq!(
            parses(&[T("SELECT TOP 5 [id] FROM [users]")], SqlDialect::MsSql),
            Ok(true)
        );
    }

    #[test]
    fn deeply_nested_sql_is_unchecked_not_a_stack_overflow() {
        let depth = 20_000;
        let sql = format!("SELECT {}1{}", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(check(&[T(&sql)], SqlDialect::Generic, &[]), Ok(None));
    }
}
