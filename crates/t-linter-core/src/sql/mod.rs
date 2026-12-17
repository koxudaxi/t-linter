pub mod catalog;
mod psycopg;
mod rules;
mod sqlalchemy;

use std::path::Path;

use tstring_sql::{SlotKind, SqlDialect, SqlShape};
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
    Psycopg,
    SqlAlchemy,
}

impl SqlLibrary {
    /// The library a template's inferred `library` or `[tool.t-linter.sql] library` names.
    fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "psycopg" => Some(Self::Psycopg),
            "sqlalchemy" => Some(Self::SqlAlchemy),
            _ => None,
        }
    }

    /// The dialect the library's SQL always parses as, `None` when the application picks
    /// the database at runtime and `[tool.t-linter.sql] dialect` names it.
    fn dialect(self) -> Option<SqlDialect> {
        match self {
            // psycopg connects to PostgreSQL only.
            Self::Psycopg => Some(SqlDialect::PostgreSql),
            // The engine URL picks the database.
            Self::SqlAlchemy => None,
        }
    }

    /// What the library's templates are: psycopg executes a template as statements, while
    /// a SQLAlchemy `tstring()` may be executed or embedded in another construct as a
    /// clause, which the call does not show.
    fn shape(self) -> SqlShape {
        match self {
            Self::Psycopg => SqlShape::Statement,
            Self::SqlAlchemy => SqlShape::StatementOrClause,
        }
    }

    /// `statement_count` is `None` when the SQL did not parse.
    pub fn lint_rules(
        self,
        path: &Path,
        template: &TemplateStringInfo,
        statement_count: Option<usize>,
        module_context: &ModuleContext,
    ) -> Vec<LintDiagnostic> {
        match self {
            Self::Psycopg => psycopg::lint_rules(path, template, statement_count, module_context),
            Self::SqlAlchemy => {
                sqlalchemy::lint_rules(path, template, statement_count, module_context)
            }
        }
    }

    /// What the interpolation becomes in the SQL the library sends.
    pub fn slot_kind(
        self,
        interpolation: &InterpolationInfo,
        module_context: &ModuleContext,
    ) -> SlotKind {
        match self {
            Self::Psycopg => psycopg::slot_kind(interpolation),
            Self::SqlAlchemy => sqlalchemy::slot_kind(interpolation, module_context),
        }
    }

    pub fn interpolation_type_requirements(
        self,
        template: &TemplateStringInfo,
        config: &SqlConfig,
        catalog: Option<(&SqlCatalogQuery, &CachedSqlCatalog)>,
    ) -> Vec<InterpolationTypeRequirement> {
        match self {
            Self::Psycopg => psycopg::interpolation_type_requirements(template, config, catalog),
            // SQLAlchemy binds any Python value its driver adapts, and renders SQL elements.
            Self::SqlAlchemy => Vec::new(),
        }
    }

    /// Whether the library sends an interpolation to the server as a bound parameter, whose
    /// type the catalog describes; `None` when no catalog describes the library's SQL.
    pub fn catalog_parameter_test(self) -> Option<fn(&InterpolationInfo) -> bool> {
        match self {
            Self::Psycopg => Some(psycopg::is_server_parameter),
            // The engine URL picks the database at runtime.
            Self::SqlAlchemy => None,
        }
    }
}

/// Checks the SQL the template becomes and returns its statement count, `None` when a
/// fragment interpolation hides the statement's shape. A library decides what each
/// interpolation becomes; without one, every interpolation may be a value or a name.
/// A template `embedded` in an interpolation of another SQL template, such as
/// `tstring(t"SELECT 1 WHERE {tstring(t'a = 1')}")`, may be a clause of that SQL.
pub fn check_template(
    config: &SqlConfig,
    template: &TemplateStringInfo,
    library: Option<SqlLibrary>,
    module_context: &ModuleContext,
    embedded: bool,
) -> BackendResult<Option<usize>> {
    let dialect = library
        .and_then(SqlLibrary::dialect)
        .or_else(|| config.dialect.as_deref().and_then(|name| name.parse().ok()))
        .unwrap_or_default();
    // The parser numbers interpolations in template order.
    let slots = template
        .parts
        .iter()
        .filter_map(|part| match part {
            TemplatePart::Interpolation(interpolation) => {
                Some(library.map_or(SlotKind::Unknown, |library| {
                    library.slot_kind(interpolation, module_context)
                }))
            }
            TemplatePart::Static(_) => None,
        })
        .collect::<Vec<_>>();
    let shape = if embedded {
        SqlShape::StatementOrClause
    } else {
        library.map_or(SqlShape::Statement, SqlLibrary::shape)
    };
    tstring_sql::check_template_with_slots(&template.to_template_input(), dialect, &slots, shape)
}

/// The library the template's call site names, else the configured one.
pub fn library_for(config: &SqlConfig, template: &TemplateStringInfo) -> Option<SqlLibrary> {
    template
        .library
        .as_deref()
        .or(config.library.as_deref())
        .and_then(SqlLibrary::from_name)
}
