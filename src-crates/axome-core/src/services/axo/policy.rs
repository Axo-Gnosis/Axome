//! Translate Providers checkboxes and regex rules to the single global settings layer.
use axo_ai::{ModelFilter, ModelPattern, ModelRules, ProviderRules};
use axome_protocol::{
    axo::{
        AxoModelLock, AxoModelRuleOp, AxoModelRulePreview, AxoModelRuleSide, AxoProviderModel,
        POLICY_ORIGIN,
    },
    axo_settings::{AxoModelPolicy, AxoModelPolicyRules},
};

use crate::errors::ApiError;

/// Ticks or unticks `target`, a provider or one of its `models`. A tick only ever edits the
/// `block` list: unticking adds the entry, ticking removes it.
pub(crate) fn set(
    policy: &mut AxoModelPolicy,
    provider: &str,
    provider_blockers: &[String],
    models: &[AxoProviderModel],
    target: &str,
    enabled: bool,
) -> Result<(), ApiError> {
    let whole = provider == target;
    let blockers = if whole {
        provider_blockers
    } else {
        let row = models
            .iter()
            .find(|row| row.selector == target)
            .ok_or_else(|| ApiError::InvalidArgument(format!("Unknown model {target}")))?;
        // The caller's row may predate a rule saved since; judge against these settings.
        if let Some(lock) = Locks::new(policy)?.lock(provider, &row.id) {
            let reason = match lock {
                AxoModelLock::Blocked => "blocked by a rule",
                AxoModelLock::Excluded => "excluded by an allow rule",
                AxoModelLock::Foreign => "blocked by another policy",
            };
            return Err(ApiError::InvalidArgument(format!("{target} is {reason}")));
        }
        &row.blocked_by
    };
    if enabled {
        if let Some(origin) = blockers.iter().find(|origin| *origin != POLICY_ORIGIN) {
            return Err(ApiError::InvalidArgument(format!(
                "{target} is blocked by {origin}"
            )));
        }
    }
    let prefix = format!("{provider}/");
    let outside_provider = |entry: &String| entry != provider && !entry.starts_with(&prefix);
    let block = &mut policy.block;
    if whole {
        block.retain(outside_provider);
        if !enabled {
            block.push(provider.to_owned());
        }
    } else if block.iter().any(|entry| entry == provider) {
        // Lifting a provider block for just one model leaves all its siblings blocked.
        if enabled {
            block.retain(outside_provider);
            block.extend(
                models
                    .iter()
                    .filter(|row| row.selector != target)
                    .map(|row| row.selector.clone()),
            );
        }
    } else {
        block.retain(|entry| entry != target);
        if !enabled {
            block.push(target.to_owned());
        }
    }
    Ok(())
}

/// Validates a policy before it is written: its ticks and regex rules must compile in axo.
pub(crate) fn validate(policy: &AxoModelPolicy) -> Result<(), ApiError> {
    rules(policy)
        .validate()
        .map_err(|error| ApiError::InvalidArgument(format!("axo.modelPolicy: {error}")))
}

fn regexes(list: &[String]) -> Vec<ModelPattern> {
    list.iter().cloned().map(ModelPattern::Regex).collect()
}

/// Translates Axome's ticks and global/per-provider regex rules into one `ModelRules`. Ticks
/// are exact literal blocks; a nonempty regex allow list restricts its scope to its matches;
/// blocks always veto.
pub(crate) fn rules(policy: &AxoModelPolicy) -> ModelRules {
    let providers = policy
        .rules
        .providers
        .iter()
        .map(|(provider, list)| {
            let rules = ProviderRules {
                allow: (!list.allow.is_empty()).then(|| regexes(&list.allow)),
                block: regexes(&list.block),
            };
            (provider.clone(), rules)
        })
        .collect();
    let mut block: Vec<_> = policy
        .block
        .iter()
        .cloned()
        .map(ModelPattern::Literal)
        .collect();
    block.extend(regexes(&policy.rules.block));
    ModelRules {
        allow: (!policy.rules.allow.is_empty()).then(|| regexes(&policy.rules.allow)),
        block,
        providers,
    }
}

/// Which models a tick cannot change under one policy: those the regex rules hide on their
/// own, since a tick can only block.
pub(crate) struct Locks {
    /// The regex rules without any tick.
    rules: ModelFilter,
    /// Only the block regexes, to tell a block from an allow list that excludes.
    blocks: ModelFilter,
}

impl Locks {
    pub(crate) fn new(policy: &AxoModelPolicy) -> Result<Self, ApiError> {
        let compile = |rules: AxoModelPolicyRules| {
            let policy = AxoModelPolicy {
                rules,
                ..Default::default()
            };
            self::rules(&policy)
                .compile()
                .map_err(|error| ApiError::InvalidArgument(error.to_string()))
        };
        let mut blocks = policy.rules.clone();
        blocks.allow.clear();
        for list in blocks.providers.values_mut() {
            list.allow.clear();
        }
        Ok(Self {
            rules: compile(policy.rules.clone())?,
            blocks: compile(blocks)?,
        })
    }

    /// Why the regex rules alone hide `provider/id`; `None` when its tick decides. Never
    /// `Foreign`: other layers are the caller's to check.
    pub(crate) fn lock(&self, provider: &str, id: &str) -> Option<AxoModelLock> {
        if self.rules.admits(provider, id) {
            None
        } else if self.blocks.admits(provider, id) {
            Some(AxoModelLock::Excluded)
        } else {
            Some(AxoModelLock::Blocked)
        }
    }
}

/// Adds `pattern` to one list of the global (`provider` `None`) or a provider's regex rules
/// unless it is already there, or removes every copy of it.
pub(crate) fn edit(
    rules: &mut AxoModelPolicyRules,
    provider: Option<&str>,
    side: AxoModelRuleSide,
    op: AxoModelRuleOp,
    pattern: String,
) {
    let (allow, block) = match provider {
        None => (&mut rules.allow, &mut rules.block),
        Some(provider) => {
            let list = rules.providers.entry(provider.to_owned()).or_default();
            (&mut list.allow, &mut list.block)
        }
    };
    let list = match side {
        AxoModelRuleSide::Allow => allow,
        AxoModelRuleSide::Block => block,
    };
    match op {
        AxoModelRuleOp::Add if !list.contains(&pattern) => list.push(pattern),
        AxoModelRuleOp::Add => {}
        AxoModelRuleOp::Remove => list.retain(|entry| *entry != pattern),
    }
    rules.prune();
}

/// Bounds on one rule preview request.
const PREVIEW_PATTERNS: usize = 64;
const PREVIEW_PATTERN_BYTES: usize = 16 << 10;

/// Validates each regex as a block rule of the global scope (`provider` `None`) or of one
/// provider, and counts the `(provider, id)` `models` it would hide, plus those any valid one
/// would. Counting through the compiled rules keeps a preview identical to the saved rule.
pub(crate) fn preview(
    provider: Option<&str>,
    patterns: &[String],
    models: &[(&str, &str)],
) -> Result<AxoModelRulePreview, ApiError> {
    if patterns.len() > PREVIEW_PATTERNS
        || patterns.iter().map(String::len).sum::<usize>() > PREVIEW_PATTERN_BYTES
    {
        return Err(ApiError::InvalidArgument(format!(
            "A rule preview takes at most {PREVIEW_PATTERNS} patterns and {PREVIEW_PATTERN_BYTES} bytes"
        )));
    }
    let filters: Vec<_> = patterns
        .iter()
        .map(|pattern| {
            let block = vec![ModelPattern::Regex(pattern.clone())];
            let rules = match provider {
                None => ModelRules {
                    block,
                    ..Default::default()
                },
                Some(provider) => ModelRules {
                    providers: [(provider.to_owned(), ProviderRules { allow: None, block })].into(),
                    ..Default::default()
                },
            };
            rules.compile().map_err(|error| error.to_string())
        })
        .collect();
    let mut hit = vec![false; models.len()];
    let matches = filters
        .iter()
        .map(|filter| {
            let filter = filter.as_ref().ok()?;
            let mut count = 0;
            for ((provider, id), hit) in models.iter().zip(&mut hit) {
                if !filter.admits(provider, id) {
                    count += 1;
                    *hit = true;
                }
            }
            Some(count)
        })
        .collect();
    Ok(AxoModelRulePreview {
        errors: filters
            .iter()
            .map(|filter| filter.as_ref().err().cloned())
            .collect(),
        matches,
        union: hit.iter().filter(|hit| **hit).count() as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axome_protocol::axo_settings::AxoModelRuleList;
    use std::collections::BTreeMap;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn rows(selectors: &[&str]) -> BTreeMap<String, Vec<AxoProviderModel>> {
        let mut rows = BTreeMap::<String, Vec<AxoProviderModel>>::new();
        for selector in selectors {
            let (provider, id) = selector.split_once('/').unwrap();
            rows.entry(provider.into())
                .or_default()
                .push(AxoProviderModel {
                    selector: (*selector).into(),
                    id: id.into(),
                    name: id.into(),
                    context_window: 0,
                    blocked_by: vec![],
                    lock: None,
                });
        }
        rows
    }

    fn admits(policy: &AxoModelPolicy, selector: &str) -> bool {
        let (provider, id) = selector.split_once('/').unwrap();
        rules(policy).compile().unwrap().admits(provider, id)
    }

    #[test]
    fn ticks_survive_provider_expansion() {
        let configured = rows(&["p/a", "p/org/b"]);
        let mut policy = AxoModelPolicy::default();
        let tick = |policy: &mut AxoModelPolicy, target, enabled| {
            set(policy, "p", &[], &configured["p"], target, enabled).unwrap()
        };
        tick(&mut policy, "p/a", false);
        tick(&mut policy, "p", false);
        assert_eq!(policy.block, ["p"]);
        tick(&mut policy, "p/org/b", true);
        assert_eq!(policy.block, ["p/a"]);
        tick(&mut policy, "p", true);
        assert!(policy.block.is_empty());
        // Another layer's block cannot be lifted here.
        let foreign = ["extension x".to_owned()];
        assert!(set(&mut policy, "p", &foreign, &configured["p"], "p", true).is_err());
    }

    #[test]
    fn ticks_are_exact_and_regex_rules_restrict_their_scope() {
        // A tick is exact, `*` and `re:` included, and only that id.
        let policy = AxoModelPolicy {
            block: strings(&["p/re:.", "re:p", "p/org/id", "q/*"]),
            ..Default::default()
        };
        assert!(!admits(&policy, "p/re:."));
        assert!(admits(&policy, "p/re:x") && admits(&policy, "p/a"));
        assert!(!admits(&policy, "re:p/a") && admits(&policy, "rex/a"));
        assert!(!admits(&policy, "p/org/id") && admits(&policy, "p/org/idx"));
        assert!(!admits(&policy, "q/*") && admits(&policy, "q/a"));

        let policy = AxoModelPolicy {
            block: strings(&["anthropic/claude-haiku-20251001"]),
            rules: AxoModelPolicyRules {
                allow: vec![],
                block: strings(&["-202\\d{5}$"]),
                providers: BTreeMap::from([(
                    "openrouter".into(),
                    AxoModelRuleList {
                        allow: strings(&[":free$"]),
                        block: strings(&["beta"]),
                    },
                )]),
            },
        };
        assert!(!admits(&policy, "anthropic/claude-haiku-20251001"));
        assert!(!admits(&policy, "anthropic/claude-sonnet-20260101"));
        assert!(admits(&policy, "anthropic/claude-opus"));
        assert!(admits(&policy, "openrouter/meta:free"));
        assert!(!admits(&policy, "openrouter/paid"));
        assert!(!admits(&policy, "openrouter/beta:free"));

        // A global allow list is the allowlist: nothing outside it, future matches included.
        let policy = AxoModelPolicy {
            rules: AxoModelPolicyRules {
                allow: strings(&["^anthropic/claude-"]),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(admits(&policy, "anthropic/claude-next"));
        assert!(!admits(&policy, "openrouter/paid"));
    }

    #[test]
    fn locks_match_what_an_individual_tick_can_change() {
        use AxoModelLock::*;

        let selectors = ["p/a", "p/*", "p/re:.", "p/org/id", "px/a", "q/b", "q/B"];
        let configured = rows(&selectors);
        let allow_rules = AxoModelPolicyRules {
            allow: strings(&["^p/a$", "^q/"]),
            block: vec![],
            providers: BTreeMap::from([(
                "q".into(),
                AxoModelRuleList {
                    allow: strings(&["^b$"]),
                    block: vec![],
                },
            )]),
        };
        let block_rules = AxoModelPolicyRules {
            allow: vec![],
            block: strings(&["(?i)RE:"]),
            providers: BTreeMap::from([(
                "p".into(),
                AxoModelRuleList {
                    allow: vec![],
                    block: strings(&["^org/"]),
                },
            )]),
        };
        let scenarios = [
            (
                AxoModelPolicy {
                    rules: allow_rules,
                    ..Default::default()
                },
                vec![
                    ("p/a", None),
                    ("p/*", Some(Excluded)),
                    ("px/a", Some(Excluded)),
                    ("q/b", None),
                    ("q/B", Some(Excluded)),
                ],
            ),
            (
                AxoModelPolicy {
                    rules: block_rules,
                    ..Default::default()
                },
                vec![
                    ("p/re:.", Some(Blocked)),
                    ("p/org/id", Some(Blocked)),
                    ("p/a", None),
                ],
            ),
            (
                AxoModelPolicy {
                    block: strings(&["p", "q/b"]),
                    ..Default::default()
                },
                vec![("p/a", None), ("p/*", None), ("q/b", None)],
            ),
        ];
        for (policy, expected) in scenarios {
            let locks = Locks::new(&policy).unwrap();
            let lock = |selector: &str| {
                let (provider, id) = selector.split_once('/').unwrap();
                locks.lock(provider, id)
            };
            for (selector, lock_expected) in expected {
                assert_eq!(lock(selector), lock_expected, "{selector} in {policy:?}");
            }
            // Every row: an unlocked tick takes effect both ways; a locked one is refused.
            for selector in selectors {
                let (provider, _) = selector.split_once('/').unwrap();
                for enabled in [true, false] {
                    let mut next = policy.clone();
                    let result = set(
                        &mut next,
                        provider,
                        &[],
                        &configured[provider],
                        selector,
                        enabled,
                    );
                    if lock(selector).is_none() {
                        result.unwrap();
                        assert_eq!(admits(&next, selector), enabled, "{selector} in {policy:?}");
                    } else {
                        assert!(result.is_err(), "{selector} in {policy:?}");
                        assert_eq!(next, policy);
                        assert!(!admits(&policy, selector));
                    }
                }
            }
        }
    }

    #[test]
    fn rule_edits_keep_order_and_drop_every_copy() {
        use AxoModelRuleOp::*;
        use AxoModelRuleSide::*;

        let mut rules = AxoModelPolicyRules::default();
        for pattern in ["b", "a", "b"] {
            edit(&mut rules, Some("p"), Block, Add, pattern.into());
        }
        assert_eq!(rules.providers["p"].block, ["b", "a"]);
        rules.providers.get_mut("p").unwrap().block.push("b".into());
        edit(&mut rules, Some("p"), Block, Remove, "b".into());
        assert_eq!(rules.providers["p"].block, ["a"]);
        edit(&mut rules, Some("p"), Block, Remove, "a".into());
        assert!(rules.providers.is_empty());
        edit(&mut rules, None, Allow, Add, "x".into());
        assert_eq!(rules.allow, ["x"]);
    }

    #[test]
    fn preview_counts_with_rust_syntax_in_its_scope() {
        let models = [("p", "Claude-a"), ("p", "claude-b"), ("q", "gpt")];
        let patterns = strings(&["(?i)^claude", "[", "gpt", "(?=x)"]);
        let local = preview(Some("p"), &patterns, &models[..2]).unwrap();
        assert!(local.errors[0].is_none() && local.errors[2].is_none());
        assert!(local.errors[1].is_some() && local.errors[3].is_some());
        assert_eq!(local.matches, [Some(2), None, Some(0), None]);
        assert_eq!(local.union, 2);
        // Global rules search the whole selector.
        let global = preview(None, &strings(&["^claude", "^q/"]), &models).unwrap();
        assert_eq!(global.matches, [Some(0), Some(1)]);
        assert!(preview(None, &vec!["x".into(); PREVIEW_PATTERNS + 1], &models).is_err());
    }
}
