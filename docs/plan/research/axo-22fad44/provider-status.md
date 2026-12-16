# axo `22fad44`: provider statuses from one credential read

Pin-bump survey from `81c906f`, written during the adoption from axo's public source and a real build. The topic is [T18](../../plan.md#t18-axo-81c906f-provider-sign-in-status-and-the-combined-workspace), slice 3.

## What changed in axo

One commit, `22fad44` (`feat(auth): batch credential reads for provider status lists`), all in `axo-ai`:

- **`CredentialStore::get_many(&[&str]) -> Result<BTreeMap<String, Credential>, Error>`:** a default trait method that calls `get` once per distinct slot, so custom stores keep compiling. Only present credentials are returned. `FileCredentialStore` overrides it to read and parse `auth.json` once per call, with no I/O for an empty list. Invalid JSON or a malformed requested slot fails the call; malformed slots that were not requested are ignored. No cache, lock or write-path change.
- **`Models::providers_with_status() -> Result<Vec<(ProviderInfo, ProviderStatus)>, Error>`:** `providers()` order, each entry paired with the status `Models::status` would report, computed by the same internal rules from one `get_many` call. Unavailable and model-less providers are included. The provider list and the stored credentials are each one snapshot, not one transaction; external sign-ins are still asked per provider. Any lookup or store error fails the whole call.
- `Models::status`, `Models::providers` and every mutation behave as at `81c906f`.

## What it means for Axome

- **Adopted:** `AxoService::providers` replaces its per-row `Models::status` loop with `providers_with_status`, called after the first-model `auth` checks so a token refresh they trigger shows in the status. The wire shape is unchanged.
- **Not adopted, deliberately:** key, login and removal keep calling `Models::status` for the one target provider, because they must check the target registry's live `actions` ([P54](../../design.md#decisions)). The model list (`available_models`) needs names only and reads no status.
- **What it does not speed up:** the first-model `Models::auth` checks behind `problem`, which can resolve config values and refresh tokens, and external sign-in status calls.
- **Break list:** none; the bump built without source changes.
