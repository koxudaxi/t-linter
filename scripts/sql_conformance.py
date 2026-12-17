#!/usr/bin/env python3
"""Checks t-linter's SQL rules against what each SQL library does at runtime.

Each case under tests/sql_conformance/<library>/ starts with two lines:

    # expect: rule:severity, ...
    # runtime: raises | runs

The Rust runner checks that t-linter reports exactly those rules at those severities,
among its SQL rules and SQL parse errors (embedded-parse-error), with the library
folder's pyproject.toml. The Python runner runs the case, then hands
what it built to the library, or calls the case's run() when the call that receives the
template decides what the library makes of it, and checks that the library raises or
runs as stated; an exception from the case's own code fails the case. An error means
the code always fails, so a case expecting one must raise; a warning flags code that
fails only for some values, and its case states which.
"""

from __future__ import annotations

import argparse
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


def run_psycopg(namespace: dict[str, object]) -> None:
    from psycopg import sql

    sql.as_string(namespace["TEMPLATE"])


def run_sqlalchemy(namespace: dict[str, object]) -> None:
    import sqlalchemy

    with sqlalchemy.create_engine("sqlite://").connect() as connection:
        connection.execute(namespace["STATEMENT"])


@dataclass(frozen=True)
class Library:
    name: str
    run: Callable[[dict[str, object]], None]


LIBRARIES = {
    library.name: library
    for library in (
        Library(name="psycopg", run=run_psycopg),
        Library(name="sqlalchemy", run=run_sqlalchemy),
    )
}


@dataclass(frozen=True)
class Case:
    path: pathlib.Path
    # (rule, severity) pairs.
    expected: frozenset[tuple[str, str]]
    raises: bool
    source: str


def read_cases(cases_dir: pathlib.Path) -> list[Case]:
    cases: list[Case] = []
    for path in sorted(cases_dir.glob("*.py")):
        source = path.read_text()
        expect_line, runtime_line = ([*source.splitlines(), "", ""])[:2]
        if not expect_line.startswith("# expect:"):
            raise SystemExit(f"{path}: first line must be '# expect: rule:severity, ...'")
        runtime = runtime_line.removeprefix("# runtime:").strip()
        if not runtime_line.startswith("# runtime:") or runtime not in {"raises", "runs"}:
            raise SystemExit(f"{path}: second line must be '# runtime: raises' or '# runtime: runs'")
        expected = frozenset(
            tuple(item.strip().split(":", 1))
            for item in expect_line.removeprefix("# expect:").split(",")
            if item.strip()
        )
        if any(len(item) != 2 or item[1] not in {"error", "warning"} for item in expected):
            raise SystemExit(f"{path}: each expected rule must be 'rule:error' or 'rule:warning'")
        if any(severity == "error" for _, severity in expected) and runtime != "raises":
            raise SystemExit(f"{path}: a case that expects an error must raise")
        cases.append(
            Case(path=path, expected=expected, raises=runtime == "raises", source=source)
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
        run = namespace.get("run") or (lambda: library.run(namespace))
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
        cases = read_cases(cases_dir)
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
