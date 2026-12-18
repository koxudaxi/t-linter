pub mod catalog;
mod psycopg;
mod rules;
mod sqlalchemy;

use std::path::Path;

use tstring_sql::{ParsedSql, SlotKind, SqlDialect, SqlShape};
use tstring_syntax::{BackendResult, InterpolationTypeRequirement};

use self::catalog::{CachedSqlCatalog, SqlCatalogQuery};
use crate::lint::{LintDiagnostic, LintSeverity};
use crate::parser::{InterpolationInfo, ModuleContext};
use crate::project_config::SqlConfig;
use crate::{TemplatePart, TemplateStringInfo};

/// The library that runs a SQL template. It decides the dialect, lint rules, interpolation
/// type requirements and catalog parameters that apply to the template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlLibrary {
    /// psycopg sends values as server parameters from `execute()`, and writes them into the
    /// SQL as literals in `sql.as_string()` and `sql.as_bytes()`, which run nothing, and in
    /// a `ClientCursor`'s `execute()`, which runs it.
    Psycopg {
        server_params: bool,
        runs: bool,
    },
    SqlAlchemy,
}

impl SqlLibrary {
    /// The library a template's inferred `library` or `[tool.t-linter.sql] library` names.
    fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "psycopg" => Some(Self::Psycopg {
                server_params: true,
                runs: true,
            }),
            "psycopg.sql" => Some(Self::Psycopg {
                server_params: false,
                runs: false,
            }),
            "psycopg.clientcursor" => Some(Self::Psycopg {
                server_params: false,
                runs: true,
            }),
            "sqlalchemy" => Some(Self::SqlAlchemy),
            _ => None,
        }
    }

    /// The dialect the library's SQL always parses as, `None` when the application picks
    /// the database at runtime.
    fn dialect(self) -> Option<SqlDialect> {
        match self {
            // psycopg connects to PostgreSQL only.
            Self::Psycopg { .. } => Some(SqlDialect::PostgreSql),
            // The engine URL picks the database.
            Self::SqlAlchemy => None,
        }
    }

    /// What the library's templates are: psycopg executes a template as statements, while
    /// a SQLAlchemy `tstring()` may be executed or embedded in another construct as a
    /// clause, which the call does not show.
    fn shape(self) -> SqlShape {
        match self {
            Self::Psycopg { .. } => SqlShape::Statement,
            Self::SqlAlchemy => SqlShape::StatementOrClause,
        }
    }

    /// The library's findings in the SQL the template becomes in `dialect`, which `parsed`
    /// shows; `parsed` is `None` when the SQL did not parse.
    pub fn lint_rules(
        self,
        path: &Path,
        dialect: SqlDialect,
        template: &TemplateStringInfo,
        parsed: Option<&ParsedSql>,
        module_context: &ModuleContext,
    ) -> Vec<LintDiagnostic> {
        match self {
            Self::Psycopg {
                server_params,
                runs,
            } => psycopg::lint_rules(path, template, parsed, module_context, server_params, runs),
            Self::SqlAlchemy => {
                sqlalchemy::lint_rules(path, dialect, template, parsed, module_context)
            }
        }
    }

    /// What the interpolation becomes in the SQL the library sends in `dialect`.
    pub fn slot_kind(self, interpolation: &InterpolationInfo, dialect: SqlDialect) -> SlotKind {
        match self {
            Self::Psycopg { server_params, .. } => psycopg::slot_kind(interpolation, server_params),
            Self::SqlAlchemy => sqlalchemy::slot_kind(interpolation, dialect),
        }
    }

    pub fn interpolation_type_requirements(
        self,
        template: &TemplateStringInfo,
        config: &SqlConfig,
        catalog: Option<(&SqlCatalogQuery, &CachedSqlCatalog)>,
    ) -> Vec<InterpolationTypeRequirement> {
        match self {
            Self::Psycopg { .. } => {
                psycopg::interpolation_type_requirements(template, config, catalog)
            }
            // SQLAlchemy binds any Python value its driver adapts, and renders SQL elements.
            Self::SqlAlchemy => Vec::new(),
        }
    }

    /// Whether the library sends an interpolation to the server as a bound parameter, whose
    /// type the catalog describes; `None` when no catalog describes the library's SQL.
    pub fn catalog_parameter_test(self) -> Option<fn(&InterpolationInfo) -> bool> {
        match self {
            // `sql.as_string()` sends nothing to the server.
            Self::Psycopg { server_params, .. } => {
                server_params.then_some(psycopg::is_server_parameter)
            }
            // The engine URL picks the database at runtime.
            Self::SqlAlchemy => None,
        }
    }
}

/// Checks the SQL the template becomes in `dialect` and returns what its parse shows,
/// `None` when a fragment interpolation hides the statement's shape. A library decides
/// what each interpolation becomes; without one, every interpolation may be a value or a
/// name.
pub fn check_template(
    template: &TemplateStringInfo,
    library: Option<SqlLibrary>,
    dialect: SqlDialect,
) -> BackendResult<Option<ParsedSql>> {
    // The parser numbers interpolations in template order.
    let slots = template
        .parts
        .iter()
        .filter_map(|part| match part {
            TemplatePart::Interpolation(interpolation) => {
                Some(library.map_or(SlotKind::Unknown, |library| {
                    library.slot_kind(interpolation, dialect)
                }))
            }
            TemplatePart::Static(_) => None,
        })
        .collect::<Vec<_>>();
    let shape = library.map_or(SqlShape::Statement, SqlLibrary::shape);
    tstring_sql::check_template_with_slots(&template.to_template_input(), dialect, &slots, shape)
}

/// The dialects a template's SQL is checked in, one for each database it may run on. The
/// most specific source decides: the library's dialect, as psycopg's PostgreSQL, else the
/// dialects the template's marker names, else the database a `<expr>.dialect.name`
/// comparison around it selects, else the configured dialects, else the generic one. A
/// name t-linter does not know selects nothing.
pub fn template_dialects(
    config: &SqlConfig,
    template: &TemplateStringInfo,
    library: Option<SqlLibrary>,
) -> Vec<SqlDialect> {
    if let Some(dialect) = library.and_then(SqlLibrary::dialect) {
        return vec![dialect];
    }
    let known = |names: &[String]| {
        let mut dialects = Vec::new();
        for dialect in names.iter().filter_map(|name| name.parse().ok()) {
            if !dialects.contains(&dialect) {
                dialects.push(dialect);
            }
        }
        dialects
    };
    let marker = known(&template.marker_dialects);
    if !marker.is_empty() {
        return marker;
    }
    if let Some(dialect) = template
        .branch_dialect
        .as_deref()
        .and_then(sqlalchemy_dialect)
    {
        return vec![dialect];
    }
    let configured = config.dialect.as_deref().map(known).unwrap_or_default();
    if !configured.is_empty() {
        return configured;
    }
    vec![SqlDialect::Generic]
}

/// The dialect of the database that SQLAlchemy names `name` in `dialect.name`, where
/// MariaDB has its own name.
fn sqlalchemy_dialect(name: &str) -> Option<SqlDialect> {
    if name.eq_ignore_ascii_case("mariadb") {
        return Some(SqlDialect::MySql);
    }
    name.parse().ok()
}

/// One template's diagnostics from each of its dialects, in the template's dialect order,
/// as one list. A finding that several dialects report, by rule and range, is reported
/// once, as the most severe of them. A finding that only some of the dialects report
/// names their databases first, as in `SQLite: ...`.
pub fn merge_dialect_diagnostics(
    per_dialect: Vec<(SqlDialect, Vec<LintDiagnostic>)>,
) -> Vec<LintDiagnostic> {
    let dialect_count = per_dialect.len();
    if dialect_count == 1 {
        return per_dialect
            .into_iter()
            .flat_map(|(_, found)| found)
            .collect();
    }
    let mut findings: Vec<(LintDiagnostic, Vec<SqlDialect>)> = Vec::new();
    for (dialect, diagnostics) in per_dialect {
        for diagnostic in diagnostics {
            let same = findings.iter_mut().find(|(found, _)| {
                found.rule == diagnostic.rule
                    && (
                        found.start_line,
                        found.start_column,
                        found.end_line,
                        found.end_column,
                    ) == (
                        diagnostic.start_line,
                        diagnostic.start_column,
                        diagnostic.end_line,
                        diagnostic.end_column,
                    )
            });
            match same {
                Some((found, dialects)) => {
                    if !dialects.contains(&dialect) {
                        dialects.push(dialect);
                    }
                    if diagnostic.severity == LintSeverity::Error
                        && found.severity != LintSeverity::Error
                    {
                        *found = diagnostic;
                    }
                }
                None => findings.push((diagnostic, vec![dialect])),
            }
        }
    }
    findings
        .into_iter()
        .map(|(mut diagnostic, dialects)| {
            if dialects.len() < dialect_count {
                let databases = dialects
                    .iter()
                    .map(|dialect| dialect.database_name())
                    .collect::<Vec<_>>()
                    .join(", ");
                diagnostic.message = format!("{databases}: {}", diagnostic.message);
            }
            diagnostic
        })
        .collect()
}

/// The library the template's call site names, else the configured one.
pub fn library_for(config: &SqlConfig, template: &TemplateStringInfo) -> Option<SqlLibrary> {
    template
        .library
        .as_deref()
        .or(config.library.as_deref())
        .and_then(SqlLibrary::from_name)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn diagnostic(
        rule: &str,
        column: usize,
        severity: LintSeverity,
        message: &str,
    ) -> LintDiagnostic {
        LintDiagnostic {
            rule: rule.to_string(),
            severity,
            language: Some("sql".to_string()),
            message: message.to_string(),
            file: PathBuf::from("query.py"),
            start_line: 1,
            start_column: column,
            end_line: 1,
            end_column: column + 1,
            expected_type: None,
            found_type: None,
            schema_pointer: None,
            source_of_truth: None,
            suggested_edits: Vec::new(),
        }
    }

    #[test]
    fn merged_dialect_diagnostics_name_the_databases_that_report_them() {
        use LintSeverity::{Error, Warning};
        let quotes =
            |severity, message| diagnostic("sql-interpolation-in-quotes", 5, severity, message);
        let parse = |column, message| diagnostic("embedded-parse-error", column, Error, message);
        let one = vec![(SqlDialect::Sqlite, vec![parse(3, "a"), parse(3, "b")])];

        // One dialect's diagnostics stay as they are.
        assert_eq!(merge_dialect_diagnostics(one.clone()), one[0].1);
        assert_eq!(
            merge_dialect_diagnostics(vec![
                (
                    SqlDialect::PostgreSql,
                    vec![
                        quotes(Warning, "warns"),
                        parse(3, "postgresql"),
                        parse(9, "both")
                    ]
                ),
                (
                    SqlDialect::MySql,
                    vec![quotes(Warning, "warns"), parse(9, "both")]
                ),
                (
                    SqlDialect::Sqlite,
                    vec![
                        quotes(Error, "fails"),
                        parse(3, "sqlite"),
                        parse(7, "sqlite only")
                    ]
                ),
            ]),
            [
                quotes(Error, "fails"),
                parse(3, "PostgreSQL, SQLite: postgresql"),
                parse(9, "PostgreSQL, MySQL: both"),
                parse(7, "SQLite: sqlite only"),
            ]
        );
    }
}
