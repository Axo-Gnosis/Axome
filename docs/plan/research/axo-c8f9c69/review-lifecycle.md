# axo `c8f9c69`: review lifecycle (yield ends the turn)

Pin-bump survey from `5d562c9`, written while landing both sides of [P58](../../design.md#decisions), including the fixes from their adversarial review. Topic: [T6](../../plan.md#t6-modes).

## What changed in axo

- **`ToolOutput::end_run`.** A tool result can end the run on its own: later calls of the same assistant message that have not started get a "Not run: an earlier call in this step ended the run." error result, and the run stops whatever the other results ask. Calls already running beside it in a parallel batch finish, so a tool that ends the run should be `ExecutionMode::Sequential`. `terminate` keeps its all-results rule. Extension tool results and `after` hook overrides can set `endRun`.
- **Both `yield` tools are `ExecutionMode::Sequential` and set `end_run`.** They run after the calls before them in a step.
- **A reviewed `yield` submits and returns.** Its result is `details: {mode, outcome: "submitted", result}`; nothing waits, no steer settles it.
- **The pending review is journal-derived.** The latest submitted `yield` since the current mode was entered; a `mode_change` to another mode, or none, ends it, and a result accepted on any branch is never pending again, even after navigating back before the acceptance. A refused `yield` (error result) leaves an earlier review standing. `LiveSnapshot::pending_result: Option<PendingResult>` replaces `pending_results`; `ModeResult` / `ModeResultResolved` are announced from appends and once at start.
- **`ResultResolution`** is `Accepted` or `Superseded` only.
- **`Session::accept_result` is async.** It claims the idle session (`Error::Busy` while a run or maintenance is active), records the accepted value on `Entry::ModeChange { result, cause: Tool { call_id } }` (an accepted `null` survives reopening), then submits `options.message`, else `result.then`, as a follow-up. A blank message starts nothing. An error returned after the mode change was written leaves the result accepted; `LiveSnapshot::pending_result` tells the cases apart.
- **The next mode notice** tells the model what was accepted: `Mode "<name>" has ended: the user accepted its result. The accepted value is: <json>`.
- **Deleted:** `Session::revise_result`; `Session::dismiss` handles questions only.
- **Known gap (axo `plan/plan.md`):** a crash after an `end_run` result is journaled but before `RunEnd` resumes the run on reopen for one extra model turn; the stop signal is not persisted.

## What Axome adopts

- Relay: `reviews` holds zero or one entry from `pending_result`; a new `ModeResult` replaces it.
- `chat_revise_result` sends the feedback as an ordinary prompt; `chat_dismiss` on a review leaves the mode.
- `chat_accept_plan` accepts with a blank message, so a plan mode's `result.then` never runs; Work and Compact & Work start their own `Implement the plan in <file>` turn (compaction first for the latter). After an `accept_result` error, the saved file is removed only if the review is still pending.
- `PlanNames` (`ToolPolicy`) refuses a plan `yield` whose `saveAs` already exists under `plansDir`.
- `ChatEntryBody::ModeChange.accepted` carries the accepted value; the transcript receipt reads `<mode> result · accepted` with the saved path, and a refused `yield` reads `Result refused`.
- Review actions wait for idle in the desktop and the TUI; Request Changes keeps the card and clears its feedback.
- Print mode exits with an error when a turn ends with a review pending.

## Not adopted

- `AcceptResultOptions.message` and `result.then` as continuations: Axome sends its own prompt so it can carry the plan as a file part and compact first.
