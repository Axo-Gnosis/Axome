//! Model role candidates, borrowed from effective settings and the catalog:
//! the Settings editor's role slots, and the roles the Models picker and
//! `/model` completion offer.

use axome_protocol::{axo_settings::AxoSettings, chat::ChatModelCatalog};

/// `@default` is `defaultModel`, the selector every unset standard role inherits.
const DEFAULT_ROLE: &str = "default";
const DEFAULT_DESCRIPTION: &str = "Primary fallback model for chats and unset roles";

/// Built-in Axome model role slots that inherit `@default` while unset
/// (always shown in order; custom roles follow).
pub const STANDARD_ROLES: &[(&str, &str)] = &[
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
    /// `@default`, backed by `defaultModel`.
    Default,
    /// An inheritable built-in slot with its description.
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
            RoleKind::Default => DEFAULT_DESCRIPTION,
            RoleKind::Standard(desc) => desc,
            RoleKind::Custom => "Custom model role",
            RoleKind::Catalog => "Configured role",
        }
    }

    /// What to show in place of the target when `model` is `None`.
    pub fn missing_target(&self) -> &'static str {
        match self.kind {
            RoleKind::Default => "(not set)",
            RoleKind::Standard(_) => "(inherits @default)",
            RoleKind::Custom | RoleKind::Catalog => "(unresolved)",
        }
    }
}

fn is_reserved(name: &str) -> bool {
    name == DEFAULT_ROLE || STANDARD_ROLES.iter().any(|(std_name, _)| *std_name == name)
}

/// The Settings editor's slots: the inheritable standard roles then custom
/// settings roles, each with only its settings assignment. `@default` has its
/// own Default model row.
pub fn editor_roles(axo: &AxoSettings) -> impl Iterator<Item = RoleChoice<'_>> {
    standard_roles(axo, |_| None).chain(custom_roles(axo))
}

/// Roles offered for selection: `@default`, the standard slots, custom settings
/// roles, then catalog-only roles. Settings assignments win; unset `@default`
/// and standard slots fall back to the catalog's role of the same name.
pub fn selectable_roles<'a>(
    axo: &'a AxoSettings,
    catalog: Option<&'a ChatModelCatalog>,
) -> impl Iterator<Item = RoleChoice<'a>> {
    let catalog_roles = catalog.into_iter().flat_map(|cat| &cat.roles);
    let known = catalog_roles.clone();
    let from_catalog = move |name: &str| {
        known
            .clone()
            .find(|role| role.name == name)?
            .model
            .as_deref()
    };
    let default = RoleChoice {
        name: DEFAULT_ROLE,
        model: axo
            .default_model
            .as_deref()
            .or_else(|| from_catalog(DEFAULT_ROLE)),
        kind: RoleKind::Default,
    };
    let extras = catalog_roles
        .filter(|role| !is_reserved(&role.name) && !axo.model_roles.contains_key(&role.name))
        .map(|role| RoleChoice {
            name: &role.name,
            model: role.model.as_deref(),
            kind: RoleKind::Catalog,
        });
    std::iter::once(default)
        .chain(standard_roles(axo, from_catalog))
        .chain(custom_roles(axo))
        .chain(extras)
}

fn standard_roles<'a>(
    axo: &'a AxoSettings,
    fallback: impl Fn(&str) -> Option<&'a str> + 'a,
) -> impl Iterator<Item = RoleChoice<'a>> {
    STANDARD_ROLES.iter().map(move |&(name, desc)| RoleChoice {
        name,
        model: axo
            .model_roles
            .get(name)
            .map(String::as_str)
            .or_else(|| fallback(name)),
        kind: RoleKind::Standard(desc),
    })
}

fn custom_roles(axo: &AxoSettings) -> impl Iterator<Item = RoleChoice<'_>> {
    axo.model_roles
        .iter()
        .filter(|(name, _)| !is_reserved(name))
        .map(|(name, model)| RoleChoice {
            name,
            model: Some(model),
            kind: RoleKind::Custom,
        })
}
