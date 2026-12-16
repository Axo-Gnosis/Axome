//! Model role candidates, borrowed from effective settings and the catalog:
//! the Settings editor's role slots, and the roles the Models picker and
//! `/model` completion offer.

use axome_protocol::{axo_settings::AxoSettings, chat::ChatModelCatalog};

/// Built-in Axome model role slots (always shown in order; custom roles follow).
pub const STANDARD_ROLES: &[(&str, &str)] = &[
    (
        "default",
        "Primary fallback model for chats and unset roles",
    ),
    ("reason", "Reasoning/planning modes (/plan, /research)"),
    ("work", "Bundled `task` subagent for implementation work"),
    (
        "dash",
        "Fast exploration (`scout` subagent, grounded fallback)",
    ),
    ("conduct", "Orchestration (`orchestrate` keyword)"),
    ("memory", "Background long-term memory capture writer"),
];

/// Where a role comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleKind {
    /// A built-in slot with its description.
    Standard(&'static str),
    /// A custom role assigned in settings.
    Custom,
    /// A role only the model catalog knows.
    Catalog,
}

/// One `@role` candidate and the selector it currently resolves to.
#[derive(Debug, Clone, Copy)]
pub struct RoleChoice<'a> {
    pub name: &'a str,
    pub model: Option<&'a str>,
    pub kind: RoleKind,
}

impl RoleChoice<'_> {
    /// The picker's description of this role.
    pub fn description(&self) -> &'static str {
        match self.kind {
            RoleKind::Standard(desc) => desc,
            RoleKind::Custom => "Custom model role",
            RoleKind::Catalog => "Configured role",
        }
    }
}

fn is_standard(name: &str) -> bool {
    STANDARD_ROLES.iter().any(|(std_name, _)| *std_name == name)
}

/// The Settings editor's slots: standard roles then custom settings roles,
/// each with only its settings assignment.
pub fn editor_roles(axo: &AxoSettings) -> impl Iterator<Item = RoleChoice<'_>> {
    roles(axo, None)
}

/// Roles offered for selection: settings assignments win, unset standard
/// slots fall back to the catalog, then catalog-only roles follow.
pub fn selectable_roles<'a>(
    axo: &'a AxoSettings,
    catalog: Option<&'a ChatModelCatalog>,
) -> impl Iterator<Item = RoleChoice<'a>> {
    let catalog_only = catalog
        .into_iter()
        .flat_map(|cat| &cat.roles)
        .filter(|role| !is_standard(&role.name) && !axo.model_roles.contains_key(&role.name))
        .map(|role| RoleChoice {
            name: &role.name,
            model: role.model.as_deref(),
            kind: RoleKind::Catalog,
        });
    roles(axo, catalog).chain(catalog_only)
}

fn roles<'a>(
    axo: &'a AxoSettings,
    fallback: Option<&'a ChatModelCatalog>,
) -> impl Iterator<Item = RoleChoice<'a>> {
    let standard = STANDARD_ROLES.iter().map(move |&(name, desc)| RoleChoice {
        name,
        model: axo.model_roles.get(name).map(String::as_str).or_else(|| {
            fallback?
                .roles
                .iter()
                .find(|role| role.name == name)?
                .model
                .as_deref()
        }),
        kind: RoleKind::Standard(desc),
    });
    let custom = axo
        .model_roles
        .iter()
        .filter(|(name, _)| !is_standard(name))
        .map(|(name, model)| RoleChoice {
            name,
            model: Some(model),
            kind: RoleKind::Custom,
        });
    standard.chain(custom)
}
