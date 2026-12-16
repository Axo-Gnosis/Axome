# axo `81c906f`: providers, sign-in methods and the combined workspace

**axo revision:** `81c906f5396fb3faffb2c5faaa0270cbf9f7f858` (axo `main` on 2026-12-15). Axome moved from core `1ff7741` and Axo-Extras `f3f7539`. Commits in range that matter to Axome: `dc49d63` (provider streams, `serve_scripted`), `e372fd0` (`Models::relist`), `206985a` (Antigravity replaced by a pi bridge), `46819b0`/`48aa3ce` (Extras merged as `extras/`), `6423e79` (sign-in methods and status), `525c4fb` (Responses WebSockets, subscription login choices) and `81c906f` (`proc://agent_N`). Paths are in the axo repository unless they start with `src`. Read from source and from `crates/axo/docs/{configuration,extending,prompts-and-context}.md`; the Axome break list is from `cargo check --workspace --all-targets` against this revision.

## Combined workspace

- Axo-Extras now lives in axo as `extras/`, a **separate Cargo workspace** excluded from the root one (`extras/Cargo.toml`, `48aa3ce`). Its crates depend on core by path (`../crates/*`) and use only core's public API.
- A host pins **one repository and one revision** for both: every `axo*` dependency in Axome's `Cargo.toml` names `https://git.ryot.foo/toph/axo.git` at the full SHA. Cargo finds packages anywhere in the git tree, so the nested workspace needs nothing special; `Cargo.lock` has one `axo-ai` source.
- `axo-antigravity` is gone (`206985a`). `axo-pi` (`extras/axo-pi`) bridges pi's own library as provider `pi:<provider>` and exposes `Pi::accounts()` with each `Account.provider` (`extras/axo-pi/src/lib.rs:80–90,186–187`). Axome does not adopt it yet.
- `axo-oauth` is a shared, transitive crate (`extras/axo-oauth`): the loopback `Callback` used by both subscription logins. Hosts never register it.

## Auth contract

Public types are re-exported from `axo_ai` (`crates/axo-ai/src/lib.rs`).

- **`ProviderInfo`** (`crates/axo-ai/src/models/mod.rs:43–69`): `id`, optional display `name` (hosts fall back to `id`), `auth: Vec<AuthMethodInfo>` in the order key, login, external (empty: no sign-in needed), `usage`, `origin`. The old `env`, `requires_key`, `oauth_only` and `login` fields are gone.
- **`AuthMethodInfo`**: `Key(KeyAuth { env, optional })`, `Login`, `External`. `KeyAuth.env` is checked in order; `optional` means the provider also runs without a key (`crates/axo-ai/src/auth/provider.rs:40–61`).
- **`Models::status(provider)`** (`crates/axo-ai/src/models/registry.rs:674–683`, logic in `crates/axo-ai/src/auth/resolve.rs:157–199`) returns `ProviderStatus { state, source, actions }`. Local only: no config value resolution, no refresh, no network, and it never says a server accepts the credential.
  - `source`: `Config` (a `models.jsonc` key, only when the provider has a key method), else the stored credential (`ApiKey` or `Oauth`), else a signed-in external method (`External(label)`), else the first set environment variable (`Env(name)`). `None` unless signed in. `CredentialSource::None` is gone.
  - `state`: `SignedIn` with a source; otherwise `NotNeeded` when the provider needs no credential (no methods, or an optional key), else `SignedOut`.
  - `actions`: `set_key` iff a key method exists; `login` iff a login method exists or the external method allows it (`ExternalStatus.can_login`); `logout` iff a stored credential exists or the external method is signed in and allows it. These are permissions now, not capabilities.
  - Unknown provider: `Error::Config("unknown provider: …")`.
- `Models::credential_source` is removed; `Models::credential_slot(provider)` stays and reports the opaque slot (`registered/<owner>/<id>` for registrations; `crates/axo/docs/configuration.md` "Models & Credentials").
- **`Models::set_api_key`** rejects a provider without a key method with `Error::Auth("provider {id} does not accept an API key")` and a blank key with `Error::Auth`.
- **`Models::login`** runs the login method, else the external method's login; neither is `Error::Auth("provider … does not support login")`.
- **`Models::auth(model)`** still resolves one model's request auth; `NoApiKey`/`LoginRequired` remain its "nothing configured" errors.

## Logout

`Models::logout(provider)` (`registry.rs:741–776`): revokes a stored login through `ProviderLogin::logout` (failure logged and ignored), removes the stored credential, then signs out an external method when it is signed in and `can_logout`. It forgets the listed model set and usage for that slot and re-lists. An external sign-out failure is returned **after** the local removal. Unknown providers fail with `Error::Config`; nothing to remove succeeds. Environment and `models.jsonc` keys are untouched. The old "cached model list could not be removed" `Io` case no longer exists, so a host has no cache warning to forward.

## Test transport

`AxoBuilder::streamer` and the host-wide streamer override are removed (`dc49d63`). Tests call `axo_ai::testing::serve_scripted(&models, streamer)` (`crates/axo-ai/src/testing.rs:46–60`): requests to the providers `models` lists **at that moment** are answered by the streamer; providers keep registration, sign-in methods and model list. Call it after registering providers; call again for providers added later.

## WebSockets

`ModelsOptions` gains `websocket_client: Option<reqwest::Client>` (`525c4fb`, `crates/axo-ai/src/models/mod.rs:82–86`); `None` lets axo build one. Responses models with `compat.websocket` (first-party `openai` rows and Codex's own rows) reuse a session socket for append-only turns and fall back to HTTP for a key whose upgrade or socket fails before the first event (`crates/axo/docs/configuration.md` "OpenAI Responses WebSocket"). Hosts need no code beyond the field.

Usage observation follows: `ProviderUsage::observe` reads limits from final HTTP responses and from **fresh** WebSocket upgrades only; replies on a reused socket report nothing. `Models::refresh_usage` stays the on-demand path, throttled to once per five minutes per credential slot (`configuration.md` "Account usage").

## Subscription logins

Both now ask for a method first through `LoginInteraction::select` with a default (`525c4fb`):

- **OpenAI Codex** (`extras/axo-codex/src/login.rs:50–74`): "Browser login (default)" or "Device code login (headless)". The browser login binds a loopback callback on the host (`127.0.0.1:1455`) and races a prompt for a pasted redirect URL or `code#state`.
- **Claude subscription** (`extras/axo-anthropic-auth/src/login.rs:55–95`): "Browser login (default)" (loopback callback, or paste the final redirect URL when the browser is elsewhere) or "Copy code login (headless)" (paste the `code#state` the page shows).

The callback listens where Axome's backend runs, so on a remote host the paste or headless path is what works from another machine. Display names are now `OpenAI Codex` and `Claude subscription` (`ProviderInfo.name`). Provider ids and the credential owner (`axo-extras`, hence slots `registered/axo-extras/openai-codex` and `registered/axo-extras/anthropic-auth`) are unchanged, so stored logins carry over.

## Extension manifest auth

A manifest provider declares `"auth": [...]` (`crates/axo/docs/extending.md` "Providers"; `crates/axo-extensions/src/manifest.rs:57–160`): `{ "type": "key", "env": [...], "optional": false }`, `{ "type": "login", ... }`, `{ "type": "external", "login": false, "logout": false }`. The default `[]` means no sign-in. The manifest's old `login` boolean is gone; `ProviderDecl::login()` and `ProviderDecl::external()` (with its `login` flag) replace it. External methods supply `auth.status`, `auth.resolve` and, when declared, `auth.login`/`auth.logout` handlers. While an extension is disabled or unavailable its providers keep their declared methods and an external method reports signed out.

## Scheme changes

`81c906f` moves live child inspection from `agent://agent_N` to `proc://agent_N` (`/result[/<pointer>]`, `/transcript`). `agent://<name>` is now a short summary of a registered agent or team, and `spawn` accepts `agent://<name>` as its `agent` selector. `read` gains `lineBytes` to page one oversized virtual line. Axome renders these as ordinary tool output and has no code that builds either URL.

## What broke in Axome

- `ModelsOptions` literals: missing `websocket_client` (engine and test fixture).
- `ProviderInfo.{env, requires_key, oauth_only, login}` and `Models::credential_source`: provider listing, login guard, extension manifest projection.
- `CredentialSource::None` removed, `External(label)` added.
- `AxoBuilder::streamer`: test fixture.
- `axo_antigravity`: registration, tests, `dirs.rs`.
- Extension `ProviderDecl.login` field became methods.
