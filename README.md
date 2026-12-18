# t-linter 🐍✨

Intelligent syntax highlighting, validation, and formatting for Python template strings (PEP 750).

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![PyPI](https://img.shields.io/pypi/v/t-linter.svg)](https://pypi.org/project/t-linter/)
[![VSCode Marketplace](https://img.shields.io/visual-studio-marketplace/v/koxudaxi.t-linter.svg)](https://marketplace.visualstudio.com/items?itemName=koxudaxi.t-linter)

> 📣 💼 Maintainer update: Open to opportunities. 🔗 [koxudaxi.dev](https://koxudaxi.dev/?utm_source=github_readme&utm_medium=top&utm_campaign=open_to_work)

## 📖 Documentation

**👉 [t-linter.koxudaxi.dev](https://t-linter.koxudaxi.dev)**

- 📦 [Installation](https://t-linter.koxudaxi.dev/installation/) - PyPI, VSCode Extension, Build from source
- 🔍 [Check Command](https://t-linter.koxudaxi.dev/usage/cli/check/) - CLI validation & output formats
- 🧹 [Format Command](https://t-linter.koxudaxi.dev/usage/cli/format/) - Canonical formatting for supported templates
- 🖥️ [LSP Server](https://t-linter.koxudaxi.dev/usage/cli/lsp/) - Editor integration (VSCode, Claude Code, Codex, Neovim, etc.)
- 🧪 [Interpolation Type Checking](https://t-linter.koxudaxi.dev/usage/interpolation-type-checking/) - Optional type checker-backed diagnostics
- 🗄️ [SQL Catalog Cache](https://t-linter.koxudaxi.dev/usage/sql-catalog-cache/) - PostgreSQL-backed psycopg parameter narrowing
- ⚙️ [Configuration](https://t-linter.koxudaxi.dev/usage/configuration/) - pyproject.toml & ignore files
- 🌐 [Supported Languages](https://t-linter.koxudaxi.dev/supported-languages/) - HTML, T-HTML, TDOM, SQL (psycopg, SQLAlchemy), JS, CSS, JSON, YAML, TOML

---

## Overview

t-linter validates and formats embedded languages inside Python template strings (PEP 750). Built with Rust and Tree-sitter for speed, it ships as a single binary that works as both a CLI tool and an LSP server.

- **`t-linter check`** — validate template string syntax
- **`t-linter format`** — canonically reformat supported template literals
- **`t-linter sql prepare`** — cache PostgreSQL parameter metadata for psycopg SQL type narrowing
- **`t-linter lsp`** — start the Language Server Protocol server for editor integration

## Example

Each of these modules imports fine, and each template fails only when it runs: a psycopg query,
a SQLAlchemy query, a tdom component and a Kubernetes manifest rendered with yaml-tstring.

<!-- check-example -->
```python
# app/search.py
from psycopg import Connection


def search_users(conn: Connection, name: str):
    return conn.execute(t"SELECT id, name FROM users WHERE name LIKE '%{name}%'")
```

```python
# app/users.py
from sqlalchemy import Connection, tstring


def find_user(conn: Connection, user_id: int):
    return conn.execute(tstring(t"SELECT id, name FORM users WHERE id = {user_id}"))
```

```python
# app/views.py
from tdom import html


def user_card(name: str, avatar: str):
    return html(t"<div class='card'><img src={avatar}><b>{name}</div>")
```

```python
# app/deploy.py
from string.templatelib import Template
from typing import Annotated

from yaml_tstring import render_text


def pod(name: str, image: str) -> str:
    manifest: Annotated[Template, "yaml"] = t"""\
apiVersion: v1
kind: Pod
metadata:
  name: {name}
spec:
  containers:
    - name: {name}
      image: {image}
     ports:
        - containerPort: 8080
"""
    return render_text(manifest)
```
<!-- /check-example -->

`t-linter check` finds all four with no configuration: PostgreSQL does not substitute a
parameter inside a string literal, `FORM` is a typo, `<b>` is never closed, and `ports:` is one
space to the left of `image:`. t-linter knows the psycopg, SQLAlchemy and tdom calls; the
manifest says it is YAML with `Annotated`.

![t-linter check in a terminal reports four errors: a psycopg parameter inside a string literal, the typo FORM, an unclosed b tag, and a misindented key in a Kubernetes manifest](https://raw.githubusercontent.com/koxudaxi/t-linter/main/docs/assets/check-example.svg)

## Features

- 🔍 **Linting** - Detect syntax errors in embedded HTML, JSON, YAML, TOML, CSS, JavaScript, SQL
- 🧹 **Formatting** - Canonical formatting for HTML, T-HTML, TDOM, JSON, YAML, TOML templates
- 🎨 **Syntax Highlighting** - Smart highlighting via LSP semantic tokens
- 🔧 **Type-based Detection** - Understands `Annotated[Template, "html"]`, type aliases, and marker classes with `tstring_language`
- 🧪 **Interpolation Type Checking** - Optional LSP diagnostics for JSON, YAML, TOML, psycopg SQL, and TDOM interpolations through Ty, Pyright, or Pyrefly
- 🗄️ **SQL Catalog Cache** - Narrows psycopg SQL parameters from PostgreSQL metadata, even when the editor session has no live database
- 📐 **JSON Schema Binding** - Checks JSON template keys and static value shapes against `TypedDict` or dataclass models with `Json(schema=...)`
- 🧩 **Callee Inference** - Detects backend languages from helpers such as `tdom.html(...)` and SQLAlchemy's `tstring(...)`
- 🚀 **Fast** - Single Rust binary with Tree-sitter parsers

## Supported Languages

| Language | Annotation | Libraries | Check | Format | Highlight |
|----------|-----------|-----------|:-----:|:------:|:---------:|
| **HTML** | `"html"` | — | ✅ | ✅ | ✅ |
| **T-HTML** | `"thtml"` | — | ✅ | ✅ | ✅ |
| **TDOM** | `"tdom"` | tdom | ✅ | ✅ | ✅ |
| **JSON** | `"json"` | — | ✅ | ✅ | ✅ |
| **YAML** | `"yaml"`, `"yml"` | — | ✅ | ✅ | ✅ |
| **TOML** | `"toml"` | — | ✅ | ✅ | ✅ |
| **CSS** | `"css"` | — | ✅ | — | ✅ |
| **JavaScript** | `"javascript"`, `"js"` | — | ✅ | — | ✅ |
| **SQL** | `"sql"` | psycopg, SQLAlchemy | ✅ | — | ✅ |

For HTML, T-HTML, TDOM, JSON, YAML, and TOML, t-linter uses dedicated Rust backends (`tstring-*` crates) for strict validation and canonical formatting. SQL is validated by the `tstring-sql` backend in a configurable dialect. CSS and JavaScript use Tree-sitter for syntax validation, and every language uses Tree-sitter for highlighting.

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
  ([SQL Catalog Cache](https://t-linter.koxudaxi.dev/usage/sql-catalog-cache/)).
- **SQLAlchemy**: `tstring()`. The SQL parses in the template's dialect, and
  each interpolated element as the kind of SQL it renders: a `func` call as a
  function call, `column()` or `select()` as a name, value or subquery. The SQL
  inside `text()` is not checked, and a template that interpolates it reports no
  parse error.
- **tdom**: `html()` and `svg()`.

See [SQL Notes](https://t-linter.koxudaxi.dev/supported-languages/#sql-notes) for the details.

## Installation

### PyPI (Recommended)

```bash
pip install t-linter
```

Or add to your project's dependencies:
```bash
# Using uv (recommended)
uv add t-linter

# Or using pip with requirements.txt
echo "t-linter" >> requirements.txt
pip install -r requirements.txt
```

This provides the `t-linter` CLI tool and LSP server.

**[→ View on PyPI](https://pypi.org/project/t-linter/)**

### VSCode Extension

If you use VSCode, install the extension for seamless editor integration:

1. Open VSCode → Extensions (Ctrl+Shift+X / Cmd+Shift+X)
2. Search for "t-linter" → Install "T-Linter" by koxudaxi
3. On Linux x64, macOS x64/arm64, and Windows x64, the extension bundles the `t-linter` binary, so no separate PyPI install is required.
4. On unsupported platforms, or if you want to override the bundled binary, install `t-linter` via PyPI (see above) and set `t-linter.serverPath` to the full executable path.
5. Choose one save-time formatting mode:
   - **Ruff coexistence mode** keeps Ruff as the Python formatter and runs t-linter through `source.fixAll.t-linter`:
     ```json
     {
       "[python]": {
         "editor.defaultFormatter": "charliermarsh.ruff",
         "editor.formatOnSave": true,
         "editor.codeActionsOnSave": {
           "source.fixAll.t-linter": "explicit"
         }
       }
     }
     ```
   - **t-linter formatter mode** keeps the existing formatter-only workflow:
     ```json
     {
       "[python]": {
         "editor.defaultFormatter": "koxudaxi.t-linter",
         "editor.formatOnSave": true
       }
     }
     ```
     Set `"t-linter.format.runRuffPipeline": true` if you want this formatter mode to run Ruff fixAll, import organization, Ruff formatting, and then t-linter in one composed formatting transaction.
   VSCode only allows one default formatter per language, which is why t-linter also exposes a save-time code action lane for template-string formatting.
6. If semantic highlighting conflicts with another Python extension, set the Python language server to `"None"` in your workspace settings:
   ```json
   {
       "python.languageServer": "None"
   }
   ```
   If you need those features, you can keep the Python language server enabled. t-linter will still provide template-string diagnostics, code actions, and formatting, though semantic highlighting may conflict.

If you use an external `t-linter` binary and it is not in your PATH, set `t-linter.serverPath` in VSCode settings to the full path of the executable.

**[→ Install from VSCode Marketplace](https://marketplace.visualstudio.com/items?itemName=koxudaxi.t-linter)**

### Build from Source

```bash
git clone https://github.com/koxudaxi/t-linter
cd t-linter
cargo install --path crates/t-linter
```

## Usage

### Check

Validate template strings for syntax errors:

```bash
# Check a single file
t-linter check file.py

# Check a directory
t-linter check src/

# Output formats: human (default), json, github, sarif
t-linter check file.py --format json
t-linter check file.py --format github  # GitHub Actions annotations
t-linter check file.py --format sarif   # SARIF 2.1.0

# Exit with error code if issues found (useful for CI)
t-linter check file.py --error-on-issues

# Apply or preview suggested edits
t-linter check file.py --fix
t-linter check file.py --diff

# Color: auto (default; on a terminal unless NO_COLOR is set), always, never
t-linter check file.py --color never
```

Example output:
```text
example.py:4:47: error[embedded-parse-error] Expected a JSON value. (language=json)
1 files scanned, 1 templates scanned, 1 diagnostics, 0 failed files
```

JSON templates can also be bound to a Python schema marker so `t-linter check`
validates required keys, unknown keys, and static scalar shapes:

```python
from typing import Annotated, NotRequired, TypedDict
from string.templatelib import Template
from json_tstring import Json

class Order(TypedDict):
    id: int
    name: str
    note: NotRequired[str]

payload: Annotated[Template, Json(schema=Order)] = (
    t'{{"id": "abc", "nme": "Ada"}}'
)
```

`Json(schema=Order)` declares the JSON template language and binds the schema.
`payload: Json[Order] = t"..."` is also accepted as a shorthand. Plain string
metadata such as `Annotated[Template, "json"]` remains supported for
language-only detection, but new code should not combine it with `Json(...)`;
t-linter reports redundant or conflicting language metadata. t-linter reads the
annotation text only; the template is still a normal Python template string.

Exit codes:

| Code | Meaning |
|------|---------|
| `0` | Run completed successfully |
| `1` | Issues were found and `--error-on-issues` was set |
| `2` | Operational failure such as an unreadable file |

### Format

Rewrite supported template literals (HTML, T-HTML, TDOM, JSON, YAML, TOML) in place:

```bash
# Format a single file
t-linter format file.py

# Format a directory
t-linter format src/

# Check whether formatting would change any files (for CI)
t-linter format --check file.py

# Override the formatter line length
t-linter format --line-length 100 file.py

# Format stdin
cat file.py | t-linter format --stdin-filename file.py -
```

Templates in unsupported languages (CSS, JavaScript, SQL) are left unchanged.

For CI pipelines that also use Ruff, run the tools explicitly in sequence:

```bash
ruff check --fix . && ruff format . && t-linter format .
ruff check . && ruff format --check . && t-linter format --check .
```

### Stats

Count template strings without running diagnostics:

```bash
t-linter stats .
t-linter stats . --format json
```

### SQL Dialect

psycopg templates always parse as PostgreSQL, and other SQL templates as
generic SQL unless a dialect is chosen. Set `dialect` to the database the
project runs on, or list every database the same SQL runs on, such as SQLite in
tests and PostgreSQL in production:

```toml
[tool.t-linter.sql]
dialect = ["postgresql", "sqlite"]
```

A marker, as in `Annotated[Template, Sql(dialect="sqlite")]`, or a branch, as in
`if conn.dialect.name == "sqlite":`, selects the dialect of the templates it
covers. See [SQL Notes](docs/supported-languages.md#sql-notes) for how the
three combine.

### SQL Catalog Cache

For psycopg SQL templates, t-linter can cache PostgreSQL describe metadata and
use it later for LSP interpolation type diagnostics:

```toml
[tool.t-linter.sql]
library = "psycopg"
database-url = "env:DATABASE_URL"
search-path = "public"
```

```bash
DATABASE_URL=postgresql://postgres:postgres@localhost/app t-linter sql prepare .
DATABASE_URL=postgresql://postgres:postgres@localhost/app t-linter sql prepare --check .
```

Commit `.t-linter/sql-cache/` with the code. When PostgreSQL is reachable,
`--check` reports stale or missing cache entries with exit code `2`; when the
configured database URL resolves but the database is unreachable and a committed
cache exists, it trusts that cache and exits successfully. The LSP reads the
cache, narrows plain parameters such as `{user_id}` from PostgreSQL types, and
reports diagnostics on the original interpolation expression.

Set `T_LINTER_SQL_PYTHON` if `python3` on `PATH` does not have `psycopg`
installed. See [SQL Catalog Cache](docs/usage/sql-catalog-cache.md) for the full
workflow.

### LSP Server

Start the Language Server Protocol server for editor integration:

```bash
t-linter lsp

# Start the LSP server with the composed Ruff pipeline -> t-linter document formatting
t-linter lsp --ruff-pipeline
```

The LSP server provides:

- **Semantic Tokens** — syntax highlighting for embedded languages
- **Diagnostics** — real-time validation with 250ms debouncing
- **Interpolation Type Checking** — optional JSON, YAML, TOML, psycopg SQL interpolation value diagnostics and TDOM component prop interpolation diagnostics through Ty, Pyright, or Pyrefly
- **Document Formatting** — full document and range formatting
- **Code Actions** — `source.fixAll.t-linter` for document-level rewrites and `refactor.rewrite.t-linter` for single-template selection rewrites

Interpolation value type checking is opt-in and applies to JSON, YAML, TOML, psycopg SQL templates and TDOM component props. Enable it from an LSP client with initialization options:

```json
{
  "typeChecking": {
    "enabled": true,
    "checker": "pyright",
    "command": "/path/to/pyright-langserver",
    "args": ["--stdio"]
  }
}
```

When `command` and `args` are omitted, t-linter uses the selected checker defaults: `ty server`, `pyright-langserver --stdio`, or `pyrefly lsp`. It searches active virtual environments, workspace `.venv`/`venv`, uv projects, and then the checker on `PATH`.

See [Interpolation Type Checking](docs/usage/interpolation-type-checking.md)
for the architecture, behavior, and implementation details.

#### Claude Code

Add t-linter as an LSP server in your project's `.claude/settings.json`:

```json
{
  "lsp": {
    "t-linter": {
      "command": "t-linter",
      "args": ["lsp"],
      "languages": ["python"]
    }
  }
}
```

Claude Code will then use t-linter's diagnostics when editing Python files containing template strings.

#### Codex

Add the LSP configuration to your project's `codex.json` or start t-linter's LSP server as part of your development environment. The `t-linter check` and `t-linter format` commands can also be used directly in Codex's sandbox:

```bash
t-linter check src/
t-linter format --check src/
```

#### Neovim

```lua
vim.lsp.start({
  name = "t-linter",
  cmd = { "t-linter", "lsp" },
  filetypes = { "python" },
})
```

#### Other Editors

Any editor with LSP support can use t-linter. Configure the LSP client to start `t-linter lsp` as the server command for Python files.

### Configuration

Configuration via `pyproject.toml`:

```toml
[tool.t-linter]
line-length = 80
extend-exclude = ["generated", "vendor"]
ignore-file = ".t-linterignore"
```

| Key | Description |
|-----|-------------|
| `line-length` | Formatter print width (applies to HTML, T-HTML, and TDOM only; JSON, YAML, and TOML use fixed formatting rules) |
| `exclude` | Override the built-in default excludes |
| `extend-exclude` | Add more exclude patterns on top of the defaults |
| `ignore-file` | Path to a gitignore-style ignore file, relative to the project root |

By default, `t-linter` also reads `.t-linterignore` from the project root if it exists.

## Quick Start Example

```python
from typing import Annotated
from string.templatelib import Template

def render_html(template: Annotated[Template, "html"]) -> None:
    pass


def run_sql(template: Annotated[Template, "sql"]) -> None:
    pass


type css = Annotated[Template, "css"]
type yaml_config = Annotated[Template, "yaml"]
type toml_config = Annotated[Template, "toml"]


def load_styles(template: css) -> None:
    pass


def load_yaml(template: yaml_config) -> None:
    pass


def load_toml(template: toml_config) -> None:
    pass


title = "t-linter"
heading = "Template strings with syntax highlighting"
content = "Interpolations stay as normal Python expressions."

render_html(t"""
<!DOCTYPE html>
<html>
    <head>
        <title>{title}</title>
    </head>
    <body>
        <h1 style="color: #007acc">{heading}</h1>
        <p>{content}</p>
    </body>
</html>
""")

start_date = "2026-01-01"

run_sql(t"""
SELECT u.name, u.email, p.title
FROM users u
JOIN posts p ON u.id = p.author_id
WHERE u.created_at > {start_date}
ORDER BY u.name
""")

padding = 24

load_styles(t"""
.container {{
    max-width: 1200px;
    margin: 0 auto;
    padding: {padding}px;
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

Use `{{` and `}}` when the embedded language needs literal braces, such as CSS
or JSON objects.

For `html`, `<title>{value}</title>` is allowed and treated as escaped text.
`<script>`, `<style>`, and `<textarea>` still reject interpolations for safety.

## Roadmap

### Planned Features
- ✅ **Language Server Protocol (LSP)** - Fully implemented
- ✅ **Syntax Highlighting** - Supports HTML, T-HTML, TDOM, SQL, JavaScript, CSS, JSON, YAML, TOML
- ✅ **Type Alias and Marker Support** - Recognizes `type html = Annotated[Template, "html"]` and marker classes with `tstring_language`
- ✅ **Linting (`check` command)** - Validate template strings for syntax errors
- ✅ **Formatting (`format` command)** - Canonical formatting for HTML, T-HTML, TDOM, JSON, YAML, TOML
- ✅ **Statistics (`stats` command)** - Analyze template string usage across codebases
- 📋 **Cross-file Type Resolution** - Track type aliases across module boundaries
