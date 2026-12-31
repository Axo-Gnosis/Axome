use std::path::Path;
use std::sync::LazyLock;

use axo::context::skills::Skill;
use axo::{AgentSpec, Diagnostic, KeywordSpec, ModeSpec};

use crate::errors::ApiError;

const UI_MOCKUP_SKILL_MD: &str = include_str!("bundled/skills/ui-mockup/SKILL.md");

fn frontmatter_field(markdown: &str, key: &str) -> Option<String> {
    let rest = markdown.strip_prefix("---\n")?;
    let (head, _) = rest.split_once("\n---\n")?;
    let prefix = format!("{key}:");
    head.lines().find_map(|line| {
        let value = line.strip_prefix(&prefix)?.trim().trim_matches('"');
        (!value.is_empty()).then(|| value.to_owned())
    })
}

/// Writes bundled skill files under `<cache_dir>/skills/` when missing or changed, and returns
/// their `axo::Skill` descriptors so `skill://<name>` can read them from disk.
pub(super) fn ensure_bundled_skills(cache_dir: &Path) -> Result<Vec<Skill>, ApiError> {
    let entries: &[(&str, &str)] = &[("ui-mockup", UI_MOCKUP_SKILL_MD)];
    let mut skills = Vec::with_capacity(entries.len());
    for &(name, markdown) in entries {
        let description = frontmatter_field(markdown, "description")
            .unwrap_or_else(|| panic!("bundled skill {name} is missing a description"));
        let dir = cache_dir.join("skills").join(name);
        let path = dir.join("SKILL.md");
        let stale = std::fs::read_to_string(&path)
            .map(|existing| existing != markdown)
            .unwrap_or(true);
        if stale {
            std::fs::create_dir_all(&dir).map_err(|error| {
                ApiError::Io(format!(
                    "prepare bundled skill dir {}: {error}",
                    dir.display()
                ))
            })?;
            std::fs::write(&path, markdown).map_err(|error| {
                ApiError::Io(format!("write bundled skill {}: {error}", path.display()))
            })?;
        }
        skills.push(Skill {
            name: name.into(),
            description,
            path,
            disable_model_invocation: false,
            argument_hint: None,
            origin: Some("axome".into()),
        });
    }
    Ok(skills)
}

fn parse_bundled<T>(
    kind: &str,
    name: &str,
    markdown: &str,
    parse: impl FnOnce(&str, &str) -> (Option<T>, Vec<Diagnostic>),
) -> T {
    let (spec, diagnostics) = parse(name, markdown);
    assert!(
        diagnostics.is_empty(),
        "bundled {kind} {name} had diagnostics: {diagnostics:?}"
    );
    spec.unwrap_or_else(|| panic!("invalid bundled {kind} {name}"))
}

static BUNDLED_AGENTS: LazyLock<Vec<AgentSpec>> = LazyLock::new(|| {
    let agent = |name, markdown| parse_bundled("agent", name, markdown, AgentSpec::parse);
    vec![
        agent("scout", include_str!("bundled/agents/scout.md")),
        agent("task", include_str!("bundled/agents/task.md")),
    ]
});

static BUNDLED_KEYWORDS: LazyLock<Vec<KeywordSpec>> = LazyLock::new(|| {
    vec![parse_bundled(
        "keyword",
        "orchestrate",
        include_str!("bundled/keywords/orchestrate.md"),
        KeywordSpec::parse,
    )]
});

static BUNDLED_MODES: LazyLock<Vec<ModeSpec>> = LazyLock::new(|| {
    let mode = |name, markdown| parse_bundled("mode", name, markdown, ModeSpec::parse);
    vec![
        mode("plan", include_str!("bundled/modes/plan.md")),
        mode(
            "plan:roadmap",
            include_str!("bundled/modes/plan/roadmap.md"),
        ),
        mode("plan:step", include_str!("bundled/modes/plan/step.md")),
        mode("research", include_str!("bundled/modes/research.md")),
        mode(
            "axome:background",
            include_str!("bundled/modes/background.md"),
        ),
    ]
});

pub(super) fn agents() -> &'static [AgentSpec] {
    &BUNDLED_AGENTS
}

pub(super) fn keywords() -> &'static [KeywordSpec] {
    &BUNDLED_KEYWORDS
}

pub(super) fn modes() -> &'static [ModeSpec] {
    &BUNDLED_MODES
}

/// Prompt sections every session gets: what Axome's chat shows.
pub(super) fn sections() -> Vec<(String, Option<String>)> {
    vec![(
        "axome".into(),
        Some(include_str!("bundled/sections/axome.md").trim().to_owned()),
    )]
}

pub(super) fn definitions(modes: Vec<ModeSpec>, skills: Vec<Skill>) -> axo::Definitions {
    axo::Definitions {
        agents: agents().to_vec(),
        modes,
        keywords: keywords().to_vec(),
        skills,
        ..Default::default()
    }
}

/// The catalog for `root`, with the bundled agents, modes, keywords and skills as the base layer.
pub(super) fn catalog(
    engine: &super::engine::Engine,
    root: &Path,
    access: axo::ProjectAccess,
) -> Result<axo::Catalog, ApiError> {
    engine
        .axo
        .catalog(
            root,
            Some(access),
            &definitions(modes().to_vec(), engine.bundled_skills.clone()),
        )
        .map_err(super::axo_error)
}

/// The bundled modes for a session, with host paths filled in.
pub(super) fn session_modes(
    plans_dir: &str,
    backgrounds_dir: &Path,
    settings_path: &Path,
) -> Vec<ModeSpec> {
    let plans_dir = plans_dir.trim_end_matches('/');
    let backgrounds_dir = backgrounds_dir.to_string_lossy();
    let settings_path = settings_path.to_string_lossy();
    modes()
        .iter()
        .cloned()
        .map(|mut mode| {
            mode.body = mode
                .body
                .replace("{{plansDir}}", plans_dir)
                .replace("{{backgroundsDir}}", &backgrounds_dir)
                .replace("{{settingsPath}}", &settings_path);
            mode
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn session_modes_fill_every_placeholder() {
        let modes = super::session_modes(
            "docs/plans/",
            Path::new("/tmp/axome/backgrounds"),
            Path::new("/tmp/axome/settings.jsonc"),
        );
        let step = modes.iter().find(|mode| mode.name == "plan:step").unwrap();
        assert!(
            step.body.contains("`docs/plans/<name>/roadmap.md`"),
            "{}",
            step.body
        );
        let bg = modes
            .iter()
            .find(|mode| mode.name == "axome:background")
            .unwrap();
        assert!(bg.body.contains("/tmp/axome/backgrounds"), "{}", bg.body);
        assert!(bg.body.contains("/tmp/axome/settings.jsonc"), "{}", bg.body);
        assert!(super::super::convert::mode_is_hidden(bg));
        assert!(!super::super::convert::mode_is_hidden(step));
        assert!(modes.iter().all(|mode| !mode.body.contains("{{")));
    }
}
