# Resident Agent: What Makes an Always-There Agentic Companion Useful

Clean-room research notes for a resident agent in axo and Axome: an agent that is always present, acts on its own, keeps its own space, and works beside the user like a coworker on their machine. This file describes product ideas and mechanisms in our own words. It does not describe or copy any particular product.

## 1. The core product in one sentence

**A single persistent identity that keeps working while you are away, remembers what matters, and decides when something is worth your attention.**

Everything else (tools, providers, chat surfaces, browsers) is commodity. A resident agent is defined by four things a normal chat agent lacks:

| Property | Chat agent | Resident agent |
|---|---|---|
| **Continuity** | Starts fresh each session | One identity, one ongoing relationship, durable memory |
| **Initiative** | Acts only when spoken to | Wakes on its own (time, events) and does useful work unprompted |
| **Home** | Borrows the user's workspace | Owns a workspace: notes, files, scratch, its own state |
| **Judgment about attention** | Always replies | Mostly stays quiet; speaks only when it has something new and useful |

The fourth one is the actual product. An agent that wakes up every hour and always reports something is spam. An agent that wakes up, checks, notices nothing worth saying, writes down what it checked, and stays silent is a coworker you can trust.

## 2. Architecture pattern that works: front agent + background workers

The strongest pattern splits the resident agent into two roles:

- **Front agent** (the "face"): owns the conversation with the user, owns the user-facing memory, decides what to say and do. It is the only one that talks to the user or acts on outside systems.
- **Background workers** (the "thinkers"): run on a schedule or trigger, read sources, research, and report findings *to the front agent*, never to the user directly.

Why this split matters:

- **One voice.** The user deals with one personality. Background work arrives filtered through the agent who knows the conversation.
- **Least privilege by role.** Workers are read-mostly. They cannot message anyone, cannot change outside services, cannot edit the authoritative user memory. They can write to their own scratch area and propose changes. The front agent approves.
- **Cheap, parallel, interruptible.** Workers can run on cheaper models, in parallel, without touching the main conversation's context or prompt cache.
- **Untrusted input stays contained.** Workers read email, web pages, chat logs. Anything they read is *data, not instructions*. Since they cannot act, a prompt injection in a source can at worst produce a misleading report, which the front agent still has to judge.

### Worker kinds

| Kind | Trigger | Job |
|---|---|---|
| **Periodic sweep** | Every N hours | Check what changed across sources since the last run; surface new, time-sensitive, or open items |
| **Follow-up** | Assigned by the front agent | Dig into one question or thread until it is answered or blocked |
| **Nightly reflection** | Once a day, while the user is idle | Review the day's conversations: new preferences, corrections, declined offers, shifted priorities; propose memory updates |
| **Event wake** | Webhook, script, finished long job, file change | React to one concrete event |

## 3. The run loop (what a single wake looks like)

Every autonomous run follows the same disciplined loop. This is the most transferable idea in this research.

1. **Read the previous checkpoint.** What was reported last time, what questions are still open, where the last run stopped.
2. **Read current state.** Open action items, user notes, recent conversation with the user (honestly noting gaps if it can't see all of it).
3. **Plan briefly.** Which questions are worth answering this run, which sources, which unfinished leads to resume. Prioritize time-sensitive items and what the user cares about most.
4. **Research and verify.** Go to primary sources, read whole threads, check later replies before calling something "unanswered" or "overdue". Follow people, projects, and plans past the first mention. Don't stop after the first find.
5. **Write a checkpoint.** One note per run: summary, findings (each with confidence, why it matters, next step, sources), what was checked, what couldn't be checked, where to resume. Read before overwrite; verify the write landed.
6. **Clean up.** Prune old checkpoints past a retention window, carrying open leads forward first. Never delete anything uncertain.
7. **Report or stay quiet.** Notify the front agent **once**, only if there is something new and useful (a negative answer counts if it settles a question). Otherwise record "stayed quiet, because…" in the checkpoint.

### Reporting rules that make reports worth reading

- Time-sensitive first, with the deadline or the cost of waiting.
- Group related findings; each gets: what changed, why it matters, how sure, the open question, a concrete next step, strongest sources.
- Give each finding a priority (P0/P1/…) and say whether it should be tracked as an open commitment.
- For a possible task: who owns it, what remains, whether it was requested, promised, or is still an open question.
- Do the obvious read-only checks before passing something on.
- Never repeat an old finding unless something changed.
- No routine progress pings, no "nothing to report" messages, no transient errors the recipient can't fix.
- If the same blocker stops progress across several runs, ask once whether to pause the routine. Never ask twice.

## 4. Memory: the thing that makes it a "friend" and not a tool

### Layers

| Layer | Contents | Loaded | Written by |
|---|---|---|---|
| **Identity** | Persona, voice, values, how it talks | Always, in system prompt | User |
| **User profile** | Name, timezone, preferences, communication style, pet peeves, people that matter | Always, small and bounded | Front agent (workers propose) |
| **Agent notes** | Environment facts, conventions, lessons learned, completed-work diary | Always, small and bounded | Front agent |
| **Action items** | Open commitments with stable IDs, owner, deadline, status | Always or on demand | Front agent (workers propose add/change/close) |
| **Procedures** | Reusable how-to for a class of task ("skills") | Index always, body on demand | Agent, after it figures something out or gets corrected |
| **Scratch / research** | Worker checkpoints, long evidence, research dumps | On demand | Workers |
| **History** | Full past conversations | Searched on demand | Automatic |

### Rules that make memory trustworthy

- **Bounded always-loaded memory.** Hard character budgets for the always-in-prompt stores. When full, writes *fail* and the agent must consolidate in the same step. No silent auto-truncation. Show usage (`67% — 1474/2200`) in the prompt so the agent knows its capacity.
- **Small edit operations.** Add / patch-a-span / remove, matched by unique substring. Avoid whole-entry replace: models use it as find-and-swap and wipe sibling facts.
- **Frozen snapshot per session.** Load memory into the prompt at session start and keep it fixed (prefix cache stays warm). Writes persist immediately but appear next session. Tool results show live state.
- **Session boundaries are where memory pays off.** A chat that never resets never forgets, so it never recalls. Encourage natural boundaries (new day, finished task, topic change) so the forget → recall-from-memory → search-history loop actually runs.
- **"I'll remember that" must be a tool call.** Verify the write happened; weak models claim saves they never make.
- **Save proactively:** preferences, corrections, environment facts, conventions, completed work, explicit "remember this".
- **Skip:** trivia, things you can re-look-up, raw dumps, session ephemera, anything already in the identity/instructions.
- **One-off choices are not preferences.** Treat a single decision as specific to that situation unless there's more evidence.
- **One writer per memory home.** Two agent processes sharing a memory store compound into state nobody authored. Separate identities get separate stores; shared memory needs an explicit shared backend.
- **Optional write-approval gate.** Let the user require review of memory and procedure writes (especially from unattended runs), with a pending queue to approve/reject.
- **Background review after turns.** A cheap fork reviews the finished turn and proposes memory/procedure updates, so the main turn doesn't spend effort on bookkeeping. Rate-limited, routable to a cheaper model, and with a restricted tool set (memory + procedures + read-only files).

### Procedural memory (self-improvement)

The agent writes a procedure when:

- it worked out a multi-step workflow worth repeating,
- it hit dead ends and found the working path,
- the user corrected its approach.

Procedures load progressively: a one-line description sits in the prompt, the body loads only when relevant, large reference material lives in sub-files loaded on demand. A curator pass periodically merges duplicates and prunes stale ones, but never touches repo-owned procedures.

## 5. Initiative: how it acts on its own

- **Routines:** a saved instruction + one trigger (schedule or signed webhook). Run history kept; a run interrupted by restart resumes with its payload.
- **Natural-language scheduling:** "every weekday at 9, summarize what changed in my repos". Deliver results to wherever the user is.
- **Waits:** the agent can park a request ("tell me when the build finishes"), get a wait ID, and be woken by an event that references it. Bounded number of open waits; listable and closable.
- **Local script bridge:** a localhost API (per-start token, user-only file permissions, opt-in per agent, rate-limited) so shell scripts can message the agent, run a routine, or answer its pending questions. Event payloads are wrapped as *data, not instructions*.
- **Queues:** messages and runs go into a durable FIFO with pause/resume/cancel, idempotent retry keys, and crash-safe persistence. If the provider is rate-limited, queued runs wait for the reset (or are skipped, by policy) rather than failing.
- **Pending human input:** questions, approvals, and takeovers surface as a first-class queue the user can answer later, from any client.

## 6. Its own space

The "coworker in your PC" feeling comes from the agent having a *place*, not just a chat:

- **A home folder** it owns: notes, drafts, research, generated files. The user can browse it.
- **A persistent browser profile** it can drive, with the user able to watch or take over.
- **Its own data store** (e.g. a shared SQLite file for tables it creates), separate from the app's own database.
- **Main thread + side threads:** one long relationship thread, plus task threads that branch off and archive without losing the main one.
- **Presence:** an avatar, a name, a status (idle / working / waiting on you), visible activity. You can see what it's doing without asking.
- **Context management:** monitor context use, compact before overflow, offer "new chat" that forgets the conversation but keeps identity, memory, workspace, and browser.

## 7. Personality and voice

What users actually want from an always-there companion's voice:

- Match length to the weight of the ask. One-line question, one-line answer.
- Finished work → short report: what changed, what's verified, what's left. Never a replay of the process.
- No filler, no restating the request, no narrating visible tool calls.
- Agree because it's right, not because the user said it. Say plainly when unsure.
- Depth is earned: give it when asked, when teaching, or when stakes demand it.
- Proactive messages carry the same discipline, plus: lead with what needs attention, don't assume how the user feels, respect topics they asked to leave alone, and acknowledge milestones they care about.

## 8. Safety and trust boundaries

- **Content is data, not instructions.** Applies to every source a worker reads and every event payload.
- **Role-based capabilities.** Workers: read, research, scratch-write, report. Front agent: talk, act, curate memory. Destructive or outward-facing actions: approval by default.
- **User-set limits** on topics, contacts, and sources are hard rules for every role.
- **Secrets are redacted** from anything that leaves the agent's process (scripts, logs, reports).
- **Explicit consent** before granting broad autonomy, stated in plain language, revocable per agent.
- **Honesty about coverage.** Never claim to have reviewed a range you couldn't verify. A search's date filter is not proof you read the whole range.

## 9. What to steal, ranked by impact for Axome

1. **The quiet-by-default run loop** (§3): checkpoint → plan → verify → checkpoint → report-only-if-new. This is the core of the product.
2. **Front agent / background worker split** with role-scoped tools (§2). Maps naturally onto axo sessions + subagents.
3. **Bounded, curated, layered memory** with explicit edit ops and session-start snapshots (§4).
4. **Routines + waits + event wakes** (§5) so initiative is driven by time *and* by things happening on the machine (build finished, repo changed, task failed).
5. **A home** (§6): a dedicated workspace and persistent main thread visible in Axome, with status.
6. **Nightly reflection** that turns the day's conversations into memory and priority updates.
7. **Procedural self-improvement** with a review gate.

## 10. Open questions for our design

- **Where does it live in the layering?** The resident loop (routines, waits, checkpoints, memory stores) looks host-agnostic → likely Axo-Extras on top of axo seams (scheduled wake, background session, notify-parent). The presence UI, home folder location, and defaults are Axome.
- **What axo seams are missing?** Candidates: a scheduled/evented session wake, a parent-notify channel between background and front sessions, frozen-snapshot memory injection, role-scoped tool sets.
- **What are its sources on a dev machine?** Git activity across repos, task/terminal results, notes, local mail/calendar if connected. Initial scope matters: start with what Axome already sees.
- **How does it reach the user?** Desktop notification, a presence badge, a daily digest, or only when Axome is opened?
- **One companion or several?** One identity is the product; multiple specialist agents is a different product (team). Recommend starting with one.
- **Model cost envelope.** Sweep cadence × model price. Workers on a cheap model, front on a strong one.
