use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::{self as unix_fs, PermissionsExt};

fn test_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("t-linter-{name}-{}-{nanos}", std::process::id()));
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
    run_check_with_pythonpath(dir, args, None)
}

fn run_check_with_pythonpath(
    dir: &Path,
    args: &[&str],
    pythonpath: Option<&Path>,
) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_t-linter"));
    command.args(args).current_dir(dir);
    if let Some(pythonpath) = pythonpath {
        command.env("PYTHONPATH", pythonpath);
    }
    command.output().unwrap()
}

#[test]
fn check_human_reports_issues_without_failing_by_default() {
    let dir = test_dir("human");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py"]);
    let stdout = String::from_utf8(output.stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(stdout.contains("broken.py:"));
    assert!(stdout.contains("error[embedded-parse-error]"));
    assert!(stdout.contains("1 files scanned"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_colors_the_human_report_on_request() {
    let dir = test_dir("color");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );
    let plain = "broken.py:4:41: error[embedded-parse-error] ";

    // Standard output is a pipe here, so `auto` writes no color.
    for args in [
        &["check", "broken.py"][..],
        &["check", "broken.py", "--color", "never"],
    ] {
        let stdout = String::from_utf8(run_check(&dir, args).stdout).unwrap();
        assert!(stdout.starts_with(plain), "{args:?}: {stdout}");
        assert!(!stdout.contains('\x1b'), "{args:?}: {stdout}");
    }

    let output = run_check(&dir, &["check", "broken.py", "--color", "always"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.starts_with(
            "\x1b[1mbroken.py\x1b[0m\x1b[36m:\x1b[0m4\x1b[36m:\x1b[0m41\x1b[36m:\x1b[0m \
             \x1b[1;31merror[embedded-parse-error]\x1b[0m "
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("\x1b[2m (language=html)\x1b[0m\n"),
        "{stdout}"
    );
    // The JSON report has no color.
    let output = run_check(
        &dir,
        &[
            "check",
            "broken.py",
            "--color",
            "always",
            "--format",
            "json",
        ],
    );
    assert!(!String::from_utf8(output.stdout).unwrap().contains('\x1b'));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_error_on_issues_returns_exit_code_one() {
    let dir = test_dir("exit-one");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "json"] = t"""[1,,2]"""
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--error-on-issues"]);
    assert_eq!(output.status.code(), Some(1));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_honors_toml_profile_metadata() {
    let dir = test_dir("toml-profile");
    let source_without_profile = r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "toml"] = t"""
value = {{ a = 1,
  b = 2 }}
"""
"#;
    write_file(&dir.join("ok.py"), source_without_profile);
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "toml", "profile:1.0"] = t"""
value = {{ a = 1,
  b = 2 }}
"""
"#,
    );

    let ok_output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let ok_stdout = String::from_utf8(ok_output.stdout).unwrap();
    let ok_json: serde_json::Value = serde_json::from_str(&ok_stdout).unwrap();
    assert_eq!(ok_output.status.code(), Some(0));
    assert_eq!(ok_json["summary"]["diagnostics"], 0);

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "toml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_raw_first_template_prefixes() {
    let dir = test_dir("raw-first-prefix");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = rt"<div><"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "html");
    assert_eq!(
        json["diagnostics"][0]["expected_type"],
        serde_json::Value::Null
    );
    assert_eq!(
        json["diagnostics"][0]["found_type"],
        serde_json::Value::Null
    );
    assert_eq!(
        json["diagnostics"][0]["schema_pointer"],
        serde_json::Value::Null
    );
    assert_eq!(
        json["diagnostics"][0]["source_of_truth"],
        serde_json::Value::Null
    );
    assert_eq!(
        json["diagnostics"][0]["suggested_edits"],
        serde_json::json!([])
    );

    let _ = fs::remove_dir_all(dir);
}

/// CSS and JavaScript have no backend: the message comes from the Tree-sitter tree, once
/// for each place the parser recovered, and names interpolations as written.
#[test]
fn check_reports_css_and_javascript_syntax_errors_from_the_tree() {
    let dir = test_dir("tree-sitter-syntax-errors");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

color = "red"
user_id = 1
name = "Ada"

missing_close: Annotated[Template, "css"] = t".card {{ color: {color}; margin: 0 auto"
missing_colon: Annotated[Template, "css"] = t".card {{ color {color}; }}"
missing_value: Annotated[Template, "css"] = t".card {{ color: ; }}"
missing_brace: Annotated[Template, "javascript"] = t"const user = {{ id: {user_id}, name: {name} ;"
missing_paren: Annotated[Template, "javascript"] = t"fetch(`/api/${{id}}`).then(r => r.json()"
missing_quote: Annotated[Template, "js"] = t"const label = 'it''s {name}"
missing_operand: Annotated[Template, "javascript"] = t"const ok = {user_id} ? true : ;"
long_error: Annotated[Template, "css"] = t"""
.card {{
  color {color};
  background: url(card.png) no-repeat;
}}
"""
"#,
    );

    let output = run_check(&dir, &["check", "broken.py"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout,
        "\
broken.py:8:53: error[embedded-parse-error] Unclosed '{'. (language=css)
broken.py:9:56: error[embedded-parse-error] Unexpected 'color {color};'. (language=css)
broken.py:10:62: error[embedded-parse-error] Expected integer value. (language=css)
broken.py:11:97: error[embedded-parse-error] Expected '}'. (language=javascript)
broken.py:12:80: error[embedded-parse-error] Unclosed '('. (language=javascript)
broken.py:13:64: error[embedded-parse-error] Unclosed \"'\". (language=javascript)
broken.py:14:85: error[embedded-parse-error] Expected identifier. (language=javascript)
broken.py:17:3: error[embedded-parse-error] Unexpected 'color {color}; background: url...'. (language=css)
1 files scanned, 8 templates scanned, 8 diagnostics, 0 failed files
"
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let ranges = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            [
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["start_column"].as_u64().unwrap(),
                diagnostic["end_line"].as_u64().unwrap(),
                diagnostic["end_column"].as_u64().unwrap(),
            ]
        })
        .collect::<Vec<_>>();
    // An unclosed bracket is the bracket as written, an unexpected text the ERROR node, and
    // an expected token the character where the parser inserted it.
    assert_eq!(
        ranges,
        [
            [8, 53, 8, 55],
            [9, 56, 9, 70],
            [10, 62, 10, 63],
            [11, 97, 11, 98],
            [12, 80, 12, 81],
            [13, 64, 13, 65],
            [14, 85, 14, 86],
            [17, 3, 18, 39],
        ]
    );

    let _ = fs::remove_dir_all(dir);
}
/// Pairing brackets walks every token of the template, and a chain such as `a + a + ...`
/// nests one node per operator, so the walk must not take a call frame per level.
#[test]
fn check_reports_an_unclosed_bracket_after_a_deeply_nested_expression() {
    let dir = test_dir("tree-sitter-deep-expression");
    write_file(
        &dir.join("deep.py"),
        &format!(
            "from typing import Annotated\nfrom string.templatelib import Template\n\n\
             js: Annotated[Template, \"javascript\"] = t\"const x = {}a; f(\"\n",
            "a + ".repeat(100_000)
        ),
    );

    let output = run_check(&dir, &["check", "deep.py"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(0), "{stdout}");
    assert_eq!(
        stdout,
        "deep.py:4:400057: error[embedded-parse-error] Unclosed '('. (language=javascript)\n\
         1 files scanned, 1 templates scanned, 1 diagnostics, 0 failed files\n"
    );
}

#[test]
fn check_reports_yaml_plain_scalars_with_whitespace_interpolation() {
    let dir = test_dir("yaml-plain-scalar");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

name = "api"
replicas = 3

template: Annotated[Template, "yaml"] = t"""
service:
  name: {name}
  replicas: fdsa fff fds{replicas}
"""
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["message"],
        "Quote YAML plain scalars that mix whitespace and interpolations."
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_json_schema_binding_inward_diagnostics() {
    let dir = test_dir("json-schema-binding");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated, NotRequired, TypedDict
from string.templatelib import Template
from json_tstring import Json

class Order(TypedDict):
    id: int
    name: str
    active: bool
    note: NotRequired[str]

payload: Annotated[Template, Json(schema=Order)] = t'{{"id": "abc", "nme": "Ada"}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["rule"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert!(rules.contains(&"template-schema-missing-key"));
    assert!(rules.contains(&"template-schema-unknown-key"));
    assert!(rules.contains(&"template-schema-type-shape"));
    let unknown = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["rule"] == "template-schema-unknown-key")
        .unwrap();
    assert_eq!(unknown["schema_pointer"], "/nme");
    assert_eq!(unknown["source_of_truth"], "Order");
    assert_eq!(unknown["suggested_edits"][0]["new_text"], "\"name\"");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_json_marker_metadata_enables_json_parse_diagnostics() {
    let dir = test_dir("json-marker-language");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated, TypedDict
from string.templatelib import Template
from json_tstring import Json

class Order(TypedDict):
    id: int

payload: Annotated[Template, Json(schema=Order)] = t'[1,,2]'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");
    assert_eq!(json["diagnostics"][0]["language"], "json");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_template_metadata_language_conflict() {
    let dir = test_dir("template-metadata-conflict");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from json_tstring import Json

payload: Annotated[Template, "yaml", Json] = t'{{"id": 1}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "template-metadata-conflict");
    assert_eq!(json["diagnostics"][0]["severity"], "error");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("marker language 'json'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_redundant_template_metadata_language() {
    let dir = test_dir("template-metadata-redundant");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from json_tstring import Json

payload: Annotated[Template, "json", Json] = t'{{"id": 1}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["rule"],
        "template-metadata-redundant-language"
    );
    assert_eq!(json["diagnostics"][0]["severity"], "warning");
    assert_eq!(json["diagnostics"][0]["suggested_edits"][0]["new_text"], "");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_multiple_template_metadata_markers() {
    let dir = test_dir("template-metadata-multiple-markers");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated, Final
from string.templatelib import Template
from json_tstring import Json

class YamlTemplate:
    tstring_language: Final = "yaml"

payload: Annotated[Template, Json, YamlTemplate] = t'{{"id": 1}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "template-metadata-conflict");
    assert_eq!(json["diagnostics"][0]["severity"], "error");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("at most one language marker")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_resolves_json_schema_binding_marker_alias() {
    let dir = test_dir("json-schema-marker-alias");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated, TypedDict
from string.templatelib import Template
from json_tstring import Json as JsonMarker

class Order(TypedDict):
    id: int

payload: Annotated[Template, JsonMarker(schema=Order)] = t'{{"id": "abc"}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "template-schema-type-shape");
    assert_eq!(json["diagnostics"][0]["language"], "json");
    assert_eq!(json["diagnostics"][0]["schema_pointer"], "/id");
    assert_eq!(json["diagnostics"][0]["source_of_truth"], "Order");
    assert_eq!(json["diagnostics"][0]["expected_type"], "integer");
    assert_eq!(json["diagnostics"][0]["found_type"], "string");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_json_generic_binding_and_unresolved_binding() {
    let dir = test_dir("json-generic-binding");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import TypedDict
from json_tstring import Json

class Order(TypedDict):
    id: int

ok: Json[Order] = t'{{"id": 1}}'
bad: Json[Order] = t'{{"id": "abc"}}'
missing: Json[MissingOrder] = t'{{"id": 1}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["rule"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 2);
    assert!(rules.contains(&"template-schema-type-shape"));
    assert!(rules.contains(&"binding-unresolved"));
    let shape = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| diagnostic["rule"] == "template-schema-type-shape")
        .unwrap();
    assert_eq!(shape["schema_pointer"], "/id");
    assert_eq!(shape["source_of_truth"], "Order");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_resolves_json_schema_binding_type_alias() {
    let dir = test_dir("json-schema-type-alias");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated, TypedDict
from string.templatelib import Template
from json_tstring import Json

class Order(TypedDict):
    id: int

type OrderPayload = Annotated[Template, Json(schema=Order)]

payload: OrderPayload = t'{{"id": "abc"}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "template-schema-type-shape");
    assert_eq!(json["diagnostics"][0]["language"], "json");
    assert_eq!(json["diagnostics"][0]["schema_pointer"], "/id");
    assert_eq!(json["diagnostics"][0]["source_of_truth"], "Order");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_ignores_non_module_json_schema_type_alias() {
    let dir = test_dir("json-schema-local-type-alias");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated, TypedDict
from string.templatelib import Template
from json_tstring import Json

class Order(TypedDict):
    id: int

def configure() -> None:
    type Payload = Annotated[Template, Json(schema=Order)]

payload: Payload = t'{{"id": "abc"}}'
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_resolves_json_schema_binding_across_imports() {
    let dir = test_dir("json-schema-import");
    write_file(
        &dir.join("models.py"),
        r#"from typing import TypedDict

class Order(TypedDict):
    id: int
    name: str
"#,
    );
    write_file(
        &dir.join("app.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from json_tstring import Json
from models import Order

payload: Annotated[Template, Json(schema=Order)] = t'{{"id": 1}}'
"#,
    );

    let output = run_check(&dir, &["check", "app.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["rule"],
        "template-schema-missing-key"
    );
    assert_eq!(json["diagnostics"][0]["source_of_truth"], "Order");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_dataclass_defaults_for_json_schema_requiredness() {
    let dir = test_dir("json-schema-dataclass");
    write_file(
        &dir.join("app.py"),
        r#"from dataclasses import dataclass
from json_tstring import Json

@dataclass
class Order:
    id: int
    note: str = ""

payload: Json[Order] = t'{{"note": "ok"}}'
"#,
    );

    let output = run_check(&dir, &["check", "app.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["rule"],
        "template-schema-missing-key"
    );
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("'id'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_suppresses_json_schema_missing_key_when_key_is_interpolated() {
    let dir = test_dir("json-schema-interpolated-key");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated, TypedDict
from string.templatelib import Template
from json_tstring import Json

class Order(TypedDict):
    id: int

payload: Annotated[Template, Json(schema=Order)] = t'{{{key}: 1}}'
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_yaml_plain_scalars_via_imported_function_annotation() {
    let dir = test_dir("yaml-imported-function");
    write_file(
        &dir.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_data(template: Annotated[Template, "yaml"]) -> object:
    return {"ok": True}
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_data as render_yaml_data

name = "api"
replicas = 3

yaml_template = t"""
service:
  name: {name}
  replicas: fdsa fff {replicas}
"""

render_yaml_data(yaml_template)
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["message"],
        "Quote YAML plain scalars that mix whitespace and interpolations."
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_yaml_plain_scalars_via_keyword_function_annotation() {
    let dir = test_dir("yaml-keyword-function");
    write_file(
        &dir.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_data(template: Annotated[Template, "yaml"]) -> object:
    return {"ok": True}
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_data as render_yaml_data

name = "api"
replicas = 3

yaml_template = t"""
service:
  name: {name}
  replicas: fdsa fff {replicas}
"""

render_yaml_data(template=yaml_template)
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["message"],
        "Quote YAML plain scalars that mix whitespace and interpolations."
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_sql_rules_are_silent_without_sql_config() {
    let dir = test_dir("psycopg-silent-without-config");
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template

user_id = 1
query: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id!r}"
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_sql_rules_run_for_inferred_execute_templates() {
    let dir = test_dir("psycopg-inferred-execute");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg

conn = psycopg.connect("dbname=app")
cur = conn.cursor()
cur.execute(t"SELECT * FROM users WHERE id = {user_id!r}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "sql-conversion-unsupported");
    assert_eq!(json["diagnostics"][0]["language"], "sql");

    let _ = fs::remove_dir_all(dir);
}

/// psycopg names imported in a function make its calls psycopg's there only.
#[test]
fn check_psycopg_imported_in_a_function_applies_in_its_scope() {
    let dir = test_dir("psycopg-scoped-imports");
    write_file(
        &dir.join("query.py"),
        r#"def render(user_id):
    from psycopg.sql import as_string
    return as_string(t"SELECT * FROM users WHERE id = {user_id!r}")


def render_aliased(user_id):
    from psycopg.sql import as_string as render
    from psycopg import sql
    render(t"SELECT * FROM users WHERE id = {user_id!r}")
    return sql.as_string(t"SELECT * FROM users WHERE id = {user_id!r}")


def run(user_id):
    from psycopg import connect
    import psycopg
    with connect() as conn, psycopg.connect() as other:
        conn.execute(t"SELECT * FROM users WHERE id = {user_id!r}")
        other.execute(t"SELECT * FROM users WHERE id = {user_id!r}")


def sibling(user_id):
    as_string(t"SELECT * FROM users WHERE id = {user_id!r}")
    with connect() as conn:
        conn.execute(t"SELECT * FROM users WHERE id = {user_id!r}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let lines = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["rule"], "sql-conversion-unsupported");
            assert_eq!(diagnostic["severity"], "error");
            diagnostic["start_line"].as_u64().unwrap()
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["templates_scanned"], 7);
    assert_eq!(lines, [3, 9, 10, 17, 18], "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

/// Connections and cursors are psycopg's by their annotation, by the call that makes
/// them, also awaited, and as a pool's connections, under `with` and `async with`.
#[test]
fn check_psycopg_receivers_by_annotation_await_and_pool() {
    let dir = test_dir("psycopg-receivers");
    write_file(
        &dir.join("query.py"),
        r#"from typing import Any, Optional

import psycopg
from psycopg import AsyncConnection, AsyncCursor, Connection, Cursor, ServerCursor
from psycopg_pool import AsyncConnectionPool, ConnectionPool

pool = ConnectionPool("dbname=app")
apool: AsyncConnectionPool | None = None


def annotated(conn: Connection[Any], cur: Cursor, named: ServerCursor, x):
    conn.execute(t"SELECT {x!r}")
    cur.execute(t"SELECT {x!r}")
    named.execute(t"SELECT {x!r}")


def optional(conn: Optional[psycopg.Connection] = None, x=None):
    conn.cursor().execute(t"SELECT {x!r}")


async def awaited(conn: "AsyncConnection", cur: AsyncCursor, x):
    await conn.execute(t"SELECT {x!r}")
    await cur.execute(t"SELECT {x!r}")
    made = await psycopg.AsyncConnection.connect("dbname=app")
    await made.execute(t"SELECT {x!r}")
    async with await AsyncConnection.connect("dbname=app") as aconn:
        async with aconn.cursor() as acur:
            await acur.execute(t"SELECT {x!r}")


async def pooled(x):
    with pool.connection() as conn, conn.cursor() as cur:
        cur.execute(t"SELECT {x!r}")
    async with apool.connection() as aconn:
        await aconn.execute(t"SELECT {x!r}")


def unknown(conn: "sqlite3.Connection", other, x):
    conn.execute(t"SELECT {x!r}")
    other.execute(t"SELECT {x!r}")
    with psycopg.connect(cursor_factory=make_factory()) as made:
        made.execute(t"SELECT {x!r}")
    annotated: Connection = psycopg.connect()
    annotated = other
    annotated.execute(t"SELECT {x!r}")


def loosely_annotated(x):
    conn: Any = psycopg.connect()
    conn.execute(t"SELECT {x!r}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let lines = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["rule"], "sql-conversion-unsupported");
            diagnostic["start_line"].as_u64().unwrap()
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        lines,
        [12, 13, 14, 18, 22, 23, 25, 28, 33, 35, 50],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reads_long_chains_of_names_in_bounded_time() {
    let dir = test_dir("sqlalchemy-name-chain");
    let mut source = String::from("from sqlalchemy import tstring\n\nflag = True\na0 = 1\n");
    for level in 1..=40 {
        let previous = level - 1;
        source.push_str(&format!(
            "a{level} = a{previous} if flag else a{previous}\n"
        ));
    }
    source.push_str("tstring(t\"SELECT * FROM users WHERE id = {a40}\")\n");
    write_file(&dir.join("query.py"), &source);

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0, "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

/// A `ClientCursor` writes values into the SQL as literals and runs it, as a connection
/// or pool whose `cursor_factory` is one does, so values may stand where PostgreSQL takes
/// a constant and the query may hold more than one statement, while a placeholder its
/// text writes still reaches PostgreSQL.
#[test]
fn check_psycopg_client_cursor_writes_values_as_literals() {
    let dir = test_dir("psycopg-client-cursor");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import ClientCursor, Cursor
from psycopg_pool import ConnectionPool

pool: ConnectionPool = ConnectionPool("", kwargs={"autocommit": True, "cursor_factory": ClientCursor})


def client(cur: ClientCursor, ms: int):
    cur.execute(t"SET statement_timeout = {ms}")
    cur.execute(t"SELECT 1; SELECT {ms}")
    cur.execute(t"SELECT * FROM users WHERE id = $1")
    ClientCursor(psycopg.connect()).execute(t"SET statement_timeout = {ms}")
    with psycopg.connect(cursor_factory=psycopg.ClientCursor) as conn:
        conn.execute(t"SET statement_timeout = {ms}")
    with pool.connection() as conn:
        conn.cursor().execute(t"SELECT 1; SELECT {ms}")


def server(cur: Cursor, ms: int):
    cur.execute(t"SET statement_timeout = {ms}")
    cur.execute(t"SELECT 1; SELECT {ms}")
    with psycopg.connect(cursor_factory=Cursor) as conn:
        conn.execute(t"SET statement_timeout = {ms}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        diagnostics,
        [
            (11, "sql-static-placeholder"),
            (20, "sql-parameter-not-allowed"),
            (21, "sql-multi-statement"),
            (23, "sql-parameter-not-allowed"),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

/// A connection's cursors are its `cursor_factory` class, `Cursor` when it is `None`, so
/// one whose factory t-linter does not know is no receiver, whatever its annotation says;
/// a cursor with a name is a `ServerCursor`, which binds server-side.
#[test]
fn check_psycopg_cursor_factories_and_named_cursors() {
    let dir = test_dir("psycopg-cursor-factories");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import ClientCursor, Connection
from psycopg_pool import ConnectionPool

from app import CustomCursor, make


def factories(ms: int, name: str):
    custom: Connection = psycopg.connect(cursor_factory=CustomCursor)
    custom.execute(t"SET statement_timeout = {ms!r}")
    pool: ConnectionPool = ConnectionPool("", kwargs={"cursor_factory": CustomCursor})
    with pool.connection() as conn:
        conn.execute(t"SET statement_timeout = {ms!r}")
    made: Connection = make()
    made.execute(t"SET statement_timeout = {ms!r}")
    default = psycopg.connect(cursor_factory=None)
    default.execute(t"SET statement_timeout = {ms!r}")
    with ConnectionPool("", kwargs={"cursor_factory": None}).connection() as conn:
        conn.execute(t"SET statement_timeout = {ms!r}")
    client = psycopg.connect(cursor_factory=ClientCursor)
    client.cursor().execute(t"SET statement_timeout = {ms!r}")
    client.cursor("").execute(t"SET statement_timeout = {ms!r}")
    client.cursor("report").execute(t"SET statement_timeout = {ms!r}")
    client.cursor(name="report").execute(t"SET statement_timeout = {ms!r}")
    client.cursor(name).execute(t"SET statement_timeout = {ms!r}")
    default.cursor(name).execute(t"SET statement_timeout = {ms!r}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    // Each template reports its conversion where it is psycopg's, and its parameter where
    // psycopg binds it server-side.
    let mut lines = BTreeMap::<u64, Vec<&str>>::new();
    for diagnostic in json["diagnostics"].as_array().unwrap() {
        lines
            .entry(diagnostic["start_line"].as_u64().unwrap())
            .or_default()
            .push(diagnostic["rule"].as_str().unwrap());
    }
    let server = vec!["sql-conversion-unsupported", "sql-parameter-not-allowed"];
    let client = vec!["sql-conversion-unsupported"];

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        lines,
        BTreeMap::from([
            (15, server.clone()),
            (17, server.clone()),
            (19, server.clone()),
            (21, client.clone()),
            (22, client),
            (23, server.clone()),
            (24, server.clone()),
            (26, server),
        ]),
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_fix_applies_suggested_edits_and_reports_remaining_diagnostics() {
    let dir = test_dir("check-fix");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"psycopg\"\n",
    );
    let path = dir.join("query.py");
    write_file(
        &path,
        r#"from typing import Annotated
from string.templatelib import Template

user_id = 1
query: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id!r}"
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--fix", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let fixed = fs::read_to_string(&path).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert!(fixed.contains("{user_id}"));
    assert!(!fixed.contains("{user_id!r}"));
    assert!(stderr.contains("Fixed 1 issues in 1 files"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_diff_prints_unified_diff_without_writing() {
    let dir = test_dir("check-diff");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"psycopg\"\n",
    );
    let path = dir.join("query.py");
    let source = r#"from typing import Annotated
from string.templatelib import Template

user_id = 1
query: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id!r}"
"#;
    write_file(&path, source);

    let output = run_check(&dir, &["check", "query.py", "--diff"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let current = fs::read_to_string(&path).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(current, source);
    assert!(stdout.contains("--- a/query.py"));
    assert!(stdout.contains("+++ b/query.py"));
    assert!(stdout.contains("-query: Annotated"));
    assert!(stdout.contains("+query: Annotated"));
    assert!(stdout.contains("{user_id!r}"));
    assert!(stdout.contains("{user_id}"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_fix_and_diff_are_mutually_exclusive() {
    let dir = test_dir("check-fix-diff-conflict");
    write_file(&dir.join("query.py"), "print('hello')\n");

    let output = run_check(&dir, &["check", "query.py", "--fix", "--diff"]);
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr.contains("cannot be used with"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_fix_skips_suppressed_diagnostics() {
    let dir = test_dir("check-fix-suppressed");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"psycopg\"\n",
    );
    let path = dir.join("query.py");
    let source = r#"from typing import Annotated
from string.templatelib import Template

user_id = 1
query: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id!r}"  # t-linter: ignore[sql-conversion-unsupported]
"#;
    write_file(&path, source);

    let output = run_check(&dir, &["check", "query.py", "--fix", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let current = fs::read_to_string(&path).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(current, source);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_sql_static_rules_report_expected_diagnostics() {
    let dir = test_dir("psycopg-static-rules");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"psycopg\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from psycopg import sql

user_id = 1
ids = [1, 2]

conversion: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id!r}"
unknown_spec: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id:x}"
identifier: Annotated[Template, "sql"] = t"SELECT * FROM {sql.Identifier('users')}"
dict_param: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE data = { {'a': 1} }"
tuple_param: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {(1, 2)}"
in_clause: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id IN ({ids})"
multi_statement: Annotated[Template, "sql"] = t"SELECT {user_id}; SELECT 2"
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["rule"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert!(rules.contains(&"sql-conversion-unsupported"));
    assert!(rules.contains(&"sql-format-spec-unknown"));
    assert!(rules.contains(&"sql-composable-spec-mismatch"));
    assert!(rules.contains(&"sql-dict-needs-json-wrapper"));
    assert!(rules.contains(&"sql-tuple-parameter"));
    assert!(rules.contains(&"sql-in-clause"));
    assert!(rules.contains(&"sql-multi-statement"));
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["severity"] == "warning" && diagnostic["rule"] == "sql-in-clause"
            })
    );
    assert!(
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| {
                diagnostic["rule"] == "sql-conversion-unsupported"
                    && !diagnostic["suggested_edits"].as_array().unwrap().is_empty()
            })
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_fix_applies_psycopg_edits_only_to_code_that_always_fails() {
    let dir = test_dir("psycopg-fix");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"psycopg\"\n",
    );
    let path = dir.join("query.py");
    let unchanged = r#"in_scalar: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id IN ({user_id}) AND active"
not_in: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id NOT IN ({user_id})"
tuple_param: Annotated[Template, "sql"] = t"INSERT INTO places (location) VALUES ({(1, 2)})"
tuple_grouped: Annotated[Template, "sql"] = t"INSERT INTO places (location) VALUES ({((1, 2))})"
in_value: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id IN {ids} AND active"
in_value_at_end: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id IN {ids}"
position: Annotated[Template, "sql"] = t"SELECT position('a' IN {name})"
position_parenthesized: Annotated[Template, "sql"] = t"SELECT position('a' IN ({name}))"
set_param: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = ANY({ {1, 2} })"
"#;
    let header = r#"from typing import Annotated
from string.templatelib import Template
import psycopg as pg

user_id = 1
ids = [1, 2]
name = "users"

"#;
    write_file(
        &path,
        &format!(
            "{header}{}{unchanged}",
            r#"conversion: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id!r}"
dict_param: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE data = { {'a': 1} }"
"#
        ),
    );

    let output = run_check(&dir, &["check", "query.py", "--fix", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
                diagnostic["suggested_edits"].as_array().unwrap().len(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!(
            "{header}{}{unchanged}",
            r#"conversion: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {user_id}"
dict_param: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE data = { pg.types.json.Json({'a': 1}) }"
"#
        )
    );
    assert_eq!(
        diagnostics,
        [
            (11, "sql-in-clause", "warning", 0),
            (12, "sql-in-clause", "warning", 0),
            (13, "sql-tuple-parameter", "warning", 0),
            (14, "sql-tuple-parameter", "warning", 0),
            (15, "embedded-parse-error", "error", 0),
            (16, "embedded-parse-error", "error", 0),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_json_fix_writes_the_name_the_module_imports() {
    let dir = test_dir("psycopg-json-fix-names");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"psycopg\"\n",
    );
    let cases = [
        (
            "from psycopg.types.json import Json as J",
            Some("J({'a': 1})"),
        ),
        (
            "import psycopg.types.json",
            Some("psycopg.types.json.Json({'a': 1})"),
        ),
        (
            "from psycopg.types import json",
            Some("json.Json({'a': 1})"),
        ),
        ("from psycopg import sql", None),
        ("import json", None),
    ];
    for (index, (import, _)) in cases.iter().enumerate() {
        write_file(
            &dir.join(format!("query{index}.py")),
            &r#"IMPORT
from typing import Annotated
from string.templatelib import Template

query: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE data = { {'a': 1} }"
"#
            .replace("IMPORT", import),
        );
    }

    for (index, (import, expected)) in cases.iter().enumerate() {
        let file = format!("query{index}.py");
        let output = run_check(&dir, &["check", &file, "--format", "json"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

        assert_eq!(json["summary"]["diagnostics"], 1, "{import}: {stdout}");
        assert_eq!(
            json["diagnostics"][0]["rule"],
            "sql-dict-needs-json-wrapper"
        );
        let edits = json["diagnostics"][0]["suggested_edits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|edit| edit["new_text"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            edits,
            expected.iter().copied().collect::<Vec<_>>(),
            "{import}"
        );
    }

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_identifier_literal_and_fragment_slots_parse_as_sql() {
    let dir = test_dir("psycopg-sql-slots");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg

conn = psycopg.connect("dbname=app")
conn.execute(t"SELECT * FROM {table:i} WHERE id = 1")
conn.execute(t"SELECT * FROM users WHERE active {extra:q} ORDER BY id")
conn.execute(t"CREATE TABLE items (name varchar({length:l}))")
conn.execute(t"COMMENT ON TABLE items IS {note:l}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["templates_scanned"], 4);
    assert_eq!(json["summary"]["diagnostics"], 0, "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_value_slot_in_table_position_reports_the_interpolation() {
    let dir = test_dir("psycopg-sql-value-as-table");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg

conn = psycopg.connect("dbname=app")
conn.execute(t"SELECT * FROM {table} WHERE id = 1")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let line = r#"conn.execute(t"SELECT * FROM {table} WHERE id = 1")"#;
    let column = line.find("{table}").unwrap() + 1;

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1, "{stdout}");
    let diagnostic = &json["diagnostics"][0];
    assert_eq!(diagnostic["rule"], "embedded-parse-error");
    assert_eq!(diagnostic["language"], "sql");
    assert_eq!(
        diagnostic["message"],
        "Expected: identifier, found: {table}, which is passed as a value"
    );
    assert_eq!(diagnostic["start_line"], 4);
    assert_eq!(diagnostic["start_column"], column);
    assert_eq!(diagnostic["end_line"], 4);
    assert_eq!(diagnostic["end_column"], column + "{table}".len());

    let _ = fs::remove_dir_all(dir);
}

/// psycopg sends a query without bound parameters with the simple query protocol, which
/// runs every statement; PostgreSQL rejects more than one with bound parameters.
#[test]
fn check_psycopg_interpolations_in_quotes_follow_what_psycopg_writes() {
    let dir = test_dir("psycopg-in-quotes");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"psycopg\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template

name = "a"

value: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE name LIKE '%{name}%'"
text: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE name = E'\\t{name:t}'"
name_value: Annotated[Template, "sql"] = t'SELECT * FROM "{name}"'
body: Annotated[Template, "sql"] = t"CREATE FUNCTION f() RETURNS text AS $$ SELECT {name} $$ LANGUAGE sql"
comment: Annotated[Template, "sql"] = t"SELECT * FROM users -- {name}\n"
literal: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE name LIKE '%{name:l}%'"
identifier: Annotated[Template, "sql"] = t'SELECT * FROM "{name:i}"'
regclass: Annotated[Template, "sql"] = t"SELECT '{name:i}'::regclass"
literal_body: Annotated[Template, "sql"] = t"CREATE FUNCTION f() RETURNS text AS $$ SELECT {name:l} $$ LANGUAGE sql"
literal_name: Annotated[Template, "sql"] = t'SELECT 1 AS "{name:l}"'
literal_comment: Annotated[Template, "sql"] = t"SELECT 1 -- {name:l}\n"
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
                diagnostic["message"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics
            .iter()
            .map(|(line, rule, severity, _)| (*line, *rule, *severity))
            .collect::<Vec<_>>(),
        [
            (6, "sql-interpolation-in-quotes", "error"),
            (7, "sql-interpolation-in-quotes", "error"),
            (8, "sql-interpolation-in-quotes", "error"),
            (9, "sql-interpolation-in-quotes", "error"),
            (10, "sql-interpolation-in-quotes", "warning"),
            (11, "sql-interpolation-in-quotes", "warning"),
            (12, "sql-interpolation-in-quotes", "error"),
        ],
        "{stdout}"
    );
    assert!(diagnostics[0].3.contains("inside a string literal"));
    assert!(diagnostics[2].3.contains("use ':i' without the quotes"));
    assert!(
        diagnostics[3]
            .3
            .contains("use ':l' to write the value into it")
    );
    assert!(diagnostics[4].3.contains("remove it from the comment"));
    assert!(diagnostics[5].3.contains("which end the string literal"));
    assert!(diagnostics[6].3.contains("which end the quoted identifier"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sql_placeholders_in_static_text_are_reported_where_only_interpolations_bind() {
    let dir = test_dir("sql-static-placeholders");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"sqlite\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import sql
from sqlalchemy import tstring

uid = 1
conn = psycopg.connect("")
conn.execute(t"SELECT * FROM users WHERE id = :uid")
conn.execute(t"SELECT * FROM users WHERE id = $1 AND name = {uid}")
conn.execute(t"SELECT data::jsonb ? 'a' FROM users WHERE note = ':x' -- $1\n")
sql.as_string(t"SELECT * FROM users WHERE id = $1")
tstring(t"SELECT * FROM users WHERE id = :uid")
tstring(t"SELECT * FROM users WHERE id = ? AND name = {uid}")
tstring(t"SELECT * FROM users WHERE name = ':uid' AND id = {uid}")
tstring(t"SELECT * FROM users WHERE id = @uid")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["start_column"].as_u64().unwrap(),
                diagnostic["end_column"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (7, 47, 51, "sql-static-placeholder", "error"),
            (8, 47, 49, "sql-static-placeholder", "error"),
            (11, 42, 46, "sql-static-placeholder", "error"),
            (12, 42, 43, "sql-static-placeholder", "error"),
            (14, 42, 46, "sql-static-placeholder", "error"),
        ],
        "{stdout}"
    );
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("psycopg sends ':uid' as written")
    );
    assert!(
        json["diagnostics"][2]["message"]
            .as_str()
            .unwrap()
            .starts_with("SQLAlchemy sends ':uid' as written")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sql_interpolations_glued_to_a_name_are_reported() {
    let dir = test_dir("sql-glued-names");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"sqlite\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import sql
from sqlalchemy import literal_column, tstring

day = "20261217"
conn = psycopg.connect("")
conn.execute(t"SELECT * FROM logs_{day}")
sql.as_string(t"SELECT * FROM logs_{day}")
conn.execute(t"SELECT * FROM {day:i}_archive")
conn.execute(t"SELECT * FROM logs_{day:q}")
conn.execute(t"SELECT * FROM app.{day:i}")
tstring(t"SELECT * FROM logs_{day}")
tstring(t"SELECT * FROM logs_{literal_column(day)}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (7, "sql-interpolation-in-name", "error"),
            (8, "sql-interpolation-in-name", "warning"),
            (9, "sql-interpolation-in-name", "warning"),
            (12, "sql-interpolation-in-name", "error"),
        ],
        "{stdout}"
    );
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("reads as part of the name it is glued to")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_parameters_where_postgresql_takes_a_constant_are_reported() {
    let dir = test_dir("psycopg-constant-positions");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import sql

ms, tenant, name, pw, days, d = 5000, "t", "app", "pw", 7, "2024-01-01"
conn = psycopg.connect("")
conn.execute(t"SET statement_timeout = {ms}")
conn.execute(t"SET LOCAL app.tenant_id = {tenant}")
conn.execute(t"CREATE ROLE {name:i} LOGIN PASSWORD {pw}")
conn.execute(t"SELECT * FROM t WHERE ts > CURRENT_DATE - INTERVAL {days} DAY")
conn.execute(t"SELECT * FROM t WHERE d = DATE {d}")
conn.execute(t"SET statement_timeout = {ms:l}")
conn.execute(t"SELECT * FROM t WHERE ts > CURRENT_DATE - {days} * INTERVAL '1 day'")
conn.execute(t"EXPLAIN SELECT * FROM t WHERE d = {d}")
sql.as_string(t"SET statement_timeout = {ms}")
conn.execute(t"EXECUTE p({ms})")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["start_column"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (6, 41, "sql-parameter-not-allowed", "error"),
            (7, 43, "sql-parameter-not-allowed", "error"),
            (8, 53, "sql-parameter-not-allowed", "error"),
            (9, 68, "sql-parameter-not-allowed", "error"),
            (10, 48, "sql-parameter-not-allowed", "error"),
        ],
        "{stdout}"
    );
    let message = |at: usize| json["diagnostics"][at]["message"].as_str().unwrap();
    assert!(message(0).contains("write the value into the SQL with ':l'"));
    assert!(message(3).contains("{x} * INTERVAL '1 day'"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_multi_statement_is_an_error_only_with_bound_parameters() {
    let dir = test_dir("psycopg-sql-multi-statement");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import sql

conn = psycopg.connect("dbname=app")
conn.execute(t"INSERT INTO a VALUES ({x}); INSERT INTO a VALUES ({y})")
conn.execute(t"SELECT 1; SELECT 2")
conn.execute(t"CREATE TABLE {name:i} (id int); CREATE INDEX ON {name:i} (id) WHERE id > {n:l}")
conn.execute(t"-- one statement\nSELECT {x};")
sql.as_string(t"INSERT INTO a VALUES ({x}); INSERT INTO a VALUES ({y})")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1, "{stdout}");
    assert_eq!(json["diagnostics"][0]["rule"], "sql-multi-statement");
    assert_eq!(json["diagnostics"][0]["severity"], "error");
    assert_eq!(json["diagnostics"][0]["start_line"], 5);

    let _ = fs::remove_dir_all(dir);
}

/// `sql.as_string()` and `sql.as_bytes()` write values into the SQL as literals, while
/// `execute()` sends them as bound parameters.
#[test]
fn check_psycopg_as_string_parses_values_as_literals() {
    let dir = test_dir("psycopg-sql-as-string");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import sql
from psycopg.sql import as_bytes as render

conn = psycopg.connect("dbname=app")
sql.as_string(t"CREATE TABLE users (name varchar({n}))")
render(t"COMMENT ON TABLE users IS {note:t}")
sql.as_string(t"CREATE TABLE users ({column} int)")
conn.execute(t"CREATE TABLE users (name varchar({n}))")
sql.as_string(t"SELECT * FROM users WHERE name LIKE '%{name}%'")
sql.as_string(t"CREATE FUNCTION f() RETURNS text AS $$ SELECT {name} $$ LANGUAGE sql")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["message"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (
                8,
                "embedded-parse-error",
                "Expected: column name or constraint definition, found: {column}, which is passed as a literal"
            ),
            (
                9,
                "embedded-parse-error",
                "Expected: literal int, found: {n}, which is passed as a value"
            ),
            (
                10,
                "sql-interpolation-in-quotes",
                "psycopg writes a str as a literal in single quotes, which end the string literal; join the parts with ||"
            ),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

/// psycopg writes a str literal as a string in single quotes, which PostgreSQL takes as
/// an enum label or `LANGUAGE` name but never as an object name.
#[test]
fn check_psycopg_literal_in_an_object_name_position_reports_the_interpolation() {
    let dir = test_dir("psycopg-sql-literal-as-name");
    let lines = [
        r#"sql.as_string(t"DROP TABLE {table}")"#,
        r#"conn.execute(t"SELECT * FROM {table:l} WHERE id = 1")"#,
        r#"conn.execute(t"INSERT INTO 'users' (id) VALUES ({uid})")"#,
        r#"conn.execute(t"DROP TABLE {table:i}")"#,
        r#"sql.as_string(t"ALTER TYPE mood ADD VALUE {label}")"#,
        r#"conn.execute(t"CREATE TYPE mood AS ENUM ({sad:l}, 'ok')")"#,
    ];
    write_file(
        &dir.join("query.py"),
        &format!(
            "import psycopg\nfrom psycopg import sql\n\nconn = psycopg.connect(\"dbname=app\")\n{}\n",
            lines.join("\n")
        ),
    );
    let column =
        |line: usize, text: &str| u64::try_from(lines[line].find(text).unwrap() + 1).unwrap();

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["start_column"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["message"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (
                5,
                column(0, "{table}"),
                "embedded-parse-error",
                "Expected: identifier, found: {table}, which is passed as a literal"
            ),
            (
                6,
                column(1, "{table:l}"),
                "embedded-parse-error",
                "Expected: identifier, found: {table:l}, which is passed as a literal"
            ),
            (
                7,
                column(2, "'users'"),
                "embedded-parse-error",
                "Expected: identifier, found: 'users'"
            ),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_psycopg_do_blocks_parse_as_statements() {
    let dir = test_dir("psycopg-sql-do");
    write_file(
        &dir.join("query.py"),
        r#"import psycopg
from psycopg import sql

conn = psycopg.connect("dbname=app")
conn.execute(t"DO $$ BEGIN RAISE NOTICE 'hi'; END $$")
conn.execute(t"DO LANGUAGE plpgsql $$ BEGIN PERFORM {n}; END $$")
sql.as_string(t"DO $$ BEGIN PERFORM {n}; END $$ LANGUAGE plpgsql")
sql.as_string(t"DO {code}")
conn.execute(t"DO $$ BEGIN NULL; END $$; SELECT {n}")
conn.execute(t"DO $$ BEGIN NULL; END $$ SELECT 1")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (6, "sql-interpolation-in-quotes", "error"),
            (9, "sql-multi-statement", "error"),
            (10, "embedded-parse-error", "error"),
        ],
        "{stdout}"
    );
    assert_eq!(
        json["diagnostics"][2]["message"],
        "Expected: end of statement, found: SELECT"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_postgresql_sql_that_sqlparser_rejects_is_judged_by_postgresql_grammar() {
    let dir = test_dir("postgresql-grammar");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"postgresql\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template
import psycopg

conn = psycopg.connect("dbname=app")
conn.execute(t"CREATE DATABASE {name:i} OWNER {owner:i} TEMPLATE template0")
conn.execute(t"DROP DATABASE IF EXISTS {name:i} WITH (FORCE)")
conn.execute(t"CREATE USER {name:i} WITH PASSWORD {pw:l}")
conn.execute(t"COMMENT ON FUNCTION normalize_phone(text) IS {note:l}")
reindex: Annotated[Template, "sql"] = t"REINDEX INDEX {index}"
conn.execute(t"CREATE USER {name:i} WITH PASSWORD {pw}")
conn.execute(t"CREATE DATABSE {name:i} OWNER {owner:i}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    // PostgreSQL takes a password only as a string, which psycopg does not send a value as.
    assert_eq!(
        diagnostics,
        [(11, "embedded-parse-error"), (12, "embedded-parse-error")],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sql_dialect_config_selects_the_parser_dialect() {
    let cases = [
        // (pyproject [tool.t-linter.sql] body, template, parse errors)
        ("", "SELECT `id` FROM `users` WHERE id = {user_id}", 0),
        (
            "dialect = \"postgresql\"\n",
            "SELECT `id` FROM `users` WHERE id = {user_id}",
            1,
        ),
        (
            "dialect = \"postgresql\"\n",
            "SELECT data::jsonb ->> 'name' FROM users WHERE id = {user_id}",
            0,
        ),
        ("", "SELECT a DIV 2 FROM t FORCE INDEX (i)", 1),
        (
            "dialect = \"mysql\"\n",
            "SELECT a DIV 2 FROM t FORCE INDEX (i)",
            0,
        ),
        ("", "SELECT TOP 5 [id] FROM [users]", 1),
        ("dialect = \"mssql\"\n", "SELECT TOP 5 [id] FROM [users]", 0),
        ("dialect = \"MSSQL\"\n", "SELECT TOP 5 [id] FROM [users]", 0),
    ];

    for (config, template, parse_errors) in cases {
        let dir = test_dir("sql-dialect");
        write_file(
            &dir.join("pyproject.toml"),
            &format!("[tool.t-linter.sql]\n{config}"),
        );
        write_file(
            &dir.join("query.py"),
            &format!(
                r#"from typing import Annotated
from string.templatelib import Template

user_id = 1
query: Annotated[Template, "sql"] = t"{template}"
"#
            ),
        );

        let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

        assert_eq!(output.status.code(), Some(0), "{config}{template}");
        assert_eq!(
            json["summary"]["diagnostics"], parse_errors,
            "{config}{template}\n{stdout}"
        );
        if parse_errors > 0 {
            assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");
        }

        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn check_psycopg_templates_parse_as_postgresql_whatever_the_dialect_config() {
    let dir = test_dir("psycopg-sql-dialect");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"mysql\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"import psycopg

conn = psycopg.connect("dbname=app")
conn.execute(t"SELECT `id` FROM users WHERE id = {user_id}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1, "{stdout}");
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_invalid_sql_dialect_config() {
    let dir = test_dir("sql-dialect-invalid");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"postgre\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template

query: Annotated[Template, "sql"] = t"SELECT 1"
"#,
    );

    let output = run_check(&dir, &["check", "query.py"]);
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(stderr.contains("Failed to parse"), "{stderr}");
    assert!(stderr.contains("pyproject.toml"), "{stderr}");

    let _ = fs::remove_dir_all(dir);
}

/// What `check` reports for `query.py` with `[tool.t-linter.sql]` set to `sql_config`, as
/// (line, rule, severity, message).
fn sql_dialect_findings(
    name: &str,
    sql_config: &str,
    source: &str,
) -> Vec<(u64, String, String, String)> {
    let dir = test_dir(name);
    write_file(
        &dir.join("pyproject.toml"),
        &format!("[tool.t-linter.sql]\n{sql_config}"),
    );
    write_file(&dir.join("query.py"), source);
    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let _ = fs::remove_dir_all(dir);
    json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap().to_string(),
                diagnostic["severity"].as_str().unwrap().to_string(),
                diagnostic["message"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn finding(line: u64, rule: &str, severity: &str, message: &str) -> (u64, String, String, String) {
    (
        line,
        rule.to_string(),
        severity.to_string(),
        message.to_string(),
    )
}

const SQL_MARKER_CLASS: &str = r#"from typing import Annotated, Final
from string.templatelib import Template

from sqlalchemy import tstring


class Sql:
    tstring_language: Final = "sql"

    def __init__(self, dialect: str | tuple[str, ...] = "generic") -> None:
        self.dialect = dialect

"#;

/// `PRAGMA` parses in SQLite only, `DIV` in MySQL only and `TOP` with brackets in SQLite
/// and SQL Server, which the marker, the branch or the config select.
const NOT_POSTGRESQL: &str = "Expected: a concrete value, found: WAL";
const NOT_MYSQL_DIV: &str = "Unsupported operator: DIV";

#[test]
fn check_sql_marker_names_the_dialects_of_its_templates() {
    let source = format!(
        r#"{SQL_MARKER_CLASS}
type SqliteQuery = Annotated[Template, Sql(dialect="sqlite")]


def run_mssql(query: Annotated[Template, Sql(dialect="mssql")]) -> None: ...
def run_both(query: Annotated[Template, Sql(dialect=("postgresql", "sqlite"))]) -> None: ...
def run_listed(query: Annotated[Template, Sql(dialect=["mysql", "sqlite"])]) -> None: ...
def run_default(query: Annotated[Template, Sql()]) -> None: ...


pragma: SqliteQuery = t"PRAGMA journal_mode=WAL"
run_mssql(t"SELECT TOP 5 [id] FROM [users]")
run_both(t"PRAGMA journal_mode=WAL")
run_both(t"SELEC 1")
run_listed(t"SELECT a DIV 2 FROM t FORCE INDEX (i)")
run_default(t"SELECT TOP 5 [id] FROM [users]")
"#
    );

    // `Sql()` names no dialect, so the configured one applies.
    assert_eq!(
        sql_dialect_findings("sql-marker-dialects", "dialect = \"mssql\"\n", &source),
        [
            finding(
                25,
                "embedded-parse-error",
                "error",
                &format!("PostgreSQL: {NOT_POSTGRESQL}")
            ),
            finding(
                26,
                "embedded-parse-error",
                "error",
                "Expected: an SQL statement, found: SELEC"
            ),
            finding(
                27,
                "embedded-parse-error",
                "error",
                &format!("SQLite: {NOT_MYSQL_DIV}")
            ),
        ]
    );
}

#[test]
fn check_reports_unknown_sql_marker_dialects_at_the_marker() {
    let source = format!(
        r#"{SQL_MARKER_CLASS}
def run(query: Annotated[Template, Sql(dialect=("sqlite", "postgre"))]) -> None: ...
def run_unknown(query: Annotated[Template, Sql(dialect="mysqll")]) -> None: ...


run(t"PRAGMA journal_mode=WAL")
run_unknown(t"PRAGMA journal_mode=WAL")
"#
    );
    let dir = test_dir("sql-marker-unknown-dialect");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"postgresql\"\n",
    );
    write_file(&dir.join("query.py"), &source);

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"].as_array().unwrap();

    // The known name still applies; a marker that names no known dialect leaves the
    // template to the config.
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(diagnostics.len(), 3, "{stdout}");
    for (diagnostic, (line, column, end_column, name)) in diagnostics
        .iter()
        .zip([(14, 36, 70, "postgre"), (15, 44, 65, "mysqll")])
    {
        assert_eq!(diagnostic["rule"], "template-metadata-unknown-dialect");
        assert_eq!(diagnostic["severity"], "error");
        assert_eq!(diagnostic["start_line"], line);
        assert_eq!(diagnostic["start_column"], column);
        assert_eq!(diagnostic["end_column"], end_column);
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .starts_with(&format!("Unsupported SQL dialect \"{name}\".")),
            "{stdout}"
        );
    }
    assert_eq!(diagnostics[2]["rule"], "embedded-parse-error");
    assert_eq!(diagnostics[2]["start_line"], 19);
    assert_eq!(diagnostics[2]["message"], NOT_POSTGRESQL);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sql_dialect_name_branches_select_the_dialect() {
    let source = r#"from typing import Annotated
from string.templatelib import Template

from sqlalchemy import tstring


def narrowed(conn, op, session):
    if conn.dialect.name == "sqlite":
        tstring(t"PRAGMA journal_mode=WAL")
    if "sqlite" == conn.dialect.name:
        tstring(t"PRAGMA journal_mode=WAL")
    if conn.dialect.name == "postgresql":
        pass
    elif conn.dialect.name == "sqlite":
        tstring(t"PRAGMA journal_mode=WAL")
    if op.get_bind().dialect.name != "sqlite":
        pass
    else:
        tstring(t"PRAGMA journal_mode=WAL")
    if conn.dialect.name == "mariadb":
        tstring(t"SELECT a DIV 2 FROM t FORCE INDEX (i)")
    if conn.dialect.name == "sqlite" and session is not None:
        query: Annotated[Template, "sql"] = t"PRAGMA journal_mode=WAL"
    stmt = tstring(t"PRAGMA journal_mode=WAL") if session.bind.dialect.name == "sqlite" else None
    if conn.dialect.name != "sqlite":
        pass
    elif session is None:
        tstring(t"PRAGMA journal_mode=WAL")
    if not conn.dialect.name != "sqlite":
        tstring(t"PRAGMA journal_mode=WAL")
    for table in ("users", "orders"):
        if conn.dialect.name != "sqlite":
            continue
        tstring(t"PRAGMA journal_mode=WAL")
    if conn.dialect.name != "sqlite":
        # Nothing to do elsewhere.
        return
    with conn.begin():
        tstring(t"PRAGMA journal_mode=WAL")


def not_narrowed(conn):
    if conn.dialect.name != "sqlite":
        pass
    tstring(t"PRAGMA journal_mode=WAL")
    if conn.dialect.name == "sqlite":

        def later():
            tstring(t"PRAGMA journal_mode=WAL")

    if conn.dialect.name == "cockroachdb":
        tstring(t"PRAGMA journal_mode=WAL")
    name = conn.dialect.name
    if name == "sqlite":
        tstring(t"PRAGMA journal_mode=WAL")
    if conn.dialect.name == "sqlite":
        pass
    else:
        tstring(t"PRAGMA journal_mode=WAL")


def guard_with_else(conn):
    if conn.dialect.name != "sqlite":
        return
    else:
        pass
    tstring(t"PRAGMA journal_mode=WAL")


def or_guard(conn, session):
    if conn.dialect.name == "sqlite" or session is None:
        tstring(t"PRAGMA journal_mode=WAL")
    if conn.dialect.name != "sqlite" or session is None:
        raise RuntimeError("SQLite only")
    tstring(t"PRAGMA journal_mode=WAL")
"#;

    let error = |line| finding(line, "embedded-parse-error", "error", NOT_POSTGRESQL);
    assert_eq!(
        sql_dialect_findings("sql-dialect-branches", "dialect = \"postgresql\"\n", source),
        [
            error(45),
            error(49),
            error(52),
            error(55),
            error(59),
            error(67),
            error(72)
        ]
    );
}

#[test]
fn check_sql_dialect_list_checks_templates_in_every_dialect() {
    let source = r#"from sqlalchemy import tstring

name = "a"
tstring(t"SELECT * FROM users WHERE name LIKE '%{name}%'")
tstring(t"PRAGMA journal_mode=WAL")
tstring(t"CREATE TABLE a (id int); CREATE INDEX a_id ON a (id)")
tstring(t"SELECT a DIV 2 FROM t FORCE INDEX (i)")
"#;

    // A finding of both dialects is reported once, as the most severe: sqlite3 rejects
    // what psycopg2 runs. A finding of one dialect names its database.
    assert_eq!(
        sql_dialect_findings(
            "sql-dialect-list",
            "dialect = [\"postgresql\", \"sqlite\"]\n",
            source
        ),
        [
            finding(
                4,
                "sql-interpolation-in-quotes",
                "error",
                "SQLAlchemy binds the value as a parameter, which the database does not \
                 substitute inside a string literal; pass the whole string as the value"
            ),
            finding(
                5,
                "embedded-parse-error",
                "error",
                &format!("PostgreSQL: {NOT_POSTGRESQL}")
            ),
            finding(
                6,
                "sql-multi-statement",
                "error",
                "SQLAlchemy sends the statements in one call, and sqlite3 executes one \
                 statement at a time; split into separate execute() calls"
            ),
            finding(7, "embedded-parse-error", "error", NOT_MYSQL_DIV),
        ]
    );
    // One dialect in a list reads as that dialect alone.
    assert_eq!(
        sql_dialect_findings("sql-dialect-list-one", "dialect = [\"sqlite\"]\n", source),
        sql_dialect_findings("sql-dialect-string", "dialect = \"sqlite\"\n", source)
    );
}

#[test]
fn check_sql_dialect_marker_wins_over_branch_and_branch_over_config() {
    let source = format!(
        r#"{SQL_MARKER_CLASS}
def run_sqlite(query: Annotated[Template, Sql(dialect="sqlite")]) -> None: ...


def f(conn):
    if conn.dialect.name == "mysql":
        run_sqlite(t"PRAGMA journal_mode=WAL")
        tstring(t"SELECT a DIV 2 FROM t FORCE INDEX (i)")
        tstring(t"PRAGMA journal_mode=WAL")
    tstring(t"SELECT a DIV 2 FROM t FORCE INDEX (i)")
"#
    );

    assert_eq!(
        sql_dialect_findings(
            "sql-dialect-precedence",
            "dialect = [\"postgresql\", \"sqlite\"]\n",
            &source
        ),
        [
            finding(
                21,
                "embedded-parse-error",
                "error",
                "Expected: a concrete value, found: WAL"
            ),
            finding(22, "embedded-parse-error", "error", NOT_MYSQL_DIV),
        ]
    );
}

#[test]
fn check_psycopg_templates_parse_as_postgresql_whatever_the_marker_or_branch() {
    let source = format!(
        r#"{SQL_MARKER_CLASS}
import psycopg


def run_mysql(query: Annotated[Template, Sql(dialect="mysql")]) -> None: ...


def f(engine, conn: psycopg.Connection):
    if engine.dialect.name == "mysql":
        conn.execute(t"SELECT `id` FROM users")
    query: Annotated[Template, Sql(dialect="mysql")] = t"SELECT `id` FROM users"
    run_mysql(t"SELECT `id` FROM users")
"#
    );

    // `library = "psycopg"` makes every SQL template a psycopg template.
    let lines = sql_dialect_findings(
        "psycopg-marker-branch",
        "library = \"psycopg\"\ndialect = \"mysql\"\n",
        &source,
    )
    .into_iter()
    .map(|(line, rule, _, _)| (line, rule))
    .collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            (22, "embedded-parse-error".to_string()),
            (23, "embedded-parse-error".to_string()),
            (24, "embedded-parse-error".to_string()),
        ]
    );
}

#[test]
fn check_sqlalchemy_tstring_is_detected_through_each_import_form() {
    let dir = test_dir("sqlalchemy-detection");
    write_file(
        &dir.join("query.py"),
        r#"import sqlalchemy as sa
import sqlalchemy.sql.expression as expr
from sqlalchemy import TString, text
from sqlalchemy import tstring as ts
from sqlalchemy.orm import Session
from sqlalchemy.sql import TString as SqlTString, tstring as sql_tstring
from sqlalchemy.sql.elements import TString as ElementsTString

engine = sa.create_engine("sqlite://")
with engine.connect() as conn, Session(engine) as session:
    conn.execute(sa.tstring(t"SELEC 1"))
    session.execute(ts(t"SELEC 1"))
    sa.TString(t"SELEC 1")
    TString(t"SELEC 1")
    sql_tstring(t"SELEC 1")
    SqlTString(t"SELEC 1")
    expr.tstring(t"SELEC 1")
    expr.TString(t"SELEC 1")
    ElementsTString(t"SELEC 1")
    conn.execute(text(t"SELEC 1"))
    conn.execute(sa.text(t"SELEC 1"))
    session.execute(t"SELEC 1")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let lines = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["rule"], "embedded-parse-error");
            assert_eq!(diagnostic["language"], "sql");
            diagnostic["start_line"].as_u64().unwrap()
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(lines, (11..=19).collect::<Vec<_>>(), "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

/// An import in a function or class body binds its name there and in the functions nested
/// in it, as Python does: not in sibling functions, methods or a function that rebinds it.
#[test]
fn check_sqlalchemy_tstring_imported_in_a_function_or_class_applies_in_its_scope() {
    let dir = test_dir("sqlalchemy-scoped-imports");
    write_file(
        &dir.join("query.py"),
        r#"def find(session, user_id):
    from sqlalchemy import tstring
    return session.execute(tstring(t"SELECT * FROM users WHERE id = {user_id!r}"))


def sibling(session, user_id):
    return session.execute(tstring(t"SELECT * FROM users WHERE id = {user_id!r}"))


def aliased(session, user_id):
    from sqlalchemy import tstring as ts
    import sqlalchemy as sa
    session.execute(ts(t"SELECT * FROM users WHERE id = {user_id!r}"))
    return session.execute(sa.tstring(t"SELECT * FROM users WHERE id = {user_id!r}"))


def outer(session, user_id):
    from sqlalchemy import tstring

    def nested():
        return session.execute(tstring(t"SELECT * FROM users WHERE id = {user_id!r}"))

    def rebound(tstring):
        return session.execute(tstring(t"SELECT * FROM users WHERE id = {user_id!r}"))

    return nested, rebound


class Repository:
    from sqlalchemy import tstring

    query = tstring(t"SELECT * FROM users WHERE id = {user_id!r}")

    def find(self, session, user_id):
        return session.execute(tstring(t"SELECT * FROM users WHERE id = {user_id!r}"))
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let lines = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["rule"], "sql-conversion-unsupported");
            assert_eq!(diagnostic["severity"], "warning");
            diagnostic["start_line"].as_u64().unwrap()
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["templates_scanned"], 8);
    assert_eq!(lines, [3, 13, 14, 21, 32], "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

/// A module import applies in every function unless the function binds the name itself.
#[test]
fn check_sqlalchemy_module_import_applies_in_functions_that_do_not_rebind_it() {
    let dir = test_dir("sqlalchemy-shadowed-imports");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import literal_column, tstring


def module_level(user_id):
    return tstring(t"SELECT * FROM users WHERE id = {user_id!r}")


def imported_again(user_id):
    from templates import tstring
    return tstring(t"SELECT * FROM users WHERE id = {user_id!r}")


def parameter(tstring, user_id):
    return tstring(t"SELECT * FROM users WHERE id = {user_id!r}")


def element(literal_column):
    return tstring(t"SELECT * FROM users WHERE name LIKE '%{literal_column}%' OR name LIKE '%{literal_column('x')}%'")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["start_column"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (5, 54, "sql-conversion-unsupported"),
            (18, 61, "sql-interpolation-in-quotes"),
            (18, 95, "sql-interpolation-in-quotes"),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

/// SQL elements built from names a function imports render as SQL there; in a sibling
/// function the same names are values that SQLAlchemy binds.
#[test]
fn check_sqlalchemy_elements_imported_in_a_function_are_elements_in_its_scope() {
    let dir = test_dir("sqlalchemy-scoped-elements");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import tstring


def find(session):
    from sqlalchemy import func, literal_column, select, text
    session.execute(tstring(t"SELECT * FROM users WHERE name LIKE '%{literal_column('x')}%'"))
    session.execute(tstring(t"SELECT * FROM users WHERE id IN ({select(literal_column('id'))})"))
    session.execute(tstring(t"SELECT {func.count(literal_column('id'))} OVER (PARTITION BY x) FROM users"))
    session.execute(tstring(t"SELECT 1 {text('UNION ALL')} SELECT 2"))


def sibling(session):
    session.execute(tstring(t"SELECT * FROM users WHERE name LIKE '%{literal_column('x')}%'"))
    session.execute(tstring(t"SELECT * FROM users WHERE id IN ({select(literal_column('id'))})"))
    session.execute(tstring(t"SELECT {func.count(literal_column('id'))} OVER (PARTITION BY x) FROM users"))
    session.execute(tstring(t"SELECT 1 {text('UNION ALL')} SELECT 2"))
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (13, "sql-interpolation-in-quotes"),
            (14, "sql-in-clause"),
            (15, "embedded-parse-error"),
            (16, "embedded-parse-error"),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_rules_report_expected_diagnostics() {
    let dir = test_dir("sqlalchemy-rules");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import tstring

name = str.lower("users")
ids = sorted([2, 1])

tstring(t"SELECT * FROM users WHERE name = {name!r}")
tstring(t"SELECT * FROM {name:i}")
tstring(t"SELECT * FROM users WHERE id = {name:>10}")
tstring(t"SELECT * FROM users WHERE {t'id = 1'}")
tstring(t"SELECT * FROM users WHERE data = { {'a': 1} }")
tstring(t"SELECT * FROM users WHERE id IN ({ids})")
tstring(t"SELECT * FROM users WHERE id IN {ids}")
tstring(t"SELECT * FROM users WHERE id IN ({sorted(ids)})")
tstring(t"SELECT 1; SELECT 2")
tstring(t"SELECT * FROM users WHERE id NOT IN {ids} AND active")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(
                diagnostic["source_of_truth"],
                "SQLAlchemy 2.1 (https://docs.sqlalchemy.org/en/21/changelog/migration_21.html#template-string-t-string-support-for-python-3-14)"
            );
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
                diagnostic["suggested_edits"].as_array().unwrap().len(),
            )
        })
        .collect::<Vec<_>>();
    let message = |line: u64| {
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|diagnostic| diagnostic["start_line"] == line)
            .unwrap()["message"]
            .as_str()
            .unwrap()
            .to_string()
    };

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (6, "sql-conversion-unsupported", "warning", 1),
            (7, "sql-format-spec-unknown", "warning", 0),
            (8, "sql-format-spec-unknown", "warning", 0),
            (9, "sql-nested-template", "error", 1),
            (10, "sql-dict-needs-json-wrapper", "error", 0),
            (11, "sql-in-clause", "warning", 0),
            (12, "sql-in-clause", "warning", 0),
            (13, "sql-in-clause", "warning", 0),
            (14, "sql-multi-statement", "warning", 0),
            (15, "sql-in-clause", "warning", 0),
        ],
        "{stdout}"
    );
    assert!(message(6).contains("SQLAlchemy ignores the conversion '!r'"));
    assert!(message(7).contains("column(), table() or literal_column()"));
    assert!(message(8).contains("remove ':>10'"));
    assert!(message(11).contains("'IN ({x})' fails for a list"));
    assert!(message(12).contains("runs only when x is a SQL element"));
    assert!(message(15).contains("runs only when x is a SQL element"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_multi_statement_is_an_error_only_where_sqlite3_runs_it() {
    let dir = test_dir("sqlalchemy-multi-statement");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import tstring

tstring(t"CREATE TABLE a (id int); CREATE INDEX a_id ON a (id)")
"#,
    );

    // sqlite3 executes one statement at a time; mysqlclient and psycopg2 run them all.
    for (dialect, severity) in [
        ("sqlite", "error"),
        ("generic", "warning"),
        ("postgresql", "warning"),
        ("mysql", "warning"),
    ] {
        write_file(
            &dir.join("pyproject.toml"),
            &format!("[tool.t-linter.sql]\ndialect = \"{dialect}\"\n"),
        );
        let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let diagnostics = json["diagnostics"].as_array().unwrap();

        assert_eq!(diagnostics.len(), 1, "{dialect}: {stdout}");
        assert_eq!(diagnostics[0]["rule"], "sql-multi-statement");
        assert_eq!(diagnostics[0]["severity"], severity, "{dialect}");
    }

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_in_clause_follows_the_parse_in_every_dialect() {
    let dir = test_dir("sqlalchemy-in-dialects");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import tstring

ids = sorted([2, 1])
name = str.lower("users")

tstring(t"SELECT * FROM users WHERE id IN {ids}")
tstring(t"SELECT * FROM users WHERE id IN ({ids})")
tstring(t"SELECT position('a' IN {name}), position('a' IN ({name}))")
"#,
    );

    // After IN, a name parses as a table in the generic and SQLite dialects and as a list
    // without parentheses in ClickHouse; the other dialects take a subquery there.
    for dialect in ["generic", "sqlite", "postgresql", "mysql", "clickhouse"] {
        write_file(
            &dir.join("pyproject.toml"),
            &format!("[tool.t-linter.sql]\ndialect = \"{dialect}\"\n"),
        );
        let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let diagnostics = json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic["start_line"].as_u64().unwrap(),
                    diagnostic["rule"].as_str().unwrap(),
                    diagnostic["message"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();

        assert_eq!(output.status.code(), Some(0));
        assert_eq!(diagnostics.len(), 2, "{dialect}: {stdout}");
        assert_eq!(diagnostics[0].0, 6, "{dialect}: {stdout}");
        assert_eq!(diagnostics[0].1, "sql-in-clause");
        assert!(
            diagnostics[0]
                .2
                .contains("runs only when x is a SQL element")
        );
        assert_eq!(diagnostics[1].0, 7, "{dialect}: {stdout}");
        assert_eq!(diagnostics[1].1, "sql-in-clause");
        assert!(diagnostics[1].2.contains("'IN ({x})' fails for a list"));
    }

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_fix_applies_sqlalchemy_suggested_edits() {
    let dir = test_dir("sqlalchemy-fix");
    let path = dir.join("query.py");
    write_file(
        &path,
        r#"import sqlalchemy as sa

name = "users"

sa.tstring(t"SELECT * FROM users WHERE name = {name!r} OR name = { name !r} OR name = {'!r'!r}")
sa.tstring(t"SELECT * FROM users WHERE {t'id = 1'}")
sa.tstring(t"SELECT * FROM users WHERE data = { {'a': 1} }")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--fix", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let fixed = fs::read_to_string(&path).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0, "{stdout}");
    assert_eq!(
        fixed,
        r#"import sqlalchemy as sa

name = "users"

sa.tstring(t"SELECT * FROM users WHERE name = {name} OR name = { name } OR name = {'!r'}")
sa.tstring(t"SELECT * FROM users WHERE {sa.tstring(t'id = 1')}")
sa.tstring(t"SELECT * FROM users WHERE data = { sa.literal({'a': 1}, sa.JSON) }")
"#
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_nested_template_has_no_fix_without_a_tstring_call() {
    let dir = test_dir("sqlalchemy-nested-template-config");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"SQLAlchemy\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template

query: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE {t'id = 1'}"
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1, "{stdout}");
    assert_eq!(json["diagnostics"][0]["rule"], "sql-nested-template");
    assert_eq!(
        json["diagnostics"][0]["suggested_edits"],
        serde_json::json!([])
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_sql_elements_and_values_are_not_reported() {
    let dir = test_dir("sqlalchemy-ok");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import JSON, bindparam, column, literal, select, table, text, tstring
from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column

class Base(DeclarativeBase):
    pass

class User(Base):
    __tablename__ = "users"
    id: Mapped[int] = mapped_column(primary_key=True)
    name: Mapped[str]

ids = [1, 2]
data = {"a": 1}
user_id = 1

tstring(t"SELECT * FROM users WHERE id = {user_id}")
tstring(t"SELECT * FROM users WHERE id IN {bindparam('ids', ids, expanding=True)}")
tstring(t"SELECT * FROM users WHERE {column('id').in_(ids)}")
tstring(t"SELECT * FROM users WHERE id IN ({select(column('id')).where(column('id') > 1)})")
tstring(t"SELECT {User.id}, {User.name} FROM {User} WHERE {User.id} = {user_id}")
tstring(t"SELECT * FROM {table('users')} WHERE data = {literal(data, JSON)}")
tstring(t"SELECT * FROM users WHERE {tstring(t'id = {user_id}')}")
tstring(t"SELECT * FROM users WHERE (id, name) = {(1, 'a')}")
tstring(t"SELECT 1 {text('UNION ALL')} SELECT 2")
tstring(t"SELECT position('a' IN {User.name}), position('a' IN ({User.name}))")
tstring(t"SELECT * FROM users WHERE id = ANY({ {1, 2} })")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["templates_scanned"], 12);
    assert_eq!(json["summary"]["diagnostics"], 0, "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_values_in_quotes_are_reported_and_elements_are_not() {
    // sqlite3 binds a value only where the SQL takes a parameter; PyMySQL and psycopg2
    // write a number into the SQL, which runs there.
    for (dialect, severity) in [
        ("sqlite", "error"),
        ("generic", "warning"),
        ("postgresql", "warning"),
    ] {
        check_sqlalchemy_values_in_quotes_in(dialect, severity);
    }
}

fn check_sqlalchemy_values_in_quotes_in(dialect: &str, severity: &str) {
    let dir = test_dir("sqlalchemy-in-quotes");
    write_file(
        &dir.join("pyproject.toml"),
        &format!("[tool.t-linter.sql]\ndialect = \"{dialect}\"\n"),
    );
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import column, literal_column, tstring

name = "a"

tstring(t"SELECT * FROM users WHERE name LIKE '%{name}%'")
tstring(t'SELECT * FROM "{name}"')
tstring(t"SELECT * FROM users -- {name}\n")
tstring(t"name LIKE '%{name}%'")
tstring(t"SELECT * FROM users WHERE name LIKE '%{literal_column('a')}%'")
tstring(t'SELECT * FROM "{column("users")}"')
tstring(t"SELECT * FROM users WHERE name LIKE '%' || {name} || '%'")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
                diagnostic["severity"].as_str().unwrap(),
                diagnostic["message"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics
            .iter()
            .map(|(line, rule, severity, _)| (*line, *rule, *severity))
            .collect::<Vec<_>>(),
        [
            (5, "sql-interpolation-in-quotes", severity),
            (6, "sql-interpolation-in-quotes", severity),
            (7, "sql-interpolation-in-quotes", severity),
            (8, "sql-interpolation-in-quotes", severity),
        ],
        "{dialect}: {stdout}"
    );
    assert!(diagnostics[0].3.contains("inside a string literal"));
    assert!(
        diagnostics[1]
            .3
            .contains("column() or table() without the quotes"),
        "{dialect}: {stdout}"
    );
    assert!(diagnostics[2].3.contains("remove it from the comment"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_tstring_parses_as_a_statement_or_a_clause() {
    let dir = test_dir("sqlalchemy-clauses");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import column, select, table, tstring

user_id = 1
query = select(column("a")).select_from(table("t"))
query.where(tstring(t"a = {user_id} AND b IS NOT NULL"))
query.order_by(tstring(t"created_at DESC, id"))
select(column("id")).select_from(tstring(t"users u JOIN orders o ON o.user_id = u.id"))
tstring(t"SELEC * FROM users WHERE id = {user_id}")
tstring(t"a = = {user_id}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["templates_scanned"], 5);
    assert_eq!(json["summary"]["diagnostics"], 2, "{stdout}");
    let diagnostics = json["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic["rule"] == "embedded-parse-error")
    );
    assert_eq!(
        diagnostics[0]["message"],
        "Expected: an SQL statement, found: SELEC"
    );
    assert_eq!(diagnostics[1]["start_line"], 9);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_clauses_and_statements_composed_from_them_are_not_reported() {
    for dialect in ["generic", "sqlite", "postgresql", "mysql"] {
        check_sqlalchemy_composition_in(dialect);
    }
}

fn check_sqlalchemy_composition_in(dialect: &str) {
    let dir = test_dir("sqlalchemy-composition");
    write_file(
        &dir.join("pyproject.toml"),
        &format!("[tool.t-linter.sql]\ndialect = \"{dialect}\"\n"),
    );
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import column, func, text, tstring

uid = 1
n = 5
descending = True
only_active = True

extra = tstring(t"AND active = {1}")
joins = tstring(t"JOIN users u2 ON u2.id = u.id")
where = tstring(t"WHERE u.id = {uid}")
limit = tstring(t"LIMIT {n}")
order = tstring(t"ORDER BY u.name DESC NULLS LAST, u.id")
sort_col = column("name")
direction = text("DESC") if descending else text("ASC")
base = tstring(t"SELECT id FROM users")
head = tstring(t"SELECT id, name")

tstring(t"SELECT * FROM users WHERE id = {uid} {extra}")
tstring(t"SELECT u.id FROM users u {joins} {where} {limit}")
tstring(t"SELECT u.id FROM users u {where} {order}")
tstring(t"SELECT id FROM users ORDER BY {sort_col} {direction}")
tstring(t"SELECT id FROM users WHERE id = {uid} {tstring(t'AND active = 1') if only_active else tstring(t'')}")
tstring(t"{base} WHERE id = {uid}")
tstring(t"{head} FROM users WHERE id = {uid}")
tstring(t"SELECT {func.count()} OVER (ORDER BY id) FROM users")
tstring(t"SELECT * FROM users WHERE name IS {None}")

from_users = tstring(t"FROM users u JOIN orders o ON o.uid = u.id WHERE u.active = {True}")
tstring(t"SELECT count(*) {from_users}")
tstring(t"SELECT u.id {from_users} LIMIT {n}")
recent = tstring(t"WITH recent AS (SELECT id FROM users WHERE id > {n})")
insert_head = tstring(t"INSERT INTO users (id, name)")
tstring(t"{insert_head} VALUES ({uid}, {n})")
update_head = tstring(t"UPDATE users")
tstring(t"{update_head} SET name = {n} WHERE id = {uid}")
upsert = tstring(t"ON CONFLICT (id) DO UPDATE SET name = excluded.name")
tstring(t"INSERT INTO users (id, name) VALUES ({uid}, {n}) {upsert}")
on_duplicate = tstring(t"ON DUPLICATE KEY UPDATE name = VALUES(name)")
returning = tstring(t"RETURNING id")
window = tstring(t"OVER (PARTITION BY u.active ORDER BY u.id)")
nothing = tstring(t"")
tstring(t"{nothing} SELECT * FROM users")
tstring(t"{recent} SELECT * FROM recent")


def build(where, limit):
    return tstring(t"SELECT id FROM users {where} {limit}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["templates_scanned"], 35);
    assert_eq!(json["summary"]["diagnostics"], 0, "{dialect}: {stdout}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_typos_beside_elements_and_in_clauses_are_reported() {
    let dir = test_dir("sqlalchemy-typos");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import column, func, literal, tstring

uid = 1
value = 2


def query(user_id, where):
    tstring(t"SELEC * FROM users WHERE id = {user_id}")
    tstring(t"SELECT * FROM users WHER id = {user_id}")
    tstring(t"SELECT * FROM users WHERE id = {user_id} ODER BY id")
    tstring(t"SELECT * FORM users {where}")
    tstring(t"SELEC * FROM users {where}")


tstring(t"WHER u.id = {uid}")
tstring(t"JION users u2 ON u2.id = u.id")
tstring(t"WHERE u.id = = {uid}")
tstring(t"SELEC * FROM {literal(value)}")
tstring(t"SELECT {column('q')} FORM users")
tstring(t"SELECT {func.count()} FROM users WHER id = 1")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["rule"], "embedded-parse-error");
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["start_column"].as_u64().unwrap(),
                diagnostic["message"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (8, 15, "Expected: an SQL statement, found: SELEC"),
            (9, 40, "Expected: end of statement, found: id"),
            (10, 56, "Expected: end of statement, found: ODER"),
            (11, 24, "Expected: end of statement, found: FORM"),
            (12, 15, "Expected: an SQL statement, found: SELEC"),
            (15, 11, "Expected: an SQL statement, found: WHER"),
            (16, 11, "Expected: an SQL statement, found: JION"),
            (17, 24, "Expected: an expression, found: ="),
            (18, 11, "Expected: an SQL statement, found: SELEC"),
            (19, 37, "Expected: end of statement, found: users"),
            (20, 49, "Expected: end of statement, found: id"),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_fix_wraps_a_nested_sqlalchemy_clause_that_then_parses() {
    let dir = test_dir("sqlalchemy-clause-fix");
    let path = dir.join("query.py");
    write_file(
        &path,
        r#"from sqlalchemy import tstring

uid = 1
tstring(t"SELECT id FROM users WHERE id = {uid} {t'AND active = 1'}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(json["summary"]["diagnostics"], 1, "{stdout}");
    assert_eq!(json["diagnostics"][0]["rule"], "sql-nested-template");

    let output = run_check(&dir, &["check", "query.py", "--fix", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["templates_scanned"], 2);
    assert_eq!(json["summary"]["diagnostics"], 0, "{stdout}");
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("{uid} {tstring(t'AND active = 1')}")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_plain_interpolation_cannot_supply_sql() {
    let dir = test_dir("sqlalchemy-plain-slot");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import tstring

tstring(t"SELECT 1 {union_all} SELECT 2")
tstring(t"SELECT * FROM users WHERE id = {user_id} {'a'}")
tstring(t"SELECT * FROM users WHERE id = {user_id} {'a(b)'}")
tstring(t"SELECT * FROM users WHERE id = {user_id} {- -1}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 4, "{stdout}");
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");
    // SQLAlchemy binds a Python literal as a parameter, which fails there.
    for (diagnostic, literal) in [(1, "{'a'}"), (2, "{'a(b)'}"), (3, "{- -1}")] {
        assert_eq!(
            json["diagnostics"][diagnostic]["message"],
            format!("Expected: end of statement, found: {literal}, which is passed as a value"),
            "{stdout}"
        );
    }

    let _ = fs::remove_dir_all(dir);
}

/// A name the module binds only to Python values is a parameter, which sqlite3 binds, and
/// one that may be `None` may also be `NULL`; a name bound to SQL text, or to values the
/// module does not show, may be any element.
#[test]
fn check_sqlalchemy_names_bound_to_values_are_parameters() {
    let dir = test_dir("sqlalchemy-bound-values");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"sqlite\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Literal
from sqlalchemy import and_, column, func, literal_column, select, table, text, tstring

n = 5
m = 1
k = 2
ids = [1, 2]


def typos(user_id: int, name: str | None, direction: Literal["ASC", "DESC"], table: str):
    limit = 100 if user_id else 10
    tstring(t"SELECT id FROM users LIMT {n}")
    tstring(t"SELECT id FROM users WHERE id {user_id}")
    tstring(t"INSERT INTO users (id, name) VALUES ({user_id} {name})")
    tstring(t"SELECT id FROM users ORDER BY id {direction}")
    tstring(t"SELECT id FROM {table}")
    tstring(t"SELECT id FROM users LIMT {limit}")
    tstring(t"SELECT id FROM users WHERE id IN {ids}")
    for tbl in ("users", "orders"):
        tstring(t"SELECT count(*) FROM {tbl}")
    cond = and_(column("id") == 1)
    tstring(t"SELECT id FROM users WHER {cond}")


def quiet(user_id: int, name: str | None, where, flag: bool):
    extra = text("AND active = 1")
    tail = tstring(t"") if flag else 0
    sub = select(column("id")).select_from(table("users"))
    rn = func.row_number()
    col = literal_column("name")
    cond = 1
    tstring(t"SELECT id FROM users WHERE id = {user_id} AND name IS {name} {extra}")
    tstring(t"SELECT id FROM users WHERE id = {user_id} {tail}")
    tstring(t"SELECT id FROM users {where} LIMIT {n}")
    tstring(t"SELECT id FROM users WHERE id IN {sub}")
    tstring(t"SELECT {rn} OVER (ORDER BY id), '{col}' FROM users")
    tstring(t"SELECT id FROM users WHERE id = 1 {m}")
    [tstring(t"SELECT id FROM users WHERE id = {cond} {cond}") for cond in [extra]]


def rebound():
    global m
    m = text("AND active = 1")


def captured(cfg):
    match cfg:
        case {"limit": k}:
            tstring(t"SELECT id FROM users WHERE id = 1 {k}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["rule"], "embedded-parse-error");
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["message"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (
                12,
                "Expected: end of statement, found: {n}, which is passed as a value"
            ),
            (
                13,
                "Expected: end of statement, found: {user_id}, which is passed as a value"
            ),
            (14, "Expected: ), found: {name}"),
            (
                15,
                "Expected: end of statement, found: {direction}, which is passed as a value"
            ),
            (
                16,
                "Expected: identifier, found: {table}, which is passed as a value"
            ),
            (
                17,
                "Expected: end of statement, found: {limit}, which is passed as a value"
            ),
            (18, "Expected: (, found: {ids}, which is passed as a value"),
            (
                20,
                "Expected: identifier, found: {tbl}, which is passed as a value"
            ),
            (22, "Expected: end of statement, found: {cond}"),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

/// `text` is SQLAlchemy's until a later `def` rebinds it, and in a function the module's
/// last binding, so its result is SQL text, then a value.
#[test]
fn check_sqlalchemy_calls_follow_the_active_binding() {
    let dir = test_dir("sqlalchemy-active-binding");
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import text, tstring

imported = tstring(t"SELECT * FROM users WHERE id IN {text('(1, 2)')}")


def query():
    return tstring(t"SELECT * FROM users WHERE id IN {text('(1, 2)')}")


def text(sql: str) -> str:
    return sql


local = tstring(t"SELECT * FROM users WHERE id IN {text('(1, 2)')}")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let lines = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["rule"], "sql-in-clause");
            diagnostic["start_line"].as_u64().unwrap()
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(lines, [7, 14], "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

/// sqlite3 binds a value as a parameter, while drivers of other databases, such as
/// psycopg2 and PyMySQL, may write it into the SQL as a literal of its type: a number
/// for an int, which `WHERE id {n}` still rejects.
#[test]
fn check_sqlalchemy_values_parse_as_literals_outside_sqlite() {
    for (dialect, lines) in [
        ("sqlite", &[6, 7, 8, 9][..]),
        ("postgresql", &[7, 8, 9]),
        ("mysql", &[8, 9]),
    ] {
        let dir = test_dir("sqlalchemy-value-literals");
        write_file(
            &dir.join("pyproject.toml"),
            &format!("[tool.t-linter.sql]\ndialect = \"{dialect}\"\n"),
        );
        write_file(
            &dir.join("query.py"),
            r#"from sqlalchemy import tstring

n = 5
label = "name"

tstring(t"SELECT CAST('abc' AS VARCHAR({n}))")
tstring(t"SELECT id AS {label} FROM users")
tstring(t"SELECT id FROM users LIMT {n}")
tstring(t"SELECT id FROM users WHERE id {n}")
"#,
        );

        let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        let reported = json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|diagnostic| {
                assert_eq!(diagnostic["rule"], "embedded-parse-error");
                diagnostic["start_line"].as_u64().unwrap()
            })
            .collect::<Vec<_>>();

        assert_eq!(output.status.code(), Some(0));
        assert_eq!(reported, lines, "{dialect}\n{stdout}");

        let _ = fs::remove_dir_all(dir);
    }
}

/// Without a dialect, SQLite's grammar judges SQL that `sqlparser` rejects, so SQLite's
/// `PRAGMA` values parse, while interpolations side by side are still reported.
#[test]
fn check_generic_dialect_takes_sql_that_sqlite_takes() {
    let dir = test_dir("sql-generic-sqlite");
    write_file(
        &dir.join("query.py"),
        r#"from string.templatelib import Template
from typing import Annotated

journal: Annotated[Template, "sql"] = t"PRAGMA journal_mode=WAL"


def find(uid, name):
    query: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = {uid} {name}"
    return query
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let reported = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(reported, [(8, "embedded-parse-error")], "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_skips_statements_sqlparser_lacks_in_dialects_without_a_database_grammar() {
    let dir = test_dir("sql-unknown-statement");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"mysql\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from sqlalchemy import tstring

tstring(t"CREATE FUNCTION IF NOT EXISTS f (d DATE) RETURNS BOOLEAN DETERMINISTIC RETURN (SELECT 1)")
tstring(t"CREATE FUNCTON IF NOT EXISTS f (d DATE) RETURNS BOOLEAN DETERMINISTIC RETURN (SELECT 1)")
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let reported = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(reported, [(4, "embedded-parse-error")], "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sqlalchemy_templates_parse_in_the_configured_dialect() {
    for (config, parse_errors) in [
        ("", 1),
        ("dialect = \"mysql\"\n", 0),
        ("dialect = \"sqlite\"\n", 2),
    ] {
        let dir = test_dir("sqlalchemy-dialect");
        write_file(
            &dir.join("pyproject.toml"),
            &format!("[tool.t-linter.sql]\n{config}"),
        );
        write_file(
            &dir.join("query.py"),
            r#"from sqlalchemy import tstring

tstring(t"SELECT a DIV 2 FROM t FORCE INDEX (i) WHERE id = {user_id}")
tstring(t"SELECT * FROM t WHERE MATCH (title) AGAINST ({q} IN BOOLEAN MODE)")
"#,
        );

        let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

        assert_eq!(output.status.code(), Some(0));
        assert_eq!(
            json["summary"]["diagnostics"], parse_errors,
            "{config}\n{stdout}"
        );

        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn check_sqlite_sql_that_sqlparser_rejects_is_judged_by_sqlite_grammar() {
    let dir = test_dir("sqlite-grammar");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\ndialect = \"sqlite\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from sqlalchemy import tstring

chat_id = 1
tstring(t"PRAGMA journal_mode=WAL")
tstring(t"PRAGMA cache_size=-64000")
tstring(t"CREATE VIRTUAL TABLE IF NOT EXISTS m_fts USING fts5(key UNINDEXED, tags)")
tstring(t"SELECT id, interval FROM jobs WHERE chat_id = {chat_id}")
pragma: Annotated[Template, "sql"] = t"PRAGMA table_info(users)"
tstring(t"SELECT id, interval FROM jobs WHERE chat_id = {chat_id} ODER BY id")
typo: Annotated[Template, "sql"] = t"PRAGMA journal_mode="
"#,
    );

    let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0), "{stdout}");
    let reported = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["rule"].as_str().unwrap().to_string(),
                diagnostic["start_line"].as_u64().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        reported,
        [
            ("embedded-parse-error".to_string(), 11),
            ("embedded-parse-error".to_string(), 12),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sql_misspelt_keyword_the_database_reads_as_a_name_is_a_warning() {
    let reported = |dialect: &str, source: &str| {
        let dir = test_dir(&format!("misspelt-keyword-{dialect}"));
        write_file(
            &dir.join("pyproject.toml"),
            &format!("[tool.t-linter.sql]\ndialect = \"{dialect}\"\n"),
        );
        write_file(&dir.join("query.py"), source);
        let output = run_check(&dir, &["check", "query.py", "--format", "json"]);
        let stdout = String::from_utf8(output.stdout).unwrap();
        let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{stdout}");
        let _ = fs::remove_dir_all(dir);
        json["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic["rule"].as_str().unwrap().to_string(),
                    diagnostic["severity"].as_str().unwrap().to_string(),
                    diagnostic["start_line"].as_u64().unwrap(),
                    diagnostic["start_column"].as_u64().unwrap(),
                    diagnostic["message"].as_str().unwrap().to_string(),
                )
            })
            .collect::<Vec<_>>()
    };
    let warning = |line, column, word: &str, keyword: &str, database: &str| {
        (
            "sql-misspelt-keyword".to_string(),
            "warning".to_string(),
            line,
            column,
            format!(
                "`{word}` is close to the keyword `{keyword}`, but {database} reads it as a \
                 name here: the statement means something else or fails when it runs"
            ),
        )
    };

    // SQLite reads a type name of several words, and PostgreSQL any name as a privilege;
    // names that only resemble keywords are not reported.
    assert_eq!(
        reported(
            "sqlite",
            r#"from typing import Annotated
from string.templatelib import Template

a: Annotated[Template, "sql"] = t"CREATE TABLE t (created_at DATETIME DEFUALT CURRENT_TIMESTAMP)"
b: Annotated[Template, "sql"] = t"PRAGMA journal_mode=WAL"
c: Annotated[Template, "sql"] = t"PRAGMA table_info(form)"
d: Annotated[Template, "sql"] = t"PRAGMA table_info(selected)"
"#
        ),
        [warning(4, 71, "DEFUALT", "DEFAULT", "SQLite")]
    );
    assert_eq!(
        reported(
            "postgresql",
            r#"from typing import Annotated
from string.templatelib import Template

a: Annotated[Template, "sql"] = t"GRANT SELEC ON ALL TABLES IN SCHEMA public TO app"
b: Annotated[Template, "sql"] = t"GRANT insrt, UPDATE ON logs TO app"
c: Annotated[Template, "sql"] = t"GRANT DELET ON logs TO app"
d: Annotated[Template, "sql"] = t"CREATE DATABASE form OWNER selected"
"#
        ),
        [
            warning(4, 41, "SELEC", "SELECT", "PostgreSQL"),
            warning(5, 41, "insrt", "INSERT", "PostgreSQL"),
            warning(6, 41, "DELET", "DELETE", "PostgreSQL"),
        ]
    );
}

#[test]
fn sql_prepare_skips_sqlalchemy_templates() {
    let dir = test_dir("sqlalchemy-sql-prepare");
    write_file(
        &dir.join("pyproject.toml"),
        "[tool.t-linter.sql]\nlibrary = \"sqlalchemy\"\n",
    );
    write_file(
        &dir.join("query.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from sqlalchemy import tstring

query: Annotated[Template, "sql"] = t"SELECT 1"
tstring(t"SELECT * FROM users WHERE id = {user_id}")
"#,
    );

    let output = run_check(&dir, &["sql", "prepare", "."]);
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains("0 SQL templates"), "{stderr}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_yaml_plain_scalars_via_imported_class_annotation() {
    let dir = test_dir("yaml-imported-class");
    write_file(
        &dir.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

class Loader:
    def __init__(self, template: Annotated[Template, "yaml"]) -> None:
        self.template = template
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import Loader

name = "api"
replicas = 3

yaml_template = t"""
service:
  name: {name}
  replicas: fdsa fff {replicas}
"""

Loader(yaml_template)
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["message"],
        "Quote YAML plain scalars that mix whitespace and interpolations."
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_yaml_plain_scalars_via_reexported_function_annotation() {
    let dir = test_dir("yaml-reexported-function");
    write_file(
        &dir.join("bindings.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_data(template: Annotated[Template, "yaml"]) -> object:
    return {"ok": True}
"#,
    );
    write_file(
        &dir.join("typed_api.py"),
        r#"from bindings import render_data
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_data as render_yaml_data

name = "api"
replicas = 3

yaml_template = t"""
service:
  name: {name}
  replicas: fdsa fff {replicas}
"""

render_yaml_data(yaml_template)
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["message"],
        "Quote YAML plain scalars that mix whitespace and interpolations."
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_yaml_plain_scalars_via_nested_local_reexport_annotation() {
    let dir = test_dir("yaml-nested-local-reexport");
    write_file(
        &dir.join("package/bindings.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_data(template: Annotated[Template, "yaml"]) -> object:
    return {"ok": True}
"#,
    );
    write_file(
        &dir.join("package/typed_api.py"),
        r#"from .bindings import render_data
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from package.typed_api import render_data as render_yaml_data

name = "api"
replicas = 3

yaml_template = t"""
service:
  name: {name}
  replicas: fdsa fff {replicas}
"""

render_yaml_data(yaml_template)
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(
        json["diagnostics"][0]["message"],
        "Quote YAML plain scalars that mix whitespace and interpolations."
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_html_backend_semantics_for_raw_text_interpolations() {
    let dir = test_dir("html-raw-text");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<script>{code}</script>"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Interpolations are not allowed inside <script>")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_allows_title_interpolation_in_html_templates() {
    let dir = test_dir("html-title");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

title = "Dashboard"
template: Annotated[Template, "html"] = t"<title>{title}</title>"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_allows_title_interpolation_in_thtml_templates() {
    let dir = test_dir("thtml-title");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

title = "Dashboard"
template: Annotated[Template, "thtml"] = t"<title>{title}</title>"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_keeps_textarea_interpolation_rejected_for_html_templates() {
    let dir = test_dir("html-textarea");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

value = "hello"
template: Annotated[Template, "html"] = t"<textarea>{value}</textarea>"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Interpolations are not allowed inside <textarea>")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_html_parse_errors_via_imported_function_annotation() {
    let dir = test_dir("html-imported-parse");
    write_file(
        &dir.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_markup(template: Annotated[Template, "html"]) -> str:
    return ""
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_markup as render_html_markup

page = t"<div><"

render_html_markup(page)
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_supported_diagnostics_via_installed_package_annotations() {
    let dir = test_dir("installed-package-supported-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_json(template: Annotated[Template, "json"]) -> object:
    return None

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None

def render_toml(template: Annotated[Template, "toml"]) -> object:
    return None

def render_html(template: Annotated[Template, "html"]) -> object:
    return None

def render_thtml(template: Annotated[Template, "thtml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_html, render_json, render_thtml, render_toml, render_yaml

name = "api"
replicas = 3

def Button(*, label: str) -> object:
    return None

json_payload = t"""[1,,2]"""
yaml_payload = t"""
service:
  name: {name}
  replicas: fdsa fff {replicas}
"""
toml_payload = t"title ="
html_payload = t"<div><"
component_payload = t"<Button />"

render_json(json_payload)
render_yaml(yaml_payload)
render_toml(toml_payload)
render_html(html_payload)
render_thtml(component_payload)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let diagnostics = json["diagnostics"].as_array().unwrap();
    let languages = diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic["language"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let rules = diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic["rule"].as_str())
        .collect::<std::collections::BTreeSet<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 5);
    assert_eq!(
        languages,
        std::collections::BTreeSet::from(["html", "json", "thtml", "toml", "yaml"])
    );
    assert!(rules.contains("embedded-parse-error"));
    assert!(rules.contains("component-missing-prop"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_keeps_unsupported_installed_package_languages_ignored() {
    let dir = test_dir("installed-package-unsupported-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_mydsl(template: Annotated[Template, "mydsl"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_mydsl

config = t"broken < syntax {value}"
render_mydsl(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_diagnostics_via_installed_package_relative_reexport() {
    let dir = test_dir("installed-package-relative-reexport-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        "from .impl import render_yaml\n",
    );
    write_file(
        &site_packages.join("typed_api").join("impl.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_yaml

config = t"name: bad: {name}"
render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_handles_installed_package_module_reexports_without_hanging() {
    let dir = test_dir("installed-package-module-reexports-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("html_tstring").join("__init__.py"),
        r#"from ._bindings import Renderable
from ._runtime import render_html
"#,
    );
    write_file(
        &site_packages.join("html_tstring").join("_bindings.py"),
        r#"class Renderable:
    def render(self) -> str:
        return ""
"#,
    );
    write_file(
        &site_packages.join("html_tstring").join("_runtime.py"),
        r#"from typing import Annotated
from string.templatelib import Template

from . import _bindings
from ._bindings import Renderable

type HtmlTemplate = Annotated[Template, "html"]

def render_html(template: HtmlTemplate | Renderable) -> str:
    return ""
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from html_tstring import render_html

page = render_html(t"<div><")
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "html");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_package_module_named_like_stdlib_does_not_shadow_absolute_imports() {
    let dir = test_dir("package-module-shadows-stdlib-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("shadowpkg").join("__init__.py"),
        "from .api import render_html\n",
    );
    write_file(
        &site_packages.join("shadowpkg").join("typing.py"),
        "from typing import Dict\n",
    );
    write_file(
        &site_packages.join("shadowpkg").join("api.py"),
        r#"from typing import Annotated, Dict
from string.templatelib import Template

def render_html(template: Annotated[Template, "html"], extra: Dict | None = None) -> str:
    return ""
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from shadowpkg import render_html

page = render_html(t"<div><")
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "html");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_resolves_installed_package_with_import_cycles_without_hanging() {
    const DEPTH: usize = 6;
    let dir = test_dir("installed-package-import-cycles-check");
    let site_packages = dir.join("site-packages");
    let package = site_packages.join("cyclic_pkg");
    write_file(&package.join("__init__.py"), "from .m0 import run\n");
    // Every module imports the package root back and annotates with the next module's
    // classes, so the modules form import cycles at each depth.
    for depth in 0..DEPTH {
        let mut lines = vec![
            "from typing import Annotated".to_string(),
            "from string.templatelib import Template".to_string(),
            "from . import run as _root".to_string(),
        ];
        if depth + 1 < DEPTH {
            lines.push(format!("from .m{} import T1, T2, T3", depth + 1));
            lines
                .extend((1..=3).map(|index| format!("def f{index}(x: T{index}) -> T{index}: ...")));
        } else {
            lines.extend((1..=3).map(|index| format!("class T{index}: ...")));
        }
        if depth == 0 {
            lines.push(r#"def run(template: Annotated[Template, "sql"]) -> None: ..."#.to_string());
        }
        write_file(
            &package.join(format!("m{depth}.py")),
            &format!("{}\n", lines.join("\n")),
        );
    }
    write_file(
        &dir.join("app.py"),
        r#"from cyclic_pkg import run

run(t"SELEC 1")
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "app.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");
    assert_eq!(json["diagnostics"][0]["language"], "sql");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_unresolved_relative_import_does_not_infer_language() {
    let dir = test_dir("unresolved-relative-import-check");
    write_file(
        &dir.join("ok.py"),
        r#"from .typed_api import render_yaml

config = t"name: bad: {name}"
render_yaml(config)
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_invalid_relative_import_in_installed_module_does_not_infer_language() {
    let dir = test_dir("invalid-relative-import-in-installed-module-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        "from .fallback import render_yaml\n",
    );
    write_file(
        &dir.join("fallback.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_yaml

config = t"name: bad: {name}"
render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_diagnostics_via_installed_package_parent_relative_reexport() {
    let dir = test_dir("installed-package-parent-relative-reexport-check");
    let site_packages = dir.join("site-packages");
    write_file(&site_packages.join("typed_api").join("__init__.py"), "");
    write_file(
        &site_packages
            .join("typed_api")
            .join("sub")
            .join("__init__.py"),
        "from ..impl import render_yaml\n",
    );
    write_file(
        &site_packages.join("typed_api").join("impl.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api.sub import render_yaml

config = t"name: bad: {name}"
render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_keeps_installed_package_direct_import_after_global_directive() {
    let dir = test_dir("installed-package-global-directive-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_yaml

def wrapper():
    global render_yaml
    name = "api"
    replicas = 3
    config = t"""
service:
  name: {name}
  replicas: fdsa fff {replicas}
"""
    render_yaml(config)
    render_yaml = render_yaml
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_global_template_assignment_keeps_inferred_language_hint() {
    let dir = test_dir("installed-package-global-template-hint-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_yaml

config = ""

def wrapper():
    global config
    config = t"name: bad: {name}"
    render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_keeps_module_scope_import_after_nested_global_directive() {
    let dir = test_dir("installed-package-nested-global-directive-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_yaml

def outer():
    render_yaml = None

    def inner():
        global render_yaml
        config = t"name: bad: {name}"
        render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_keeps_outer_import_after_nonlocal_directive() {
    let dir = test_dir("installed-package-nonlocal-directive-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"def outer():
    import typed_api as api

    def inner():
        nonlocal api
        config = t"name: bad: {name}"
        api.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_outer_global_directive_does_not_leak_into_inner_local_scope() {
    let dir = test_dir("installed-package-outer-global-does-not-leak-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_json(template: Annotated[Template, "json"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_json

def outer():
    global render_json

    def inner():
        render_json(t"[1,,2]")
        render_json = None
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_use_installed_package_direct_import_after_delete_statement() {
    let dir = test_dir("installed-package-delete-shadow-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_html(template: Annotated[Template, "html"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_html

del render_html
page = t'<div class = "x" >{name}</div>'
render_html(page)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_use_installed_package_direct_import_after_global_delete_statement() {
    let dir = test_dir("installed-package-global-delete-shadow-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_html(template: Annotated[Template, "html"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_html

def wrapper():
    global render_html
    del render_html
    page = t'<div class = "x" >{name}</div>'
    render_html(page)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_use_installed_package_module_alias_inside_comprehension_shadow() {
    let dir = test_dir("installed-package-comprehension-shadow-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_html(template: Annotated[Template, "html"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"import typed_api

pages = [typed_api.render_html(t'<div class = "x" >{name}</div>') for typed_api in [{}]]
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_installed_package_module_alias_inside_comprehension_iterable() {
    let dir = test_dir("installed-package-comprehension-iterable-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"import typed_api

pages = [page for typed_api in [typed_api.render_yaml(t"name: bad: {name}")]]
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_use_installed_package_module_alias_when_shadowed_by_parameter() {
    let dir = test_dir("installed-package-parameter-shadowed-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"import typed_api as api

def wrapper(api):
    config = t"name: bad: {name}"
    api.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_use_installed_package_module_alias_when_shadowed_by_except_alias() {
    let dir = test_dir("installed-package-except-shadowed-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"import typed_api as api

try:
    pass
except Exception as api:
    config = t"name: bad: {name}"
    api.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_use_installed_package_direct_import_when_shadowed_by_assignment() {
    let dir = test_dir("installed-package-direct-import-shadowed-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_yaml

render_yaml = lambda template: template
config = t"name: bad: {name}"
render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_package_root_after_dotted_import_from_installed_package() {
    let dir = test_dir("installed-package-dotted-import-package-root-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &site_packages.join("typed_api").join("submodule.py"),
        "value = 1\n",
    );
    write_file(
        &dir.join("broken.py"),
        r#"import typed_api.submodule

config = t"name: bad: {name}"
typed_api.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_intermediate_package_after_dotted_import_from_installed_package() {
    let dir = test_dir("installed-package-dotted-import-intermediate-package-check");
    let site_packages = dir.join("site-packages");
    write_file(&site_packages.join("typed_api").join("__init__.py"), "");
    write_file(
        &site_packages
            .join("typed_api")
            .join("subpkg")
            .join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &site_packages
            .join("typed_api")
            .join("subpkg")
            .join("mod.py"),
        "value = 1\n",
    );
    write_file(
        &dir.join("broken.py"),
        r#"import typed_api.subpkg.mod

config = t"name: bad: {name}"
typed_api.subpkg.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_bind_package_root_after_aliased_dotted_import() {
    let dir = test_dir("installed-package-aliased-dotted-import-root-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &site_packages.join("typed_api").join("submodule.py"),
        "value = 1\n",
    );
    write_file(
        &dir.join("ok.py"),
        r#"import typed_api.submodule as api

config = t"name: bad: {name}"
typed_api.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_function_local_import_within_scope() {
    let dir = test_dir("installed-package-function-local-import-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"def outer():
    import typed_api
    config = t"name: bad: {name}"
    typed_api.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "yaml");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_function_local_from_import_within_scope() {
    let dir = test_dir("installed-package-function-local-from-import-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"def outer():
    from typed_api import render_yaml as render
    config = t"name: bad: {name}"
    render(config)
    render(t"name: bad: {name}")


def sibling():
    render(t"name: bad: {name}")


class Page:
    from typed_api import render_yaml
    body = render_yaml(t"name: bad: {name}")

    def method(self):
        return render_yaml(t"name: bad: {name}")
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let lines = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            assert_eq!(diagnostic["language"], "yaml");
            diagnostic["start_line"].as_u64().unwrap()
        })
        .collect::<Vec<_>>();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(lines, [3, 5, 14], "{stdout}");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_function_local_import_does_not_leak_to_module_scope() {
    let dir = test_dir("installed-package-function-local-import-no-leak-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_yaml(template: Annotated[Template, "yaml"]) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"def outer():
    import typed_api

config = t"name: bad: {name}"
typed_api.render_yaml(config)
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "ok.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["templates_scanned"], 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_nested_import_does_not_clobber_outer_installed_package_module_alias() {
    let dir = test_dir("installed-package-nested-import-check");
    let site_packages = dir.join("site-packages");
    write_file(
        &site_packages.join("typed_api").join("__init__.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_json(template: Annotated[Template, "json"]) -> object:
    return None
"#,
    );
    write_file(&site_packages.join("other.py"), "value = 1\n");
    write_file(
        &dir.join("broken.py"),
        r#"import typed_api as api

config = t"[1,,2]"
api.render_json(config)

def wrapper():
    import other as api
    return api
"#,
    );

    let output = run_check_with_pythonpath(
        &dir,
        &["check", "broken.py", "--format", "json"],
        Some(&site_packages),
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "json");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_html_raw_text_interpolation_via_reexported_annotation() {
    let dir = test_dir("html-reexported-raw-text");
    write_file(
        &dir.join("bindings.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_markup(template: Annotated[Template, "html"]) -> str:
    return ""
"#,
    );
    write_file(
        &dir.join("typed_api.py"),
        r#"from bindings import render_markup
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typed_api import render_markup as render_html_markup

css = "body { color: red; }"
page = t"<style>{css}</style>"

render_html_markup(page)
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("Interpolations are not allowed inside <style>")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_thtml_missing_required_component_props() {
    let dir = test_dir("thtml-missing-prop");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("missing required prop 'label'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_thtml_unexpected_component_props() {
    let dir = test_dir("thtml-unexpected-prop");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button label='Save' tone='info' />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-unexpected-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("does not accept prop 'tone'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_rule_config_ignore_removes_matching_diagnostics() {
    let dir = test_dir("rule-ignore");
    write_file(
        &dir.join("pyproject.toml"),
        r#"[tool.t-linter]
ignore = ["component-unexpected-prop"]
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button label='Save' tone='info' />"
"#,
    );

    let output = run_check(
        &dir,
        &[
            "check",
            "broken.py",
            "--format",
            "json",
            "--error-on-issues",
        ],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_rule_config_severity_rewrites_diagnostic_level() {
    let dir = test_dir("rule-severity");
    write_file(
        &dir.join("pyproject.toml"),
        r#"[tool.t-linter.severity]
component-missing-prop = "warning"
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py"]);
    let stdout = String::from_utf8(output.stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert!(stdout.contains("warning[component-missing-prop]"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_rule_config_per_file_ignores_only_matching_paths() {
    let dir = test_dir("rule-per-file-ignore");
    write_file(
        &dir.join("pyproject.toml"),
        r#"[tool.t-linter.per-file-ignores]
"tests/**" = ["component-unexpected-prop"]
"#,
    );
    let source = r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button label='Save' tone='info' />"
"#;
    write_file(&dir.join("tests/broken.py"), source);
    write_file(&dir.join("src/broken.py"), source);

    let output = run_check(&dir, &["check", ".", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["file"], "./src/broken.py");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_inline_suppression_ignores_template_diagnostics() {
    let dir = test_dir("inline-ignore");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"  # t-linter: ignore
"#,
    );

    let output = run_check(
        &dir,
        &[
            "check",
            "broken.py",
            "--format",
            "json",
            "--error-on-issues",
        ],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_inline_suppression_honors_rule_lists_and_ignores_string_literals() {
    let dir = test_dir("inline-ignore-rule-list");
    write_file(
        &dir.join("broken.py"),
        r##"from typing import Annotated
from string.templatelib import Template

note = "# t-linter: ignore"

def Button(*, label: str) -> object:
    return None

# t-linter: ignore[component-unexpected-prop]
template: Annotated[Template, "thtml"] = t"<Button label='Save' tone='info' />"

other: Annotated[Template, "html"] = t"<div><"
"##,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_thtml_component_prop_type_errors() {
    let dir = test_dir("thtml-prop-type");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, disabled: bool = False, count: int = 0) -> object:
    return None

template: Annotated[Template, "thtml"] = t"""
<Button disabled="yes" count="{count}" />
"""
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 2);
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["rule"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(rules.iter().all(|rule| rule == "component-prop-type-error"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_accepts_thtml_bool_props_and_kwargs_passthrough() {
    let dir = test_dir("thtml-bool-prop-ok");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, disabled: bool = False, **props) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button disabled tone='info' />"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_unresolved_thtml_components() {
    let dir = test_dir("thtml-unresolved-component");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "thtml"] = t"<MissingCard title='Hello' />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-unresolved");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_expands_static_thtml_spread_props() {
    let dir = test_dir("thtml-static-spread");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str, disabled: bool = False) -> object:
    return None

props = {"label": "Save", "disabled": "yes", "tone": "info"}

template: Annotated[Template, "thtml"] = t"<Button {props} />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 2);
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["rule"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(rules.contains(&"component-prop-type-error".to_string()));
    assert!(rules.contains(&"component-unexpected-prop".to_string()));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_thtml_component_props_via_import_alias_signature() {
    let dir = test_dir("thtml-import-alias-function");
    write_file(
        &dir.join("components.py"),
        r#"def Button(*, label: str, disabled: bool = False) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from components import Button as PrimaryButton

template: Annotated[Template, "thtml"] = t"<PrimaryButton disabled='yes' />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 2);
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["rule"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(rules.contains(&"component-missing-prop".to_string()));
    assert!(rules.contains(&"component-prop-type-error".to_string()));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_thtml_component_props_via_imported_function_signature() {
    let dir = test_dir("thtml-imported-function");
    write_file(
        &dir.join("components.py"),
        r#"def Button(*, label: str, disabled: bool = False) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from components import Button

template: Annotated[Template, "thtml"] = t"<Button disabled='yes' />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 2);
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["rule"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(rules.contains(&"component-missing-prop".to_string()));
    assert!(rules.contains(&"component-prop-type-error".to_string()));

    let _ = fs::remove_dir_all(dir);
}

/// A component is the binding of its name that is active where the template is
/// evaluated: an import until a later `def` rebinds the name, and in a function the module's
/// last binding.
#[test]
fn check_tdom_component_follows_the_active_binding() {
    let dir = test_dir("tdom-active-binding");
    write_file(
        &dir.join("components.py"),
        r#"def Button(*, label: str) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("page.py"),
        r#"from tdom import html
from components import Button

imported = html(t"<{Button} title='OK' />")


def render():
    return html(t"<{Button} title='OK' />")


def Button(*, title: str) -> object:
    return None


local = html(t"<{Button} title='OK' />")
broken = html(t"<{Button} label='OK' />")
"#,
    );

    let output = run_check(&dir, &["check", "page.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let mut diagnostics = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["start_line"].as_u64().unwrap(),
                diagnostic["rule"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    diagnostics.sort_unstable();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        diagnostics,
        [
            (4, "component-missing-prop"),
            (4, "component-unexpected-prop"),
            (16, "component-missing-prop"),
            (16, "component-unexpected-prop"),
        ],
        "{stdout}"
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_tdom_missing_required_props_via_direct_html_call() {
    let dir = test_dir("tdom-missing-prop");
    write_file(
        &dir.join("broken.py"),
        r#"from string.templatelib import Template
from tdom import html

def Button(*, label: str, disabled: bool = False, children: Template = t"") -> object:
    return None

page = html(t"<{Button} disabled />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("missing required prop 'label'")
    );

    let _ = fs::remove_dir_all(dir);
}

/// A component imported in a function is checked against its signature there; a sibling
/// function that does not import it has no signature to check against.
#[test]
fn check_reports_tdom_component_props_via_function_local_import() {
    let dir = test_dir("tdom-function-local-import");
    write_file(
        &dir.join("components.py"),
        r#"def Button(*, label: str, disabled: bool = False) -> object:
    return None
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from tdom import html


def page():
    from components import Button as PrimaryButton
    return html(t"<{PrimaryButton} disabled />")


def sibling():
    return html(t"<{PrimaryButton} disabled />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1, "{stdout}");
    assert_eq!(json["diagnostics"][0]["start_line"], 6);
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_unknown_tdom_props_without_kwargs() {
    let dir = test_dir("tdom-unknown-props");
    write_file(
        &dir.join("broken.py"),
        r#"from string.templatelib import Template
from tdom import html

def Button(*, label: str, children: Template = t"") -> object:
    return None

page = html(t"<{Button} label='Save' tone='info' />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-unexpected-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("does not accept prop 'tone'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_allows_unknown_tdom_props_with_kwargs() {
    let dir = test_dir("tdom-kwargs-props");
    write_file(
        &dir.join("ok.py"),
        r#"from string.templatelib import Template
from tdom import html

def Button(*, label: str, children: Template = t"", **attrs: object) -> object:
    return None

page = html(t"<{Button} label='Save' tone='info' />")
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_rejects_tdom_children_attribute() {
    let dir = test_dir("tdom-children-attribute");
    write_file(
        &dir.join("broken.py"),
        r#"from string.templatelib import Template
from tdom import html

def Panel(*, children: Template = t"", **attrs: object) -> object:
    return None

page = html(t"<{Panel} children='manual'>Body</{Panel}>")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-unexpected-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("reserves it for component children")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_tdom_dataclass_missing_required_props() {
    let dir = test_dir("tdom-dataclass-missing-prop");
    write_file(
        &dir.join("broken.py"),
        r#"from dataclasses import dataclass
from string.templatelib import Template
from typing_extensions import ClassVar
from tdom import html

@dataclass
class Card:
    title: str
    variant: str = "info"
    component_type: ClassVar[str] = "card"
    children: Template = t""

page = html(t"<{Card} variant='success' />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("missing required prop 'title'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_ignores_tdom_dataclass_fields_when_init_is_disabled() {
    let dir = test_dir("tdom-dataclass-init-false");
    write_file(
        &dir.join("ok.py"),
        r#"from dataclasses import dataclass
from tdom import html

@dataclass(init=False)
class Card:
    title: str

page = html(t"<{Card} />")
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_skips_tdom_dataclass_keyword_only_marker() {
    let dir = test_dir("tdom-dataclass-kw-only");
    write_file(
        &dir.join("broken.py"),
        r#"from dataclasses import KW_ONLY, dataclass
from string.templatelib import Template
from tdom import html

@dataclass
class Card:
    title: str
    _: KW_ONLY
    tone: str
    children: Template = t""

page = html(t"<{Card} title='Hello' />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("missing required prop 'tone'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_tdom_dataclass_init_var_inner_type() {
    let dir = test_dir("tdom-dataclass-init-var");
    write_file(
        &dir.join("broken.py"),
        r#"from dataclasses import InitVar, dataclass
from tdom import html

@dataclass
class Counter:
    count: InitVar[int]

page = html(t"<{Counter} count='many' />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-prop-type-error");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("count")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_allows_tdom_dataclass_defaulted_fields() {
    let dir = test_dir("tdom-dataclass-defaulted-fields");
    write_file(
        &dir.join("ok.py"),
        r#"from dataclasses import dataclass as component, field
from string.templatelib import Template
from tdom import html

@component(frozen=True)
class Card:
    title: str
    variant: str = field(default_factory=str)
    internal_id: str = field(init=False)
    children: Template = t""

page = html(t"<{Card} title='Hello' />")
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_tdom_props_via_reexported_dataclass_signature() {
    let dir = test_dir("tdom-reexported-dataclass");
    write_file(
        &dir.join("widgets.py"),
        r#"from dataclasses import dataclass
from string.templatelib import Template

@dataclass
class Card:
    title: str
    children: Template = t""
"#,
    );
    write_file(&dir.join("ui.py"), r#"from widgets import Card as Panel"#);
    write_file(
        &dir.join("broken.py"),
        r#"from tdom import html
from ui import Panel

page = html(t"<{Panel} />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_supports_explicit_tdom_annotations() {
    let dir = test_dir("tdom-annotated");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str, children: Template = t"") -> object:
    return None

template: Annotated[Template, "tdom"] = t"<{Button} />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_infers_tdom_via_svg_call() {
    let dir = test_dir("tdom-svg-call");
    write_file(
        &dir.join("broken.py"),
        r#"from tdom import svg

def Icon(*, label: str) -> object:
    return None

icon = svg(t"<{Icon} />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-missing-prop");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_rejects_tdom_components_that_require_positional_args() {
    let dir = test_dir("tdom-positional");
    write_file(
        &dir.join("broken.py"),
        r#"from tdom import html

def NeedsPositional(value, /, *, label: str = "ok") -> object:
    return None

page = html(t"<{NeedsPositional} />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-prop-type-error");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("requires positional arguments")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_rejects_tdom_components_backed_by_varargs_callables() {
    let dir = test_dir("tdom-varargs");
    write_file(
        &dir.join("broken.py"),
        r#"from tdom import html

def AcceptsVarArgs(*values: object, label: str = "ok") -> object:
    return None

page = html(t"<{AcceptsVarArgs} />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-prop-type-error");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("requires positional arguments")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_expands_tdom_data_attrs_before_kebab_normalization() {
    let dir = test_dir("tdom-data-attrs");
    write_file(
        &dir.join("broken.py"),
        r#"from string.templatelib import Template
from tdom import html

def Badge(*, data_user_id: int, children: Template = t"") -> object:
    return None

attrs = {"user-id": "wrong"}

page = html(t"<{Badge} data={attrs} />")
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["language"], "tdom");
    assert_eq!(json["diagnostics"][0]["rule"], "component-prop-type-error");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("data_user_id")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_thtml_component_props_via_reexported_class_signature() {
    let dir = test_dir("thtml-reexported-class");
    write_file(
        &dir.join("ui_impl.py"),
        r#"class Card:
    def __init__(self, *, title: str) -> None:
        self.title = title
"#,
    );
    write_file(
        &dir.join("ui.py"),
        r#"from ui_impl import Card
"#,
    );
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template
from ui import Card

template: Annotated[Template, "thtml"] = t"<Card title='Hello' tone='info' />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-unexpected-prop");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_rejects_inline_thtml_dict_spread_syntax() {
    let dir = test_dir("thtml-inline-spread");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str, disabled: bool = False) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button {{'label': 'Save', 'disabled': 'yes', 'tone': 'info'}} />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "embedded-parse-error");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_latest_static_spread_assignment_before_template() {
    let dir = test_dir("thtml-spread-reassignment");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

props = {"tone": "info"}
props = {"label": "Save"}

template: Annotated[Template, "thtml"] = t"<Button {props} />"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_unknown_thtml_spread_suppresses_missing_required_props() {
    let dir = test_dir("thtml-unknown-spread");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

template: Annotated[Template, "thtml"] = t"<Button {props} tone='info' />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-unexpected-prop");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_explicit_prop_after_spread_overrides_static_spread_value() {
    let dir = test_dir("thtml-spread-explicit-overrides");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str, disabled: bool = False) -> object:
    return None

props = {"label": "Save", "disabled": "yes"}

template: Annotated[Template, "thtml"] = t"<Button {props} disabled />"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_later_static_spread_overrides_earlier_explicit_prop() {
    let dir = test_dir("thtml-spread-overrides-explicit");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str, disabled: bool = False) -> object:
    return None

props = {"label": "Save", "disabled": "yes"}

template: Annotated[Template, "thtml"] = t"<Button disabled {props} />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-prop-type-error");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_accepts_typed_static_spread_values_for_bool_int_and_none() {
    let dir = test_dir("thtml-typed-static-spread");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str, disabled: bool = False, count: int = 0, subtitle: str | None = None) -> object:
    return None

props = {"label": "Save", "disabled": True, "count": 3, "subtitle": None}

template: Annotated[Template, "thtml"] = t"<Button {props} />"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_accepts_int_static_spread_values_for_float_props() {
    let dir = test_dir("thtml-float-from-int-spread");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Meter(*, ratio: float) -> object:
    return None

props = {"ratio": 1}

template: Annotated[Template, "thtml"] = t"<Meter {props} />"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_resolves_static_spread_bindings_in_the_nearest_scope() {
    let dir = test_dir("thtml-static-spread-scope");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

props = {"tone": "info"}

def render() -> None:
    props = {"label": "Save"}
    template: Annotated[Template, "thtml"] = t"<Button {props} />"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_prefers_static_spread_bindings_from_the_template_scope() {
    let dir = test_dir("thtml-scope-aware-spread");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

props = {"label": "Save"}

def helper() -> None:
    props = {"disabled": True}
    return None

template: Annotated[Template, "thtml"] = t"<Button {props} />"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_mixed_known_and_unknown_spreads_still_report_known_unexpected_props() {
    let dir = test_dir("thtml-known-and-unknown-spread");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Button(*, label: str) -> object:
    return None

known = {"tone": "info"}

template: Annotated[Template, "thtml"] = t"<Button {known} {dynamic} />"
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-unexpected-prop");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("does not accept prop 'tone'")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_unresolved_nested_component_without_flagging_known_siblings() {
    let dir = test_dir("thtml-nested-unresolved");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def Layout(*, children: str | None = None) -> object:
    return None

def Button(*, label: str) -> object:
    return None

template: Annotated[Template, "thtml"] = t"""
<Layout>
  <MissingCard />
  <Button label='Save' />
</Layout>
"""
"#,
    );

    let output = run_check(&dir, &["check", "broken.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "component-unresolved");
    assert!(
        json["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("MissingCard")
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_json_recurses_and_skips_default_excludes() {
    let dir = test_dir("json");
    write_file(
        &dir.join("src/ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "yaml"] = t"name: {value}"
"#,
    );
    write_file(
        &dir.join(".venv/ignored.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "json"] = t"{"name": ]}"
"#,
    );

    let output = run_check(&dir, &["check", ".", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["files_scanned"], 1);
    assert_eq!(json["summary"]["diagnostics"], 0);
    assert_eq!(json["summary"]["failed_files"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_github_outputs_annotations() {
    let dir = test_dir("github");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "toml"] = t"title ="
"#,
    );

    let output = run_check(
        &dir,
        &[
            "check",
            "broken.py",
            "--format",
            "github",
            "--error-on-issues",
        ],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(stdout.contains("::error file=broken.py"));
    assert!(stderr.contains("1 files scanned"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sarif_outputs_valid_results() {
    let dir = test_dir("sarif");
    write_file(
        &dir.join("broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "toml"] = t"title ="
"#,
    );

    let output = run_check(
        &dir,
        &[
            "check",
            "broken.py",
            "--format",
            "sarif",
            "--error-on-issues",
        ],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(json["version"], "2.1.0");
    assert_eq!(json["runs"][0]["tool"]["driver"]["name"], "t-linter");
    assert_eq!(
        json["runs"][0]["results"][0]["ruleId"],
        "embedded-parse-error"
    );
    assert_eq!(json["runs"][0]["results"][0]["level"], "error");
    assert_eq!(
        json["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["region"]["startLine"],
        4
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_sarif_outputs_empty_results_for_clean_files() {
    let dir = test_dir("sarif-empty");
    write_file(
        &dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "yaml"] = t"name: {value}"
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "sarif"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["runs"][0]["results"], serde_json::json!([]));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_file_read_errors_return_exit_code_two() {
    let dir = test_dir("read-error");
    let path = dir.join("invalid.py");
    fs::write(&path, b"\xff\xfe\xfd").unwrap();

    let output = run_check(&dir, &["check", "invalid.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(json["summary"]["failed_files"], 1);
    assert_eq!(json["diagnostics"][0]["rule"], "file-read-error");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_respects_pyproject_extend_exclude() {
    let dir = test_dir("pyproject-exclude");
    write_file(
        &dir.join("pyproject.toml"),
        r#"[tool.t-linter]
extend-exclude = ["generated"]
"#,
    );
    write_file(
        &dir.join("src/ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "yaml"] = t"name: {value}"
"#,
    );
    write_file(
        &dir.join("generated/broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );

    let output = run_check(&dir, &["check", ".", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["files_scanned"], 1);
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_infer_html_language_from_unknown_keyword_for_keyword_only_params() {
    let dir = test_dir("html-keyword-only-no-fallback");
    write_file(
        &dir.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_markup(*, template: Annotated[Template, "html"]) -> str:
    return ""
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_markup

page = t"<div><"

render_markup(markup=page)
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_does_not_infer_html_language_positionally_after_args_splat() {
    let dir = test_dir("html-varargs-keyword-only");
    write_file(
        &dir.join("typed_api.py"),
        r#"from typing import Annotated
from string.templatelib import Template

def render_markup(*args: object, template: Annotated[Template, "html"]) -> str:
    return ""
"#,
    );
    write_file(
        &dir.join("ok.py"),
        r#"from typed_api import render_markup

page = t"<div><"

render_markup(page)
"#,
    );

    let output = run_check(&dir, &["check", "ok.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_respects_t_linterignore() {
    let dir = test_dir("ignore-file");
    write_file(&dir.join(".t-linterignore"), "ignored.py\n");
    write_file(
        &dir.join("ignored.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );
    write_file(
        &dir.join("kept.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "yaml"] = t"name: {value}"
"#,
    );

    let output = run_check(&dir, &["check", ".", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["files_scanned"], 1);
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_uses_operand_root_config_outside_cwd() {
    let dir = test_dir("operand-root");
    let project = dir.join("project");
    let runner = dir.join("runner");
    fs::create_dir_all(&runner).unwrap();

    write_file(
        &project.join("pyproject.toml"),
        r#"[tool.t-linter]
extend-exclude = ["generated"]
"#,
    );
    write_file(
        &project.join("generated/broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );

    let output = run_check(
        &runner,
        &["check", project.to_str().unwrap(), "--format", "json"],
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["files_scanned"], 0);
    assert_eq!(json["summary"]["diagnostics"], 0);

    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn check_follows_explicit_symlink_file_operands() {
    let dir = test_dir("symlink-file");
    let real = dir.join("real.py");
    let link = dir.join("link.py");

    write_file(
        &real,
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );
    unix_fs::symlink(&real, &link).unwrap();

    let output = run_check(&dir, &["check", "link.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["files_scanned"], 1);
    assert_eq!(json["diagnostics"][0]["file"], "link.py");

    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn check_reports_descendants_under_symlink_directory_operand() {
    let dir = test_dir("symlink-dir");
    let real_dir = dir.join("real");
    let link_dir = dir.join("linkdir");

    write_file(
        &real_dir.join("sub/broken.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );
    unix_fs::symlink(&real_dir, &link_dir).unwrap();

    let output = run_check(&dir, &["check", "linkdir", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["files_scanned"], 1);
    assert_eq!(json["diagnostics"][0]["file"], "linkdir/sub/broken.py");

    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn check_uses_first_explicit_operand_for_duplicate_targets() {
    let dir = test_dir("duplicate-target");
    let real = dir.join("real.py");
    let link = dir.join("link.py");

    write_file(
        &real,
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "html"] = t"<div><"
"#,
    );
    unix_fs::symlink(&real, &link).unwrap();

    let output = run_check(&dir, &["check", "link.py", "real.py", "--format", "json"]);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(json["summary"]["files_scanned"], 1);
    assert_eq!(json["diagnostics"][0]["file"], "link.py");

    let _ = fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn check_reports_unreadable_nested_directory_with_nested_display_path() {
    let dir = test_dir("nested-read-error");
    let real_dir = dir.join("real");
    let link_dir = dir.join("linkdir");
    let unreadable = real_dir.join("sub");
    fs::create_dir_all(&unreadable).unwrap();
    write_file(
        &real_dir.join("ok.py"),
        r#"from typing import Annotated
from string.templatelib import Template

template: Annotated[Template, "yaml"] = t"name: {value}"
"#,
    );
    unix_fs::symlink(&real_dir, &link_dir).unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();

    let output = run_check(&dir, &["check", "linkdir", "--format", "json"]);
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o755)).unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    let json: serde_json::Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(json["summary"]["failed_files"], 1);
    assert_eq!(json["diagnostics"][0]["file"], "linkdir/sub");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn check_reports_invalid_explicit_non_python_files() {
    let dir = test_dir("invalid-explicit-non-python");
    write_file(&dir.join("notes.txt"), "not python\n");

    let output = run_check(&dir, &["check", "notes.txt"]);
    let stdout = String::from_utf8(output.stdout).unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(stdout.contains("notes.txt:1:1: error[file-read-error]"));
    assert!(stdout.contains("Explicit file operands must use the .py extension"));
    assert!(stdout.contains("1 files scanned"));
    assert!(stdout.contains("0 templates scanned"));
    assert!(stdout.contains("1 diagnostics"));
    assert!(stdout.contains("1 failed files"));

    let _ = fs::remove_dir_all(dir);
}
