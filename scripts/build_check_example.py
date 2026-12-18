"""Draw `docs/assets/check-example.svg`, what `t-linter check` prints for the README's example.

The example is the part of the README between `<!-- check-example -->` and
`<!-- /check-example -->`. Each Python block in it is a file of the example's project and names
that file on its first line, such as `# app/users.py`. The script runs `t-linter check --color
always` on the project and draws what it prints as a terminal shows it (`ansi_svg.py`).
`crates/t-linter/tests/docs_examples.rs` checks that the image still shows what `t-linter check`
prints.

Usage:
    python scripts/build_check_example.py [--bin target/release/t-linter]
    python scripts/build_check_example.py --check  # exit 1 if the image is out of date
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import ansi_svg

ROOT_DIR = Path(__file__).parent.parent
README = ROOT_DIR / "README.md"
IMAGE = ROOT_DIR / "docs" / "assets" / "check-example.svg"
START = "<!-- check-example -->"
END = "<!-- /check-example -->"
COMMAND = "t-linter check app"
TERMINAL_COLUMNS = 100
TITLE = "t-linter check on the example of the README"
PYTHON_BLOCK = re.compile(
    r"^```python\n# (?P<path>\S+)\n(?P<body>.*?)^```$", re.M | re.S
)


def example_files(readme: str) -> dict[str, str]:
    """The files of the README's example, by their paths in the project."""
    start = readme.index(START)
    example = readme[start : readme.index(END, start)]
    files = {match["path"]: match["body"] for match in PYTHON_BLOCK.finditer(example)}
    if not files:
        sys.exit(
            f"no Python block names its file between {START} and {END} in README.md"
        )
    return files


def check_output(binary: Path, files: dict[str, str]) -> str:
    """What `COMMAND` prints, with color, in a project that holds `files`."""
    with tempfile.TemporaryDirectory() as project:
        for path, body in files.items():
            file = Path(project, path)
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(body, encoding="utf-8")
        # An empty pyproject.toml keeps the project's configuration out of a parent directory's.
        Path(project, "pyproject.toml").write_text("", encoding="utf-8")
        env = {key: value for key, value in os.environ.items() if key != "NO_COLOR"}
        out = subprocess.run(
            [str(binary.resolve()), *COMMAND.split()[1:], "--color", "always"],
            cwd=project,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
    if out.returncode != 0:
        sys.exit(
            f"`{COMMAND}` on the README's example failed ({out.returncode}):\n{out.stderr}"
        )
    return out.stdout


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--bin",
        type=Path,
        help="the t-linter binary (default: target/release, then target/debug)",
    )
    parser.add_argument(
        "--check", action="store_true", help="exit 1 if the image is out of date"
    )
    args = parser.parse_args()
    name = "t-linter.exe" if os.name == "nt" else "t-linter"
    binary = args.bin or next(
        (
            path
            for path in (
                ROOT_DIR / "target" / profile / name for profile in ("release", "debug")
            )
            if path.exists()
        ),
        None,
    )
    if binary is None:
        sys.exit(
            "no t-linter binary: build one with `cargo build --release` or pass --bin"
        )
    output = check_output(binary, example_files(README.read_text(encoding="utf-8")))
    prompt = f"\x1b[36m$\x1b[0m {COMMAND}\n"
    image = ansi_svg.render(prompt + output, TERMINAL_COLUMNS, TITLE)
    if args.check:
        if not IMAGE.exists() or IMAGE.read_text(encoding="utf-8") != image:
            sys.exit(
                f"{IMAGE.relative_to(ROOT_DIR)} is out of date: run python scripts/build_check_example.py"
            )
        return
    IMAGE.write_text(image, encoding="utf-8")


if __name__ == "__main__":
    main()
