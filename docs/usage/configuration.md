# Configuration

t-linter can be configured via `pyproject.toml` and ignore files.

## pyproject.toml

Add a `[tool.t-linter]` section to your `pyproject.toml`:

```toml
[tool.t-linter]
line-length = 80
extend-exclude = ["generated", "vendor"]
ignore-file = ".t-linterignore"
ignore = ["component-unexpected-prop"]

[tool.t-linter.severity]
component-missing-prop = "warning"

[tool.t-linter.per-file-ignores]
"tests/**" = ["component-unexpected-prop"]
```

A `pyproject.toml` that t-linter cannot read, such as one with an unknown SQL
dialect, is an error: the CLI prints the reason and exits with code `2`, and the
LSP shows the reason and publishes no diagnostics for the project's files until
it is fixed.

### Supported Keys

| Key | Description |
|-----|-------------|
| `line-length` | Formatter print width for HTML, T-HTML, and TDOM templates only |
| `exclude` | Override the built-in default excludes |
| `extend-exclude` | Add more exclude patterns on top of the defaults |
| `ignore-file` | Path to a gitignore-style ignore file, relative to the project root |
| `ignore` | Disable lint rules globally |
| `severity` | Override rule severity with `error` or `warning` |
| `per-file-ignores` | Disable lint rules for paths matching project-root-relative globs |

Unknown rule names are accepted so projects can share configuration across
different t-linter versions. `python-parse-error` and `file-read-error` are not
disabled by rule ignore settings.

Changing a rule to `warning` changes the printed severity only. `check
--error-on-issues` still exits with code `1` when any diagnostics remain.

### SQL Keys

SQL settings live in `[tool.t-linter.sql]`:

```toml
[tool.t-linter.sql]
dialect = "postgresql"
```

| Key | Description |
|-----|-------------|
| `dialect` | SQL dialect that SQL templates parse as: `generic` (default), `postgresql`, `mysql`, `sqlite`, `mssql`, `snowflake`, `bigquery`, `duckdb`, `redshift`, `clickhouse`, `hive`, `ansi`, `databricks`, `spark`, `oracle`, or `teradata`, or a list of them, such as `["postgresql", "sqlite"]`, for SQL that runs on each of these databases: each template is checked in every listed dialect. psycopg templates always parse as PostgreSQL, and a template's marker or a `dialect.name` branch around it may select its own dialects. An unknown dialect name, or an empty list, is a configuration error. |
| `library` | SQL library, `psycopg` or `sqlalchemy` (case-insensitive), for SQL templates whose call site does not name one |

See [SQL Notes](../supported-languages.md#sql-notes) for how dialects and
libraries change SQL validation, and [SQL Catalog Cache](sql-catalog-cache.md)
for `database-url` and `search-path`. In the LSP, the same keys can be set under
the `sql` initialization option.

## Inline Suppression

Use `# t-linter: ignore` to suppress all lint diagnostics for a line, or
`# t-linter: ignore[rule-a, rule-b]` for specific rules:

```python
payload: Annotated[Template, "html"] = t"<div><"  # t-linter: ignore

# t-linter: ignore[component-unexpected-prop]
template: Annotated[Template, "thtml"] = t"<Button label='Save' tone='info' />"
```

Line-end comments suppress diagnostics that start on the same line. Standalone
comments suppress diagnostics that start on the following line. When the comment
is placed on the template string start line, or immediately before it, it also
suppresses diagnostics that start inside that template string.

Inline suppression applies to t-linter lint diagnostics. LSP diagnostics from
external type checkers are not suppressed by these comments.

## Rule Names

- `embedded-parse-error`
- `file-read-error`
- `python-parse-error`
- `component-missing-prop`
- `component-unexpected-prop`
- `component-prop-type-error`
- `component-unresolved`
- `template-schema-missing-key`
- `template-schema-unknown-key`
- `template-schema-type-shape`
- `binding-unresolved`
- `template-metadata-unknown-dialect`
- `sql-conversion-unsupported`
- `sql-format-spec-unknown`
- `sql-composable-spec-mismatch`
- `sql-dict-needs-json-wrapper`
- `sql-in-clause`
- `sql-interpolation-in-quotes`
- `sql-misspelt-keyword`
- `sql-multi-statement`
- `sql-nested-template`
- `sql-tuple-parameter`

## Ignore File

By default, t-linter reads `.t-linterignore` from the project root if it exists. This file follows the same syntax as `.gitignore`:

```text
# Ignore generated files
generated/
*_generated.py

# Ignore vendor directory
vendor/

# Ignore specific files
tests/fixtures/*.py
```

You can specify a custom ignore file path using the `ignore-file` key in `pyproject.toml`.
