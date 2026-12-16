# Model policy patterns in axo `5d562c9`

Pin-bump survey from `f3c9bd5`, written during the adoption from axo's source (`crates/axo-ai/src/models/policy.rs`, `registry.rs`) and a real Axome build against the pinned revision. It only covers what changed; [`../axo-f3c9bd5/model-policy.md`](../axo-f3c9bd5/model-policy.md) still describes layers, errors, open sessions and extension layers.

## What changed in axo

- **Typed patterns:** `ModelRules { allow: Option<Vec<ModelPattern>>, block: Vec<ModelPattern>, providers: BTreeMap<String, ProviderRules> }`. A `ModelPattern` is `{ "literal": "..." }` or `{ "regex": "..." }`. Glob strings are gone and `*` is an ordinary character. This breaks every `f3c9bd5` caller, including extension manifests and `host.setModelPolicy`.
- **Global scope:** a literal is exact, `provider` for a whole provider or `provider/model` split at the first `/`. A regex searches the full `provider/model` selector, unanchored.
- **Provider scope:** `ProviderRules { allow, block }` under a provider id (nonempty, no `/`). Patterns there match the model id alone, so a literal may contain `/`.
- **Evaluation:** a model passes when no block pattern in either scope matches and it matches every allow list that is set, the global one and its provider's. `allow: None` restricts nothing; `Some(vec![])` admits nothing.
- **Regex:** Rust `regex` syntax with a compiled-size bound; empty, invalid or oversized expressions fail `validate()` with `Error::Config`. There is no lookahead, so "everything but X" is an allow rule, not a negated block.
- **One layer alone:** `ModelRules::compile()` returns a `ModelFilter` whose `admits(provider, id)` answers for those rules without a registry.
- **One read:** `Models::snapshot()` returns `ModelsSnapshot { admitted, blocked }` from a single published state.

## What Axome adopts

- **Translation:** `services/axo/policy.rs` turns `axo.modelPolicy.block` ticks into literal blocks and `rules` into regex patterns, global and per provider.
- **Validation:** writes compile the translated rules in axo before committing; Axome keeps no second validator beyond the settings schema.
- **Locks and previews:** both use `ModelFilter`. A row is locked when the regex rules alone hide it; a preview compiles a draft as one block rule and counts what it hides, so it cannot disagree with the saved rule.
- **Provider rows:** read from `Models::snapshot()` so shown and blocked rows never come from two states.

## Left out

- **Lookahead:** not available upstream by design (linear-time matching). Axome did not add an Allowlist mode to compensate; regex allow rules cover it.
