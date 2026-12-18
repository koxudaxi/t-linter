use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEST_DIR_ID: AtomicU64 = AtomicU64::new(0);

fn test_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let unique_id = NEXT_TEST_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "t-linter-docs-{name}-{}-{nanos}-{unique_id}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_file(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

fn run_check(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_t-linter"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn extract_python_block_after_heading(markdown: &str, heading: &str) -> String {
    let mut saw_heading = false;
    let mut in_python_block = false;
    let mut lines = Vec::new();

    for line in markdown.lines() {
        if !saw_heading {
            if line.trim() == heading {
                saw_heading = true;
            }
            continue;
        }

        if !in_python_block {
            if line.trim() == "```python" {
                in_python_block = true;
            }
            continue;
        }

        if line.trim() == "```" {
            return lines.join("\n");
        }

        lines.push(line);
    }

    panic!("Failed to extract python block after heading: {heading}");
}

fn assert_doc_example_is_clean(relative_path: &str, heading: &str, expected_templates: u64) {
    let markdown_path = repo_root().join(relative_path);
    let markdown = fs::read_to_string(&markdown_path).unwrap();
    let code = extract_python_block_after_heading(&markdown, heading);

    let dir = test_dir("docs-example");
    let path = dir.join("example.py");
    write_file(&path, &code);

    let output = run_check(&dir, &["check", "example.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(
        output.status.code(),
        Some(0),
        "check failed for {relative_path} / {heading}\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert_eq!(
        json["summary"]["diagnostics"].as_u64(),
        Some(0),
        "docs example produced diagnostics for {relative_path} / {heading}\nstdout:\n{stdout}"
    );
    assert_eq!(
        json["summary"]["templates_scanned"].as_u64(),
        Some(expected_templates),
        "unexpected template count for {relative_path} / {heading}\nstdout:\n{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn readme_quick_start_example_stays_lintable() {
    assert_doc_example_is_clean("README.md", "## Quick Start Example", 5);
}

#[test]
fn docs_index_quick_start_example_stays_lintable() {
    assert_doc_example_is_clean("docs/index.md", "## Quick Start Example", 5);
}

#[test]
fn llms_full_quick_start_example_stays_lintable() {
    assert_doc_example_is_clean("docs/llms-full.txt", "## Quick Start Example", 5);
}

#[test]
fn supported_languages_detection_example_stays_lintable() {
    assert_doc_example_is_clean("docs/supported-languages.md", "## Language Detection", 2);
}

#[test]
fn supported_languages_sql_dialect_example_stays_lintable() {
    assert_doc_example_is_clean("docs/supported-languages.md", "## SQL Notes", 4);
}

#[test]
fn supported_languages_examples_stay_lintable() {
    assert_doc_example_is_clean("docs/supported-languages.md", "## Examples", 9);
}

#[test]
fn llms_full_supported_languages_examples_stay_lintable() {
    assert_doc_example_is_clean("docs/llms-full.txt", "## Examples", 9);
}

/// The files of the example between `<!-- check-example -->` and `<!-- /check-example -->`, as
/// `scripts/build_check_example.py` reads them: each Python block names its file on its first
/// line.
fn check_example_files(markdown: &str) -> Vec<(String, String)> {
    let start = markdown
        .find("<!-- check-example -->")
        .expect("no <!-- check-example -->");
    let end = start
        + markdown[start..]
            .find("<!-- /check-example -->")
            .expect("no <!-- /check-example -->");
    let mut files = Vec::new();
    let mut block: Option<Vec<&str>> = None;
    for line in markdown[start..end].lines() {
        match (&mut block, line) {
            (None, "```python") => block = Some(Vec::new()),
            (Some(lines), "```") => {
                let path = lines[0].strip_prefix("# ").expect("a block names its file");
                files.push((path.to_string(), lines[1..].join("\n") + "\n"));
                block = None;
            }
            (Some(lines), line) => lines.push(line),
            (None, _) => {}
        }
    }
    files
}

/// The text of an image `scripts/ansi_svg.py` drew, without the spaces, which it draws as places.
fn svg_text(svg: &str) -> String {
    let mut text = String::new();
    let mut rest = svg;
    while let Some(open) = rest.find("<tspan") {
        let body = &rest[open..];
        let start = body.find('>').unwrap() + 1;
        let end = body.find("</tspan>").unwrap();
        text.push_str(&body[start..end]);
        rest = &body[end..];
    }
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect()
}

#[test]
fn check_example_image_shows_what_check_prints() {
    let root = repo_root();
    let files = check_example_files(&fs::read_to_string(root.join("README.md")).unwrap());
    assert!(!files.is_empty());
    assert_eq!(
        files,
        check_example_files(&fs::read_to_string(root.join("docs/index.md")).unwrap()),
        "README.md and docs/index.md show different examples"
    );

    let dir = test_dir("check-example");
    for (path, contents) in &files {
        write_file(&dir.join(path), contents);
    }
    write_file(&dir.join("pyproject.toml"), "");
    let output = run_check(&dir, &["check", "app", "--color", "never"]);
    let printed = format!(
        "$ t-linter check app\n{}",
        String::from_utf8(output.stdout).unwrap()
    );
    let image = fs::read_to_string(root.join("docs/assets/check-example.svg")).unwrap();

    assert_eq!(
        svg_text(&image),
        // The image shows the paths a Unix terminal prints.
        printed
            .replace('\\', "/")
            .split_whitespace()
            .collect::<String>(),
        "docs/assets/check-example.svg is out of date: run python scripts/build_check_example.py"
    );
    let _ = fs::remove_dir_all(dir);
}
