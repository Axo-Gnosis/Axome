# axo `35dcb4d`: request setup, side requests, session info

**axo revision:** `35dcb4d48adeee18c887f40478d502294a0e4c93` (two commits past `4e5cbcd`: `5290894` and `35dcb4d`). Paths are in the axo repository. Read from source and from `crates/axo/docs/extending.md` ("Request setup for hosts", "Side requests").

## One request setup (`35dcb4d`, breaking)

- `RequestSetup { agent, mode, model, thinking, service_tier }` and `SetupSnapshot { selected, effective }` (`crates/axo/src/session/setup.rs`). `selected` is what was last picked; `effective` is what model requests run with.
- `selected` is copied to `effective` before every model request, at once when the session is idle, when a run settles, and after navigation. A change that lands at once publishes one `Setup` event with both sides equal; a change during a run publishes one when it is selected and one more when it becomes effective.
- `Session::setup()`, `LiveSnapshot::setup` and `SessionEvent::Setup(SetupSnapshot)` replace `Session::effective_mode`, the separate selection fields of `LiveSnapshot`, `SessionEvent::Mode` and `SessionEvent::EffectiveMode`.
- Every assistant `Entry::Message` carries `setup: Option<ReplySetup>` (`{ agent, mode }`); `None` on files written before this revision. The model, effort and tier were already on the message.
- The five setup-change entries (`ModelChange`, `ThinkingLevelChange`, `ServiceTierChange`, `AgentChange`, `ModeChange`) carry `cause: Option<ChangeCause>`: `Agent { name }`, `ModeEntered { name }`, `ModeExited { name }`, `Keyword { name, submission_id }`, `Model`, `Registry`, `Navigation`, `Tool { call_id }`. Absent means an explicit choice. `ThinkingLevelChange::automatic` is gone; `cause: Some(ChangeCause::Registry)` replaces it.
- A keyword's model applies when its message is delivered, not when it is queued.
- Ordering inside `latch_locked` (`setup.rs:208-270`): the `Setup` event is sent under the setup lock, then the prompt is rebuilt and the new persona's tools are installed, then a `Context` event follows when the persona or model changed. A host that reads `Session::tools()` on `Setup` can see the previous persona's tools.

## Side requests and session info (`5290894`)

- `Session::side(SideRequest) -> Result<SideResult, Error>` and `Session::cancel_side(id)` (`crates/axo/src/session/side.rs`). Fields: `id`, `prompt`, `model`, `output`, `reply_to`, `label`, `max_tokens`, `context_tokens`, `record`.
  - `model: None` (or the session's live model) sends the session's own request plus the prompt, which reads its prompt cache; `max_tokens` and `context_tokens` are ignored there. Another model gets the conversation serialized as text.
  - `output: Some(schema)` validates the answer as JSON against the schema, with one retry on a mismatch; the checked value is `SideResult::value`.
  - `record: false` writes only `Entry::Usage { kind: "side:<label>" }`; otherwise the exchange is saved as `Entry::Side`, which later side requests can continue with `reply_to`.
  - Events: `SessionEvent::Side { id, update }` with `Start`, `Delta`, `Restart`, `End`; running requests are in `LiveSnapshot::sides`. `Session::abort` does not cancel them. Errors: `Error::Side`, `Error::SideAborted`.
- `Session::set_info(name, icon, source) -> Result<SeqEntry, Error>` replaces `Session::set_name` (`crates/axo/src/session/mod.rs`). It replaces the whole record; `icon` is an opaque host string; `source` is `NameSource::User` or `NameSource::Generated`. Getters: `name()`, `icon()`, `name_source()`.
- `SessionStore::list` returns `name`, `icon` and `source` on `SessionInfo`; `JsonlStore` keeps an incremental scan cache for them.

## What Axome did with it

[T16](../../plan.md#t16-axo-35dcb4d-request-setup-side-requests-session-info) and [P52](../../design.md#decisions).
