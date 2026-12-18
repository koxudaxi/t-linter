# t-linter

Intelligent syntax highlighting, validation, and formatting for Python template strings ([PEP 750](https://peps.python.org/pep-0750/)).

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![PyPI](https://img.shields.io/pypi/v/t-linter.svg)](https://pypi.org/project/t-linter/)
[![VSCode Marketplace](https://img.shields.io/visual-studio-marketplace/v/koxudaxi.t-linter.svg)](https://marketplace.visualstudio.com/items?itemName=koxudaxi.t-linter)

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

![t-linter check in a terminal reports four errors: a psycopg parameter inside a string literal, the typo FORM, an unclosed b tag, and a misindented key in a Kubernetes manifest](assets/check-example.svg)

## Features

- **Linting** - Detect syntax errors in embedded HTML, JSON, YAML, TOML, CSS, JavaScript, SQL
- **Formatting** - Canonical formatting for HTML, T-HTML, TDOM, JSON, YAML, TOML templates
- **Syntax Highlighting** - Smart highlighting via LSP semantic tokens
- **Type-based Detection** - Understands `Annotated[Template, "html"]`, type aliases, and marker classes with `tstring_language`
- **Interpolation Type Checking** - Optional LSP diagnostics for JSON, YAML, TOML, psycopg SQL, and TDOM interpolations through Ty, Pyright, or Pyrefly
- **SQL Catalog Cache** - Narrows psycopg SQL parameters from PostgreSQL metadata, even when the editor session has no live database
- **JSON Schema Binding** - Checks JSON template keys and static value shapes against `TypedDict` or dataclass models with `Json(schema=...)`
- **Callee Inference** - Detects backend languages from helpers such as `tdom.html(...)` and SQLAlchemy's `tstring(...)`
- **Fast** - Single Rust binary with Tree-sitter parsers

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
  ([SQL Catalog Cache](usage/sql-catalog-cache.md)).
- **SQLAlchemy**: `tstring()`. The SQL parses in the template's dialect, and
  each interpolated element as the kind of SQL it renders: a `func` call as a
  function call, `column()` or `select()` as a name, value or subquery. The SQL
  inside `text()` is not checked, and a template that interpolates it reports no
  parse error.
- **tdom**: `html()` and `svg()`.

See [SQL Notes](supported-languages.md#sql-notes) for the details.

## Quick Start

Install t-linter:

```bash
pip install t-linter
```

Check your Python files for template string issues:

```bash
t-linter check src/
```

Rewrite supported template literals in place:

```bash
t-linter format src/
```

Start the LSP server for editor integration:

```bash
t-linter lsp
```

Prepare psycopg SQL catalog metadata for type-aware editor diagnostics:

```bash
DATABASE_URL=postgresql://postgres:postgres@localhost/app t-linter sql prepare .
```

See [SQL Catalog Cache](usage/sql-catalog-cache.md) for the cache workflow and
CI recommendations.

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
