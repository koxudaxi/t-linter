#!/usr/bin/env python3
"""Checks t-linter's SQL rules against what each SQL library does at runtime.

Each case under tests/sql_conformance/<library>/ starts with two lines:

    # expect: rule:severity, ...
    # runtime: raises | runs | raises on the server

The Rust runner checks that t-linter reports exactly those rules at those severities,
among its SQL rules and SQL parse errors (embedded-parse-error), with the library
folder's pyproject.toml. The Python runner runs the case, then hands what it built (the
library's TEMPLATE or STATEMENT) to the library, or calls the case's run() when the call
that receives the template decides what the library makes of it, and checks that the
library raises or runs as stated; an exception from the case's own code, or a case with
neither, fails the case. An error means the code always fails, so a case expecting one
must raise; a warning flags code that fails only for some values, and its case states
which.

No database server runs. SQLAlchemy cases execute on an in-memory SQLite database, so
their runtime is SQLite's. psycopg cases run only psycopg's side: execute() turning a
TEMPLATE into a query and its parameters, or run()'s calls into psycopg.sql, which write
the SQL. What PostgreSQL then does is not checked: a case that it rejects states
"raises on the server", which checks only that psycopg's side runs.
"""

from __future__ import annotations

import argparse
import functools
import importlib
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Callable
from dataclasses import dataclass


ROOT = pathlib.Path(__file__).resolve().parents[1]
CASES_ROOT = ROOT / "tests" / "sql_conformance"


def run_psycopg(template: object) -> None:
    # What execute() does before it sends anything to PostgreSQL.
    from psycopg._queries import PostgresQuery
    from psycopg.adapt import Transformer

    PostgresQuery(Transformer()).convert(template, None)


def run_sqlalchemy(statement: object) -> None:
    import sqlalchemy

    with sqlalchemy.create_engine("sqlite://").connect() as connection:
        connection.execute(statement)


@dataclass(frozen=True)
class Library:
    name: str
    # The name a case gives what it hands to the library.
    built: str
    run: Callable[[object], None]
    # Whether run() reaches the database, so a case's runtime is the database's too.
    reaches_database: bool


LIBRARIES = {
    library.name: library
    for library in (
        Library(name="psycopg", built="TEMPLATE", run=run_psycopg, reaches_database=False),
        Library(
            name="sqlalchemy", built="STATEMENT", run=run_sqlalchemy, reaches_database=True
        ),
    )
}

RUNTIMES = {"raises", "runs", "raises on the server"}


@dataclass(frozen=True)
class Case:
    path: pathlib.Path
    # (rule, severity) pairs.
    expected: frozenset[tuple[str, str]]
    runtime: str
    source: str

    @property
    def raises(self) -> bool:
        # A case the server rejects runs on the library's side.
        return self.runtime == "raises"


def read_cases(library: Library, cases_dir: pathlib.Path) -> list[Case]:
    cases: list[Case] = []
    for path in sorted(cases_dir.glob("*.py")):
        source = path.read_text()
        expect_line, runtime_line = ([*source.splitlines(), "", ""])[:2]
        if not expect_line.startswith("# expect:"):
            raise SystemExit(f"{path}: first line must be '# expect: rule:severity, ...'")
        runtime = runtime_line.removeprefix("# runtime:").strip()
        if not runtime_line.startswith("# runtime:") or runtime not in RUNTIMES:
            raise SystemExit(
                f"{path}: second line must be '# runtime: ' and one of {sorted(RUNTIMES)}"
            )
        if runtime == "raises on the server" and library.reaches_database:
            raise SystemExit(
                f"{path}: {library.name} cases run on a database, so they raise or run"
            )
        expected = frozenset(
            tuple(item.strip().split(":", 1))
            for item in expect_line.removeprefix("# expect:").split(",")
            if item.strip()
        )
        if any(len(item) != 2 or item[1] not in {"error", "warning"} for item in expected):
            raise SystemExit(f"{path}: each expected rule must be 'rule:error' or 'rule:warning'")
        if any(severity == "error" for _, severity in expected) and runtime == "runs":
            raise SystemExit(f"{path}: a case that expects an error must raise")
        cases.append(
            Case(path=path, expected=expected, runtime=runtime, source=source)
        )
    return cases


def run_rust(
    library: Library,
    cases_dir: pathlib.Path,
    cases: list[Case],
    t_linter_bin: str | None,
    cargo: str,
) -> bool:
    passed = True
    with tempfile.TemporaryDirectory(prefix=f"t-linter-{library.name}-") as tmp:
        tmp_path = pathlib.Path(tmp)
        shutil.copy(cases_dir / "pyproject.toml", tmp_path / "pyproject.toml")
        for case in cases:
            label = f"{library.name}/{case.path.name}"
            case_path = tmp_path / case.path.name
            case_path.write_text(case.source)
            if t_linter_bin:
                command = [t_linter_bin, "check", case_path.name, "--format", "json"]
            else:
                command = [
                    cargo,
                    "run",
                    "--quiet",
                    "--bin",
                    "t-linter",
                    "--",
                    "check",
                    str(case_path),
                    "--format",
                    "json",
                ]
            completed = subprocess.run(
                command,
                cwd=tmp_path if t_linter_bin else ROOT,
                text=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                check=False,
            )
            if completed.returncode != 0:
                print(f"rust FAIL {label}: exit {completed.returncode}")
                print(completed.stderr)
                passed = False
                continue
            try:
                report = json.loads(completed.stdout)
            except json.JSONDecodeError:
                print(f"rust FAIL {label}: invalid json")
                print(completed.stdout)
                passed = False
                continue
            diagnostics = [
                diagnostic
                for diagnostic in report.get("diagnostics", [])
                if diagnostic.get("rule", "").startswith("sql-")
                or diagnostic.get("rule") == "embedded-parse-error"
            ]
            actual = {
                (diagnostic["rule"], diagnostic["severity"]) for diagnostic in diagnostics
            }
            if actual != case.expected:
                print(
                    f"rust FAIL {label}: expected {sorted(case.expected)}, got {sorted(actual)}"
                )
                passed = False
            else:
                print(f"rust ok   {label}: {sorted(actual)}")
    return passed


def run_python(library: Library, cases: list[Case]) -> bool:
    try:
        module = importlib.import_module(library.name)
    except Exception as exc:
        print(f"python FAIL: failed to import {library.name}: {exc}")
        return False

    print(f"python {library.name} version: {module.__version__}")
    if not library.reaches_database:
        print(f"python {library.name}: checks {library.name}'s side only; no server runs")
    passed = True
    for case in cases:
        label = f"{library.name}/{case.path.name}"
        namespace: dict[str, object] = {"__name__": "__sql_conformance_case__"}
        try:
            exec(compile(case.source, str(case.path), "exec"), namespace)
        except Exception as exc:
            print(f"python FAIL {label}: the case raised {type(exc).__name__}: {exc}")
            passed = False
            continue
        if "run" in namespace:
            run = namespace["run"]
        elif library.built in namespace:
            run = functools.partial(library.run, namespace[library.built])
        else:
            print(f"python FAIL {label}: the case defines neither run() nor {library.built}")
            passed = False
            continue
        try:
            run()
            actual_exception = None
        except Exception as exc:
            actual_exception = type(exc).__name__

        did_raise = actual_exception is not None
        if case.raises != did_raise:
            print(
                f"python FAIL {label}: expected_raise={case.raises}, exception={actual_exception}"
            )
            passed = False
        elif case.runtime == "raises on the server":
            print(f"python ok   {label}: exception=None; the server is not run")
        else:
            print(f"python ok   {label}: exception={actual_exception}")
    return passed


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--cases-root", type=pathlib.Path, default=CASES_ROOT)
    parser.add_argument("--library", choices=["all", *LIBRARIES], default="all")
    parser.add_argument("--runner", choices=["all", "rust", "python"], default="all")
    parser.add_argument("--t-linter-bin", default=os.environ.get("T_LINTER_BIN"))
    parser.add_argument("--cargo", default=os.environ.get("CARGO", "cargo"))
    args = parser.parse_args()

    run_python_cases = args.runner in {"all", "python"}
    if run_python_cases and sys.version_info < (3, 14):
        print(
            f"python SKIP: Python 3.14+ is required for t-strings, got {sys.version.split()[0]}"
        )
        run_python_cases = False

    libraries = (
        LIBRARIES.values() if args.library == "all" else [LIBRARIES[args.library]]
    )
    passed = True
    for library in libraries:
        cases_dir = args.cases_root / library.name
        cases = read_cases(library, cases_dir)
        if args.runner in {"all", "rust"}:
            passed = (
                run_rust(library, cases_dir, cases, args.t_linter_bin, args.cargo)
                and passed
            )
        if run_python_cases:
            passed = run_python(library, cases) and passed
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
