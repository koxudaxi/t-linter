pub mod catalog;
mod psycopg;
mod rules;

use std::path::Path;

use tstring_sql::{SlotKind, SqlDialect};
use tstring_syntax::{BackendResult, InterpolationTypeRequirement};

use self::catalog::{CachedSqlCatalog, SqlCatalogQuery};
use crate::lint::LintDiagnostic;
use crate::parser::{InterpolationInfo, ModuleContext};
use crate::project_config::SqlConfig;
use crate::{TemplatePart, TemplateStringInfo};

/// The library that runs a SQL template. It decides which lint rules, interpolation type
/// requirements and catalog parameters apply to the template.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlLibrary {
    Psycopg,
}

impl SqlLibrary {
    /// The library a template's inferred `library` or `[tool.t-linter.sql] library` names.
    fn from_name(name: &str) -> Option<Self> {
        name.eq_ignore_ascii_case("psycopg")
            .then_some(Self::Psycopg)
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
        }
    }

    /// What the interpolation becomes in the SQL the library sends.
    pub fn slot_kind(self, interpolation: &InterpolationInfo) -> SlotKind {
        match self {
            Self::Psycopg => psycopg::slot_kind(interpolation),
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
        }
    }

    /// Whether the library sends the interpolation to the server as a bound parameter,
    /// whose type the catalog describes.
    pub fn is_server_parameter(self, interpolation: &InterpolationInfo) -> bool {
        match self {
            Self::Psycopg => psycopg::is_server_parameter(interpolation),
        }
    }
}

/// Checks the SQL the template becomes and returns its statement count, `None` when a
/// fragment interpolation hides the statement's shape. A library decides what each
/// interpolation becomes; without one, every interpolation may be a value or a name.
pub fn check_template(
    config: &SqlConfig,
    template: &TemplateStringInfo,
    library: Option<SqlLibrary>,
) -> BackendResult<Option<usize>> {
    let dialect = match library {
        // psycopg connects to PostgreSQL only.
        Some(SqlLibrary::Psycopg) => SqlDialect::PostgreSql,
        None => config
            .dialect
            .as_deref()
            .and_then(|name| name.parse().ok())
            .unwrap_or_default(),
    };
    // The parser numbers interpolations in template order.
    let slots = template
        .parts
        .iter()
        .filter_map(|part| match part {
            TemplatePart::Interpolation(interpolation) => {
                Some(library.map_or(SlotKind::Unknown, |library| {
                    library.slot_kind(interpolation)
                }))
            }
            TemplatePart::Static(_) => None,
        })
        .collect::<Vec<_>>();
    tstring_sql::check_template_with_slots(&template.to_template_input(), dialect, &slots)
}

/// The library the template's call site names, else the configured one.
pub fn library_for(config: &SqlConfig, template: &TemplateStringInfo) -> Option<SqlLibrary> {
    template
        .library
        .as_deref()
        .or(config.library.as_deref())
        .and_then(SqlLibrary::from_name)
}
