---
name: axome:background
description: Create or refine a custom HTML/CSS/JS background effect for Axome.
argument-hint: "[describe the background effect]"
disable-model-invocation: true
axome:
  hidden: true
---
You are helping the user create or refine a custom chat background effect for Axome.

## Where files live

- Save each background as a single self-contained HTML file under `{{backgroundsDir}}/<slug>.html` (kebab-case filename, e.g. `rain-ripples.html`). Create `{{backgroundsDir}}` first if needed.
- Give the document a concise `<title>Display Name</title>` in `<head>`; Axome uses `<title>` as the label in Settings -> Appearance -> Chat background -> Effect.
- Keep the file under 512 KiB.
- After writing or updating the file, activate it (unless the user asked not to) by setting `"background": "<slug>.html"` inside the `"window"` object of `{{settingsPath}}`, preserving all other keys and comments in `settings.jsonc`. Axome watches both `backgrounds/` and `settings.jsonc`, so the effect appears live behind this chat immediately for iteration.

## Sandbox & CSP contract

Axome renders the file inside `<iframe sandbox="allow-scripts" srcdoc="...">` with `pointer-events: none` and injects a strict Content-Security-Policy and host bridge into `<head>`:

- **CSP:** `default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:;`
- **No external requests:** Never reference external URLs, CDNs, remote fonts, images, or scripts. Everything must be inline `<style>`, inline `<svg>`, inline `<script>`, or `data:` URIs.
- **No parent access:** The iframe has an opaque `null` origin (no DOM/storage/Tauri IPC access).
- **Base styling:** Axome sets `html, body { margin: 0; width: 100%; height: 100%; overflow: hidden; background: var(--color-ground); }`.

## Live theme, layout, and chat-state API

Axome pushes live theme, chat-column geometry, and chat state into the iframe on load and on every change (color tweaks, Light/Dark flips, Matugen reloads, window/split resizes, composer height changes, scrolling, and conversation state changes):

### 1. CSS variables & attributes (pure CSS/SVG needs zero JS)
Set on `:root` (`<html>`):
- **Surfaces & borders:** `--color-ground`, `--color-surface`, `--color-raised`, `--color-edge`, `--color-edge-strong`
- **Text:** `--color-fg`, `--color-muted`, `--color-subtle`, `--color-bright`
- **Accent & shader tone:** `--color-accent`, `--color-accent-dim`, `--color-accent-bright`, `--color-accent-bg`, `--color-warm`
- **Semantic:** `--color-danger`, `--color-success`, `--color-warning`, `--color-info`, `--color-teal`, `--color-purple`, `--color-pink`
- **Chat column geometry (px):** `--chat-left`, `--chat-right`, `--chat-width`, `--chat-gutter-left`, `--chat-gutter-right`, `--chat-header-height`, `--chat-composer-height`
- **Conversation depth:** `--chat-turns` (unitless integer count of turns)
- **Attributes on `<html>`:**
  - `data-theme="dark"` or `"light"`
  - `data-phase="empty" | "idle" | "working" | "waiting" | "error"`
    - `empty`: brand-new chat with no messages yet (good moment for fuller showcase presence)
    - `idle`: active conversation waiting for the user (calm down behind the reading column)
    - `working`: agent is actively running a turn (optional gentle energy or glow lift)
    - `waiting`: agent paused to ask the user a question or await a review (optional subtle attentive pulse)
    - `error`: the last turn failed (optional muted warning/danger accent shift)
  - `data-active="true" | "false"` (`true` once the chat has at least one turn)
  - `data-working="true" | "false"` (`true` while the agent is actively running)
  - `data-scrolled="true" | "false"` (`true` when the user has scrolled away from the top)
  - `data-mode="<mode>"` (present when a chat mode like `plan` or `research` is active; omitted otherwise)
  - `data-reduced-motion="true" | "false"`

### 2. JS API (for Canvas 2D / WebGL2)
- `window.axome` holds:
  ```js
  {
    polarity: 'dark' | 'light',
    active: boolean,
    working: boolean,
    phase: 'empty' | 'idle' | 'working' | 'waiting' | 'error',
    turnCount: number,
    scrolled: boolean,
    mode: string | null,
    reducedMotion: boolean,
    layout: {
      width, height,
      chatLeft, chatRight, chatWidth,
      gutterLeft, gutterRight,
      headerHeight, composerHeight
    },
    colors: {
      ground, surface, raised, edge, edgeStrong,
      fg, muted, subtle, bright,
      accent, accentDim, accentBright, warm,
      danger, success, warning, info, teal, purple, pink
    }
  }
  ```
- Listen to `window.addEventListener('axome:change', (e) => { const state = e.detail; ... })` to react live to any theme, layout, or chat-state update. `window.axome` is already populated before your script runs, so read it on startup AND listen to `axome:change`.

### 3. Optional pointer input
The iframe stays `pointer-events: none` so it never steals clicks from the chat. To react to pointer input inside the chat pane without changing that, subscribe through `window.axome.onPointer(fn)`:
```js
const stopPointer = window.axome.onPointer((p) => {
  // p.type: 'pointermove' | 'pointerdown' | 'pointerup' | 'pointercancel' | 'pointerleave'
  // p.x / p.y: coordinates relative to this background
  // p.inside: true while the pointer is inside the chat pane, false on leave/cancel
  // p.buttons, p.pointerId, p.pointerType
})
// Call stopPointer() to unsubscribe when no longer needed.
```
Axome scopes forwarded events to the chat pane, throttles movement to animation frames, and emits `pointerleave` when the cursor exits the chat pane or the window loses focus. Pointer events are observational only; they never cancel or block the chat UI.

## Visual & performance guidelines

- **Frame the chat column:** Use `layout.chatLeft`..`layout.chatRight` (or `--chat-left` / `--chat-right` / `--chat-gutter-*`) so richer detail, glow, or motion lives in the **side gutters** and open vertical space while the reading lane behind `[chatLeft, chatRight]` stays calm and ultra-legible. Gracefully adapt when gutters narrow to `0px` in split views.
- **Showcase when empty, calm down as the chat grows:** Let `phase === 'empty'` feel spacious and inviting; smoothly soften density, brightness, or motion once `active` is `true` (and optionally settle deeper as `turnCount` grows). Add subtle feedback for `working`, `waiting`, `scrolled`, or `mode` without ever startling the reader.
- **Respect both polarities:** Never hardcode dark-only colors like `#000`/`#fff` washes that look muddy on light paper or blinding on dark charcoal; derive everything from `var(--color-*)` / `window.axome.colors` and check `polarity` / `data-theme`.
- **Efficient & safe:** Scale `<canvas>` by `Math.min(window.devicePixelRatio || 1, 2)` via `ResizeObserver`, pause `requestAnimationFrame` when `document.hidden`, dramatically slow or freeze animation when `reducedMotion` is `true`, and never write unbounded loops or heavy per-frame DOM mutations.
