# Supported Languages

t-linter supports syntax highlighting and validation for the following embedded languages in Python template strings.

## Language Detection

Languages are detected through direct annotations, function parameter annotations, type aliases, and supported callee inference such as `tdom.html(...)` or SQLAlchemy's `tstring(...)`.

```python
from typing import Annotated
from string.templatelib import Template

# Direct annotation
template: Annotated[Template, "html"] = t"<p>{content}</p>"

# Type alias
type html = Annotated[Template, "html"]
page: html = t"<div>{content}</div>"
```

Callee inference, and the SQL elements and tdom components that interpolations
name, follow Python's scoping of imports. An import in a function body applies
in that function and the functions nested in it, an import in a class body
applies in the class body only, and a module-level import applies everywhere
unless a function binds the same name itself, for example as a parameter.

## Supported Languages

| Language | Annotation | Libraries | Check | Format | Highlight | Engine |
|----------|-----------|-----------|:-----:|:------:|:---------:|--------|
| **HTML** | `"html"` | — | ✅ | ✅ | ✅ | `tstring-html` backend |
| **T-HTML** | `"thtml"` | — | ✅ | ✅ | ✅ | `tstring-thtml` backend |
| **TDOM** | `"tdom"` | tdom | ✅ | ✅ | ✅ | `tstring-tdom` backend |
| **JSON** | `"json"` | — | ✅ | ✅ | ✅ | `tstring-json` backend |
| **YAML** | `"yaml"`, `"yml"` | — | ✅ | ✅ | ✅ | `tstring-yaml` backend |
| **TOML** | `"toml"` | — | ✅ | ✅ | ✅ | `tstring-toml` backend |
| **CSS** | `"css"` | — | ✅ | — | ✅ | Tree-sitter |
| **JavaScript** | `"javascript"`, `"js"` | — | ✅ | — | ✅ | Tree-sitter |
| **SQL** | `"sql"` | psycopg, SQLAlchemy | ✅ | — | ✅ | `tstring-sql` backend |

- **Check** — syntax validation via `t-linter check` CLI and LSP diagnostics
- **Format** — canonical formatting via `t-linter format` CLI and LSP formatting
- **Highlight** — semantic tokens via LSP for editor syntax highlighting

t-linter knows these libraries' calls, so a template passed to one of them needs
no annotation and is checked for what that library does with it:

- **psycopg**: `execute()` and `executemany()` of a connection or cursor that
  the module shows is psycopg's, such as one from `psycopg.connect()`, a
  `psycopg_pool` pool or a name annotated with psycopg's `Connection` or `Cursor`, and
  `sql.as_string()` / `sql.as_bytes()`. The SQL parses as PostgreSQL. A plain
  interpolation is a parameter in `execute()` and `executemany()` and a literal
  written into the SQL by `sql.as_string()`, `sql.as_bytes()` and a
  `ClientCursor`; `:l`, `:i` and `:q` work as in psycopg. Mistakes such as a
  parameter inside a string literal are reported, and parameters can be
  type-checked against the database's column types
  ([SQL Catalog Cache](usage/sql-catalog-cache.md)).
- **SQLAlchemy**: `tstring()`. The SQL parses in the template's dialect, and
  each interpolated element as the kind of SQL it renders: a `func` call as a
  function call, `column()` or `select()` as a name, value or subquery. The SQL
  inside `text()` is not checked, and a template that interpolates it reports no
  parse error.
- **tdom**: `html()` and `svg()`.

See [SQL Notes](#sql-notes) for the details.

## Backend-powered vs Tree-sitter Languages

For backend-powered languages (HTML, T-HTML, TDOM, JSON, YAML, TOML, SQL), t-linter splits responsibilities:

- **Highlighting**: Tree-sitter only, for low-latency semantic tokens
- **Validation**: Strict parsing through the dedicated Rust backends (`tstring-*` crates)
- **Formatting**: Canonical formatting through the same Rust backends (not yet available for SQL)

For Tree-sitter-only languages (CSS, JavaScript), t-linter uses Tree-sitter for both highlighting and validation. Formatting is not yet available for these languages.

A CSS or JavaScript syntax error is reported once for each place where the
Tree-sitter parser recovers, with a message taken from the parse:

- `Expected '}'.` where the parser had to insert a token.
- `Unclosed '('.` at a bracket or quote that nothing in the template closes.
- `Unexpected 'color {color};'.` for text the parser could not fit. The text is
  quoted as written, interpolations included, and cut short when long.

Tree-sitter checks syntax only. A CSS declaration that runs into the next one,
as in `color: red margin: 0;`, parses as one declaration with three values, so
it is not reported.

## Template Metadata Markers

String metadata remains the lightweight way to declare a template language:
`Annotated[Template, "json"]`. It needs no imports and will not be deprecated.
t-linter also recognizes Python marker classes, which let language packages
carry schema, dialect, and option metadata on normal Python objects instead of
reserving more bare strings.

The built-in `json_tstring.Json` marker declares the JSON language when it is
used in template metadata or as the template annotation itself. Its `schema`
option also enables `t-linter check` diagnostics for local or imported
`TypedDict` and dataclass models:

```python
from typing import Annotated, TypedDict
from string.templatelib import Template
from json_tstring import Json

class Order(TypedDict):
    id: int

payload: Annotated[Template, Json(schema=Order)] = t'{{"id": {order_id}}}'
default_payload: Annotated[Template, Json] = t'{{"id": {order_id}}}'

type OrderPayload = Annotated[Template, Json(schema=Order)]
aliased_payload: OrderPayload = t'{{"id": {order_id}}}'
```

`Annotated[Template, Json]` uses the marker class with its defaults.
`Annotated[Template, Json()]` uses a marker instance. Marker kwargs such as
`schema=Order`, or the `dialect` of a SQL marker (see [SQL Notes](#sql-notes)),
belong to the marker, not to the core language protocol.

Do not combine string language metadata and marker language metadata for new
code. If the string and marker agree, t-linter reports a redundant-language
warning with a fix to remove the string. If they disagree, or if one
`Annotated[...]` contains more than one language marker, t-linter reports a
metadata conflict.

t-linter checks required keys, unknown static keys, and static scalar value
shapes against schema models. See
[Check Command](usage/cli/check.md#json-schema-bindings) for details.

Custom marker classes can declare a language structurally with
`tstring_language`; no t-linter-specific base class is required. The class may
live in source or in a `.pyi` stub so packages can expose language metadata
through their normal Python toolchain. Static base classes are followed, but
dynamic decorators, metaclasses, computed values, and reassignment are not part
of the marker protocol.

```python
from typing import Annotated, Final
from string.templatelib import Template

class YamlTemplate:
    tstring_language: Final = "yaml"

config: Annotated[Template, YamlTemplate()] = t"name: {name}"
```

## SQL Notes

SQL templates annotated as `"sql"` are always validated by the `tstring-sql`
backend, which parses the SQL in the template's dialect and knows what each
interpolation becomes in it. Parse errors point at the static text or the
interpolation that breaks the statement, and name an interpolation as it is
written, such as `{table}`.

A template's dialects are the databases its SQL runs on. The most specific
source decides them:

1. A psycopg template parses as PostgreSQL, whatever the other sources say.
2. The `dialect` keyword of the template's marker, as in
   `Annotated[Template, Sql(dialect="sqlite")]`.
3. A comparison of `<expr>.dialect.name` around the template, as in
   `if conn.dialect.name == "sqlite":`.
4. `dialect` in `[tool.t-linter.sql]`.
5. Otherwise, generic SQL.

Set `dialect` to the database the project runs on in production:

```toml
[tool.t-linter.sql]
dialect = "postgresql"
```

A project that runs the same SQL on more than one database, such as SQLite in
tests and PostgreSQL in production, lists them all:

```toml
[tool.t-linter.sql]
dialect = ["postgresql", "sqlite"]
```

Each template is then checked in every listed dialect, unless its marker or a
branch around it selects its own, and a diagnostic is reported when any of them
reports it. A finding that several dialects report,
with the same rule and range, is reported once, with the most severe severity
and the message that goes with it: `LIKE '%{name}%'` in a SQLAlchemy template
is an error on SQLite and a warning elsewhere, so it is one error. A finding
that only some of the dialects report starts with the names of their databases,
as in `SQLite: Expected: FROM, found: users`. With one dialect, messages have no
such prefix.

Supported dialects: `generic` (default), `postgresql` (or `postgres`), `mysql`,
`sqlite`, `mssql`, `snowflake`, `bigquery`, `duckdb`, `redshift`,
`clickhouse`, `hive`, `ansi`, `databricks`, `spark` (or `sparksql`), `oracle`,
and `teradata`. Names are case-insensitive. An unknown name in `dialect` is a
configuration error, as is an empty list. The `postgresql` dialect also takes
`DO` blocks, such as `DO $$ ... $$` and `DO LANGUAGE plpgsql $$ ... $$`; an
interpolation in the block is inside its string.

A marker class that declares the SQL language, as in
[Template Metadata Markers](#template-metadata-markers), names the dialects of
the templates it annotates with its `dialect` keyword, a string or a tuple or
list of strings. Code that runs on one database only selects that database's
dialect with a `dialect.name` comparison:

```python
from typing import Annotated, Final
from string.templatelib import Template

from sqlalchemy import tstring


class Sql:
    tstring_language: Final = "sql"
    def __init__(self, dialect: str | tuple[str, ...] = "generic") -> None: ...


type PortableQuery = Annotated[Template, Sql(dialect=("postgresql", "sqlite"))]


def run_on_sqlite(query: Annotated[Template, Sql(dialect="sqlite")]) -> None: ...


def tune(conn) -> None:
    if conn.dialect.name == "postgresql":
        conn.execute(tstring(t"VACUUM (ANALYZE) users"))
    if conn.dialect.name != "sqlite":
        return
    conn.execute(tstring(t"PRAGMA journal_mode=WAL"))


run_on_sqlite(t"PRAGMA optimize")
count: PortableQuery = t"SELECT count(*) FROM users"
```

t-linter reads the marker's `dialect` keyword when its value is written as a
literal; a marker without it, such as `Sql()` or `Sql`, leaves the choice to the
branch and the config. A name it does not know is reported as
`template-metadata-unknown-dialect` at the marker, and the names it knows still
apply.

A `dialect.name` comparison selects the dialect of SQLAlchemy templates and of
SQL templates without a library. A template is checked as `<name>` alone where
the code runs only when `<expr>.dialect.name` is `"<name>"`:

- in the body of `if <expr>.dialect.name == "<name>":`, or of an `elif` with
  that condition;
- in the `else` of `if <expr>.dialect.name != "<name>":`, or in an `elif` after
  it;
- in the branch of a conditional expression whose condition says so, as in
  `tstring(t"...") if conn.dialect.name == "sqlite" else None`;
- in the statements that follow `if <expr>.dialect.name != "<name>":` in the
  same block, when its body ends with `return`, `raise`, `continue` or `break`
  and it has no `elif` or `else`.

`<expr>` is any expression, such as `conn`, `engine`, `session.bind` or
`op.get_bind()`. The operands may be in either order, and a comparison joined
with `and`, `or` or `not` counts where it still fixes the name, as in
`if conn.dialect.name == "sqlite" and fast:`. The innermost condition wins. A
function or lambda defined in the branch is not covered, since it may run
anywhere, and a variable that holds the name, as in
`name = conn.dialect.name`, is not followed. The names are SQLAlchemy's:
`postgresql`, `sqlite`, `mysql`, `mariadb` (checked as `mysql`), `mssql`,
`oracle`, and the supported dialects above. Another name selects nothing.

Each dialect's syntax is that of the `sqlparser` crate, which lacks parts of
some databases' grammars. In the `sqlite` and `postgresql` dialects (psycopg
templates included), SQL that `sqlparser` rejects is also parsed with
the database's own grammar: SQLite's (the `sqlite3-parser` crate) or the
PostgreSQL server's (the `pg_query` crate). In the `generic` dialect,
which names no database, SQLite's grammar judges it. PostgreSQL's does not
there: it reads a name before a string as a typed literal, as in
`date '2024-01-01'`, so it would take two interpolations side by side, such as
`id = {a} {b}`, as one value. It is valid when the database takes
it, with every interpolation as one of the tokens it may become (up to 256
combinations of them; PostgreSQL gives no error position, so in a statement with
more, only the last interpolation is tried again and valid SQL may still be
reported), so
`PRAGMA journal_mode=WAL`, `PRAGMA cache_size=-64000`,
`PRAGMA table_info(users)`, `CREATE TRIGGER IF NOT EXISTS ...`, fts5's
`UNINDEXED` and a column named `interval` are valid in SQLite, and
`CREATE DATABASE ... OWNER ...`, `CREATE USER ... WITH PASSWORD '...'`,
`DROP DATABASE ... WITH (FORCE)`, `DROP OWNED BY ...`, `REINDEX ...` and
`COMMENT ON FUNCTION f(text) IS '...'` in PostgreSQL. A value psycopg sends as a
parameter must fit where PostgreSQL takes an expression, so
`conn.execute(t"CREATE USER {name:i} WITH PASSWORD {pw}")` still reports an
`embedded-parse-error`: write `{pw:l}`. `sql.as_string()` writes `{pw}` as a
literal, so the same template is valid there. A SQLAlchemy clause
is judged after the query it continues, such as `WHERE ...` after
`SELECT ... FROM ...`; a bare list of expressions, `ORDER BY` items or `FROM`
items is not. Errors in SQL that the database also rejects are still
`sqlparser`'s. Where `sqlparser` stops at a word that the database reads as a
name but that is close to one of its keywords, t-linter reports a
`sql-misspelt-keyword` warning: SQLite reads
`created_at DATETIME DEFUALT CURRENT_TIMESTAMP` as a column whose type name is
`DATETIME DEFUALT CURRENT_TIMESTAMP`, with no default, and PostgreSQL takes
`SELEC` in `GRANT SELEC ON ...` as a privilege name and rejects it when the
statement runs. The word is one edit from the keyword (a letter added, removed,
changed, or two letters swapped), or two in a word of six letters or more, and
`sqlparser` reads past it with the keyword in its place, so names such as
`form` in `PRAGMA table_info(form)` are not reported. SQL that only the database's grammar takes reports no
`sql-in-clause`, `sql-static-placeholder` or `sql-parameter-not-allowed`
findings, which come from `sqlparser`'s parse. Other dialects use `sqlparser`
alone. In them, and in the generic one when SQLite rejects the SQL, SQL is not
checked when `sqlparser` knows its kind of statement in another dialect but not
in this one: it stops at the statement's first word,
such as PostgreSQL's `LISTEN` with no dialect set, or at the object type after
`CREATE`, `ALTER` or `DROP`, such as MySQL's `CREATE FUNCTION`, and another
dialect parses past it. A misspelt word or a clause such as `WHERE x = 1`
starts no statement in any dialect, so `SELEC 1` is still reported, as is a
kind of statement no dialect knows, such as MySQL's `CREATE EVENT`.

Without a library, t-linter does not know whether an interpolation is a
parameter, a literal, a name or a parenthesized subquery, so it accepts any of
them wherever SQL takes one: `SELECT * FROM {table}`, `WHERE id = {user_id}`,
`varchar({length})` and `WHERE id IN {subquery}` all parse.
An interpolation inside a string literal, a quoted identifier or a comment, such
as `LIKE '%{name}%'`, is not reported without a library either: whether that
works depends on what the template's processor writes there.

psycopg templates are the templates passed to `sql.as_string()` or
`sql.as_bytes()` from `psycopg`, and the query passed to `execute()` or
`executemany()` of a psycopg connection or cursor:

- a name annotated with `Connection`, `AsyncConnection`, `Cursor`,
  `AsyncCursor`, `ServerCursor`, `AsyncServerCursor`, `ClientCursor` or
  `AsyncClientCursor` from `psycopg`, also with type arguments or `| None`, as
  in `conn: Connection[DictRow]`;
- `psycopg.connect(...)`, `Connection.connect(...)`,
  `await AsyncConnection.connect(...)` and a cursor class called with a
  connection, such as `ClientCursor(conn)`;
- the `cursor()` of a connection, and the `connection()` of a pool annotated
  with or made by `ConnectionPool`, `AsyncConnectionPool`,
  `NullConnectionPool` or `AsyncNullConnectionPool` from `psycopg_pool`;
- a name bound to one of these by an assignment or by `with` or `async with`,
  as in `async with pool.connection() as conn`.

A connection's cursors are the class its `cursor_factory` names, also in a
pool's `kwargs`, as in `ConnectionPool(url, kwargs={"cursor_factory": ClientCursor})`,
and `Cursor` when it is `None` or not given; a connection whose
`cursor_factory` is another class is not recognised, whatever its annotation
says. A cursor with a name, as in `conn.cursor("report")`, is a
`ServerCursor`, which binds values server-side, whatever the factory.
A `ClientCursor` or `AsyncClientCursor` writes values into the SQL as
literals, and sends the query with the simple query protocol, which runs every
statement in it, except in a pipeline (`with conn.pipeline():`), where psycopg
uses the extended protocol, which runs one statement. t-linter does not see
whether a query runs in a pipeline.

psycopg templates always parse as PostgreSQL, whatever `dialect` or a marker
says, and each interpolation parses as what psycopg makes of it:

| Interpolation | psycopg sends | Parses where SQL takes |
|---------------|---------------|------------------------|
| `{value}`, `{value:s}`, `{value:b}`, `{value:t}` | a bound parameter | a value |
| `{value:l}`, or any of the above in a template passed to `sql.as_string()` or `sql.as_bytes()` or executed by a `ClientCursor` | a literal written into the SQL | a number or a string, such as `varchar({length:l})` |
| `{name:i}` | a quoted identifier | a name |
| `{fragment:q}` | SQL text | anything: a template with a `:q` interpolation reports no parse error |

So `conn.execute(t"SELECT * FROM {table:i}")` is valid, while
`conn.execute(t"SELECT * FROM {table}")` reports an `embedded-parse-error` on
`{table}`: psycopg sends `{table}` as a parameter, which PostgreSQL rejects as a
table name. `sql.as_string(t"CREATE TABLE users (name varchar({length}))")` is
valid, because `as_string()` writes `{length}` as a literal.
PostgreSQL takes a string in single quotes where its grammar takes one token,
such as an enum label or a `LANGUAGE` name, but never as a table or other
object name, so `sql.as_string(t"DROP TABLE {table}")`,
`conn.execute(t"DROP TABLE {table:l}")` and `DROP TABLE 'users'` report an
`embedded-parse-error`, while `sql.as_string(t"ALTER TYPE mood ADD VALUE {label}")`
is valid. The `postgresql` dialect reports such names in any SQL template; the
other dialects accept them, as SQLite does wherever it takes a name.

psycopg templates, as found above, get the psycopg checks below. A SQL template
whose call site names no library, such as one passed to a function of your own
that takes `Annotated[Template, "sql"]`, gets them when the project names
psycopg as its library:

```toml
[tool.t-linter.sql]
library = "psycopg"
```

psycopg templates report:

| Rule | Severity | Reported for |
|------|----------|--------------|
| `sql-conversion-unsupported` | error | `{value!r}`: psycopg rejects conversions. The fix removes the conversion. |
| `sql-format-spec-unknown` | error | a format spec other than `s`, `b`, `t`, `i`, `l` and `q`. |
| `sql-composable-spec-mismatch` | error | a `psycopg.sql` object or nested t-string without the format spec it needs, such as `{sql.Identifier('users')}`. The fix writes the spec. |
| `sql-dict-needs-json-wrapper` | error | a dict literal, which psycopg does not adapt. The fix wraps it in `Json(...)` with the name the module imports from `psycopg.types.json`, or through a module it imports on that path, such as `psycopg.types.json.Json(...)` after `import psycopg`; it is not offered when the module imports neither. |
| `sql-tuple-parameter` | warning | a tuple literal, which psycopg sends as a composite value: a list is an array. No fix: a composite, point or range target takes the tuple. |
| `sql-in-clause` | warning | `IN ({ids})`, which runs when `ids` is a scalar and fails when it is a list; for a list use `= ANY({ids})`. Reported where the SQL parses with `{ids}` as the only item of an `IN` or `NOT IN` list, so not for `position('a' IN ({s}))`. No fix: the right one depends on the value. `IN {ids}` is an `embedded-parse-error`, because PostgreSQL rejects a parameter there. |
| `sql-multi-statement` | error | more than one statement in a query with bound parameters, which PostgreSQL rejects. A query without them, such as every query a `ClientCursor` runs, is not reported: psycopg sends it with the simple query protocol, which runs every statement, except in a pipeline (`conn.pipeline()`), which t-linter does not see, where it uses the extended protocol and PostgreSQL rejects more than one statement. `sql.as_string()` and `sql.as_bytes()` run nothing. |
| `sql-parameter-not-allowed` | error | a parameter (`{value}`, `:s`, `:b`, `:t`) where PostgreSQL takes only a constant: in a statement other than `SELECT`, `VALUES`, `INSERT`, `UPDATE`, `DELETE` and `MERGE` and the statements that run one or take expressions (`EXPLAIN`, `DECLARE`, `CREATE TABLE AS`, `EXECUTE`, `CALL`), such as `SET statement_timeout = {ms}` or `CREATE ROLE app PASSWORD {pw}`, or as the value of a typed literal, such as `INTERVAL {days} DAY` or `DATE {d}`, which is a quoted string. psycopg2 wrote the value into the SQL there. Not reported for `:l`, `sql.as_string()`, `sql.as_bytes()` and a `ClientCursor`, which write it into the SQL. No fix: write the value with `:l` in a statement, and cast or multiply a parameter in a typed literal, as in `{days} * INTERVAL '1 day'`. |
| `sql-static-placeholder` | error | a bound parameter that the template's text writes, such as `WHERE id = :id` or `WHERE id = $1`: psycopg sends the text as written and makes parameters only from interpolations, so PostgreSQL rejects it, or reads the value of an interpolation that psycopg numbers `$1` too. Casts (`::jsonb`), the `?` operators, strings, comments, `PREPARE` and function bodies are not parameters. Not reported for `sql.as_string()` and `sql.as_bytes()`, whose SQL another call may bind. No fix: interpolate the value. |
| `sql-interpolation-in-quotes` | error or warning | an interpolation inside a string literal, a quoted identifier or a comment, where PostgreSQL reads what psycopg writes as part of that token. A parameter (`{value}`, `:s`, `:b`, `:t`) is not substituted there, so `LIKE '%{name}%'` never uses the value and PostgreSQL rejects a parameter whose type it cannot tell, such as a str: an error, and a warning in a comment, where the value is meant to be unused. `:l`, or any interpolation in a template passed to `sql.as_string()` or `sql.as_bytes()` or executed by a `ClientCursor`, in a string literal is a warning: the quotes of a str end the literal, a number runs. `:i` in a quoted identifier is an error: its double quotes end the identifier. Not reported: `'{name:i}'::regclass`, `:l` and `:q` in a dollar-quoted function body, and `:l`, `:i` and `:q` in comments. No fix: joining the parts with `\|\|` breaks typed literals such as `INTERVAL '{n} days'`. |
| `sql-interpolation-in-name` | error or warning | an interpolation glued to the letters of a name, such as `FROM logs_{day}` or `FROM {table:i}_archive`, where PostgreSQL reads what psycopg writes as part of that name. A parameter is never used there: an error. `:i` writes double quotes, which end the name, so the rest is another name, such as an alias: a warning. `:l`, or any interpolation in a template passed to `sql.as_string()` or `sql.as_bytes()` or executed by a `ClientCursor`, is a warning: the quotes of a str end the name, a number joins it. Not reported: `:q`, names joined with a dot, such as `app.{table:i}`, and an interpolation next to another one, such as `{table:i}{suffix:q}`. No fix: interpolate the whole name with `:i`. |

For catalog-backed parameter narrowing, configure a PostgreSQL connection and
prepare the offline cache:

```toml
[tool.t-linter.sql]
library = "psycopg"
database-url = "env:DATABASE_URL"
search-path = "public"
```

```bash
t-linter sql prepare .
t-linter sql prepare --check .
```

The cache is written to `.t-linter/sql-cache/` and should be committed with the
queries that use it. `t-linter sql prepare --check` reports stale or missing
cache entries when PostgreSQL is reachable. If the configured database URL
resolves but the database is unavailable and a committed cache exists, it trusts
that cache and exits successfully. When the cache is present, LSP interpolation
type checking can narrow plain psycopg parameters from PostgreSQL types even if
the editor session has no live database.

See [SQL Catalog Cache](usage/sql-catalog-cache.md) for the end-to-end workflow,
CI behavior, and an example diagnostic.

SQLAlchemy templates (SQLAlchemy 2.1.2 or later: 2.1.0 and 2.1.1 bind a `:name`
written in the template's text) are the templates passed to `tstring(...)` or
`TString(...)` from `sqlalchemy`, `sqlalchemy.sql`, `sqlalchemy.sql.expression`
or `sqlalchemy.sql.elements`, under any import alias:

```python
import sqlalchemy as sa
from sqlalchemy import bindparam, column, tstring

stmt = tstring(t"SELECT {column('name')} FROM users WHERE id = {user_id}")
in_ids = sa.tstring(t"SELECT * FROM users WHERE id IN {bindparam('ids', ids, expanding=True)}")
```

SQLAlchemy rejects a raw template passed to `text()` or `execute()`, so such a
template is not SQLAlchemy SQL. To apply SQLAlchemy's rules to templates
annotated as `"sql"`, set `library = "sqlalchemy"`.

The engine URL picks the database at runtime, so SQLAlchemy templates parse in
the dialects chosen as above. Each interpolation parses as what SQLAlchemy makes of
it:

| Interpolation | SQLAlchemy sends | Parses where SQL takes |
|---------------|------------------|------------------------|
| A call of `text()`, `tstring()`, `literal_column()`, `TextClause()` or `TString()` from `sqlalchemy`, `sqlalchemy.sql`, `sqlalchemy.sql.expression` or `sqlalchemy.sql.elements` | its SQL text as written | anything: a template with such an interpolation reports no parse error |
| A call through `func`, such as `{func.count(User.id)}` | a function call | a function call, which `OVER`, `FILTER` or `WITHIN GROUP` may follow |
| A Python literal other than `None`, such as `{5}` or `{'a'}`, or a name the module binds only to such literals or to a parameter or variable annotated with `int`, `float`, `str` or `bool`, alone or through `Literal`, `Union` or `Annotated`: `{n}` after `n = 5`, `{user_id}` in `def f(user_id: int)`, `{tbl}` in `for tbl in ("users", "orders")` | a bound parameter, which drivers such as psycopg2, PostgreSQL's default, and the MySQL drivers write into the SQL as a literal | a value; in a dialect other than `sqlite`, whose sqlite3 binds every value, also a number for an `int`, `float` or `bool` and a string for a `str`, as in `VARCHAR({n})` or MySQL's `AS {label}` |
| Any other call into `sqlalchemy`, such as `{column('id')}`, `{select(...)}`, `{bindparam(...)}` or `{null()}`, `{None}`, or a name the module binds only to such calls or to values that may be `None`, such as `name: str \| None` | the SQL the element renders, or a bound parameter | a value, a name, `NULL`, or a parenthesized subquery or list |
| Anything else, such as `{User.id}`, `{where}` or `{build_filter()}`, or a name whose value the module does not show, such as an unannotated parameter or an import, or binds to SQL text or to values of different kinds | a bound parameter, or the SQL of the element it holds, which may be `text()` or `tstring()` | what the row above parses as or, where the template is a statement, SQL text that starts the query or an `UPDATE`, as in `{base} WHERE ...` or `{head} SET ...`, continues it, as in `... FROM users u {joins} {where}`, or is empty |

A name holds what every binding of it in the scope that resolves it gives it,
wherever the binding is in that scope: an assignment of an expression, a
conditional expression's branches, an annotation, or the items of a list, tuple
or set that a `for` loop walks. A name that `global` or `nonlocal` declares
anywhere, or that a comprehension, an `except` clause, `with ... as`, tuple
unpacking, augmented assignment or a `match` pattern binds, holds values the
module does not show.

So `tstring(t"SELEC * FROM {column('q')}")` reports `SELEC`, while
`tstring(t"SELECT u.id FROM users u {joins} {where} {limit}")` is valid for
any clauses the names hold. A misspelt keyword or a missing operator right
before such a name, as in `LIMT {n}` or `WHERE id {user_id}`, is not reported:
with a clause in the name, the SQL is valid. It is reported when the module
shows that the name holds a value, as after `n = 5` or in
`def f(user_id: int)`.

A `tstring(...)` may be executed, embedded in another construct, such as
`.where(tstring(...))`, `.order_by(tstring(...))` or
`.select_from(tstring(...))`, or interpolated into another template, and the
call does not show which. So a SQLAlchemy template is valid when it parses as
statements or as a clause: expressions such as a condition, `ORDER BY` items,
`FROM` items with their joins, a clause that continues a query and starts
with its keyword, such as `FROM ...`, `WHERE ...`, `AND ...`, `JOIN ...`,
`ON ...`, `ORDER BY ...`, `DESC`, `LIMIT ...`, `UNION ...`, `SET ...`,
`VALUES ...`, `ON CONFLICT ...`, `ON DUPLICATE KEY UPDATE ...`,
`RETURNING ...`, `DISTINCT ...`, `OVER (...)` or `, column`, or the head of a
statement that SQL after it completes, such as `WITH recent AS (...)`,
`EXPLAIN ...`, `INSERT INTO users (id, name)` or `UPDATE users`. A misspelt
keyword, such as `WHER ...`, starts no clause. When the template parses as
none of these, the error is the farthest one it has as a clause its first
keyword starts, else the one it has as a statement.

SQLAlchemy templates report:

| Rule | Severity | Reported for |
|------|----------|--------------|
| `sql-conversion-unsupported` | warning | `{value!r}`: SQLAlchemy ignores the conversion. The fix removes it. |
| `sql-format-spec-unknown` | warning | any format spec, which SQLAlchemy ignores. `{table:i}` does not make a name; interpolate a SQL element such as `column()`, `table()` or `literal_column()`. |
| `sql-nested-template` | error | a raw nested t-string such as `{t'id = 1'}`, which SQLAlchemy binds as a value the driver rejects. When the template is passed to `tstring(...)` directly, the fix wraps the nested t-string in the same call. |
| `sql-dict-needs-json-wrapper` | error | a dict literal. The fix writes `literal(..., JSON)` with the names the module imports from `sqlalchemy`, or as attributes of the imported `sqlalchemy` module; it is not offered when the module imports neither. |
| `sql-in-clause` | warning | `IN ({ids})`, which fails when `ids` is a list, or `IN {ids}`, which runs only when `ids` is a SQL element that renders its own parentheses, such as `select(...)` or `bindparam('ids', ids, expanding=True)`; reported where the SQL parses with `{ids}` as the only item or the whole right side of an `IN` or `NOT IN` predicate, so not for `position('a' IN {s})`, and `{ids}` is not a call into `sqlalchemy` or a name the module binds only to such calls. A list the module binds the name to, as after `ids = [1, 2]`, is a parameter, so `IN {ids}` is a parse error instead. No fix: the right one depends on the value. |
| `sql-multi-statement` | error or warning | more than one statement, which SQLAlchemy sends to the driver in one call. In the `sqlite` dialect an error: sqlite3 executes one statement at a time. Else a warning: mysqlclient and psycopg2 run every statement, while drivers such as PyMySQL, asyncpg and sqlite3 reject them. |
| `sql-static-placeholder` | error | a bound parameter that the template's text writes, as the dialect reads one, such as `WHERE id = :id`, `WHERE id = ?` or `WHERE id = $1`: SQLAlchemy sends the text as written and binds only interpolations, so the driver rejects it or reads another value. `@name`, a variable in MySQL and MSSQL, casts, strings and comments are not parameters. No fix: interpolate the value. |
| `sql-interpolation-in-quotes` | error or warning | an interpolation that is not a call into `sqlalchemy`, or a name the module binds only to such calls, inside a string literal, a quoted identifier or a comment, such as `LIKE '%{name}%'`. SQLAlchemy binds it as a parameter, which the database does not substitute there, so the value is never used. In the `sqlite` dialect an error, comments included: sqlite3 rejects the parameter the SQL does not take ("Incorrect number of bindings supplied"). Else a warning: drivers that write values into the SQL, such as PyMySQL, mysqlclient and psycopg2, run it when the value is a number, and in a comment. A SQL element renders its SQL there as written and is not reported. No fix: joining the parts with `\|\|` is not concatenation in every database. |
| `sql-interpolation-in-name` | error or warning | an interpolation that is not a call into `sqlalchemy`, or a name the module binds only to such calls, glued to the letters of a name, such as `FROM logs_{day}`: SQLAlchemy binds it as a parameter, which the database reads as part of that name. An error in the `sqlite` dialect, else a warning, as for `sql-interpolation-in-quotes`: drivers that write values into the SQL make a number part of the name. A SQL element, such as `{literal_column(day)}`, renders its SQL there and is not reported. No fix: interpolate a SQL element for the whole name, such as `table()` or `literal_column()`. |

Tuple and set literals are not reported: SQLAlchemy binds them as
they are, and whether that works depends on the driver. SQLAlchemy
templates get no interpolation type checks and no SQL catalog cache.

## HTML Notes

For `html`, `<title>{value}</title>` is allowed and rendered as escaped text.
`<script>`, `<style>`, and `<textarea>` still reject interpolations.

Use these patterns:

- use `<title>{value}</title>` for dynamic document titles
- keep `<script>`, `<style>`, and `<textarea>` static
- move dynamic values into attributes
- move dynamic values into normal element content such as `<p>{content}</p>`

## Examples

```python
from typing import Annotated
from string.templatelib import Template

def render_html(template: Annotated[Template, "html"]) -> None:
    pass


def render_thtml(template: Annotated[Template, "thtml"]) -> None:
    pass


def run_sql(template: Annotated[Template, "sql"]) -> None:
    pass


def run_javascript(template: Annotated[Template, "javascript"]) -> None:
    pass


type css = Annotated[Template, "css"]
type json_payload = Annotated[Template, "json"]
type yaml_config = Annotated[Template, "yaml"]
type toml_config = Annotated[Template, "toml"]


def load_css(template: css) -> None:
    pass


def load_json(template: json_payload) -> None:
    pass


def load_yaml(template: yaml_config) -> None:
    pass


def load_toml(template: toml_config) -> None:
    pass


def Card(*, title: str, children: str | None = None) -> object:
    return None


def Badge(*, tone: str = "neutral", children: str | None = None) -> object:
    return None


title = "Dashboard"
render_html(t"""
<html>
    <body><h1>{title}</h1></body>
</html>
""")

status = "ready"
render_thtml(t"""
<Card title="{title}">
    <Badge tone="success">{status}</Badge>
</Card>
""")

from tdom import html

page = html(t"""
<{Card} title={title}>
    <span>{status}</span>
</{Card}>
""")

user_id = 42
run_sql(t"""
SELECT * FROM users WHERE id = {user_id}
""")

message = "'hello from t-linter'"
run_javascript(t"""
console.log({message});
""")

width = 1200
load_css(t"""
.container {{
    max-width: {width}px;
}}
""")

name = "Ada"
age = 37
load_json(t"""
{{
  "name": {name},
  "age": {age}
}}
""")

app_name = "demo-app"
load_yaml(t"""
app:
  name: {app_name}
  debug: true
""")

project_name = "demo-project"
version = "0.1.0"
load_toml(t"""
[project]
name = "{project_name}"
version = "{version}"
""")
```

Use `{{` and `}}` when the embedded language needs literal braces, such as CSS or JSON objects.
