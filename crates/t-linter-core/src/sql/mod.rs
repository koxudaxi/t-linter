pub mod catalog;
mod psycopg;
mod rules;
mod sqlalchemy;

use std::path::Path;

use tstring_sql::{ParsedSql, SlotKind, SqlDialect, SqlShape};
use tstring_syntax::{BackendResult, InterpolationTypeRequirement};

use self::catalog::{CachedSqlCatalog, SqlCatalogQuery};
use crate::lint::LintDiagnostic;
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
    /// the database at runtime and `[tool.t-linter.sql] dialect` names it.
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

    /// `parsed` is `None` when the SQL did not parse.
    pub fn lint_rules(
        self,
        path: &Path,
        config: &SqlConfig,
        template: &TemplateStringInfo,
        parsed: Option<&ParsedSql>,
        module_context: &ModuleContext,
    ) -> Vec<LintDiagnostic> {
        match self {
            Self::Psycopg {
                server_params,
                runs,
            } => psycopg::lint_rules(path, template, parsed, module_context, server_params, runs),
            Self::SqlAlchemy => sqlalchemy::lint_rules(
                path,
                dialect(config, Some(self)),
                template,
                parsed,
                module_context,
            ),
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

/// Checks the SQL the template becomes and returns what its parse shows, `None` when a
/// fragment interpolation hides the statement's shape. A library decides what each
/// interpolation becomes; without one, every interpolation may be a value or a name.
pub fn check_template(
    config: &SqlConfig,
    template: &TemplateStringInfo,
    library: Option<SqlLibrary>,
) -> BackendResult<Option<ParsedSql>> {
    let dialect = dialect(config, library);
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

/// The dialect a template's SQL parses as: the library's, else the configured one.
fn dialect(config: &SqlConfig, library: Option<SqlLibrary>) -> SqlDialect {
    library
        .and_then(SqlLibrary::dialect)
        .or_else(|| config.dialect.as_deref().and_then(|name| name.parse().ok()))
        .unwrap_or_default()
}

/// The library the template's call site names, else the configured one.
pub fn library_for(config: &SqlConfig, template: &TemplateStringInfo) -> Option<SqlLibrary> {
    template
        .library
        .as_deref()
        .or(config.library.as_deref())
        .and_then(SqlLibrary::from_name)
}
