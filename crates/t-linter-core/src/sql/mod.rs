pub mod catalog;
mod psycopg;
mod rules;

use std::path::Path;

use tree_sitter::Tree;
use tstring_syntax::InterpolationTypeRequirement;

use self::catalog::{CachedSqlCatalog, SqlCatalogQuery};
use crate::TemplateStringInfo;
use crate::lint::LintDiagnostic;
use crate::parser::{InterpolationInfo, ModuleContext};
use crate::project_config::SqlConfig;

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

    pub fn lint_rules(
        self,
        path: &Path,
        template: &TemplateStringInfo,
        tree: &Tree,
        module_context: &ModuleContext,
    ) -> Vec<LintDiagnostic> {
        match self {
            Self::Psycopg => psycopg::lint_rules(path, template, tree, module_context),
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

/// The library the template's call site names, else the configured one.
pub fn library_for(config: &SqlConfig, template: &TemplateStringInfo) -> Option<SqlLibrary> {
    template
        .library
        .as_deref()
        .or(config.library.as_deref())
        .and_then(SqlLibrary::from_name)
}
