---
name: ui-mockup
description: Optional token-lean CSS/theme kit (`<meta name="axome-kit">` / `<meta name="axome-theme">`) for quick Axome-styled UI mockups in `local://<name>.html`. Only use when asked for a UI/UX mockup; never use for general HTML pages, demos, or web apps.
---

# UI Mockup Kit (`<meta name="axome-kit">`)

Use this skill **only** when the user asks for a UI/UX mockup, layout comparison, or component prototype styled like Axome. For ordinary HTML pages, interactive demos, visualizations, or real web apps, write plain HTML without these `<meta>` tags and open it directly in the Browser tool.

## Authoring Rules

1. **Opt in with `<!doctype html>` + one leading `<meta>` tag in `local://<name>.html`:**
   - `<meta name="axome-kit">` — injects live Axome `--color-*` / `--shadow-*` CSS tokens, the semantic CSS kit below, and zero-JS `[data-tabs]` switching.
   - `<meta name="axome-theme">` — injects live Axome theme tokens and `window.axome` / `axome:change` only, with no base styles or component classes.
   - Keep `<!doctype html>` so WebKitGTK, Chromium, and inline previews all render in standards mode. Because HTML5 auto-places a leading `<meta>` in `<head>`, you can omit `<html>`, `<head>`, CSS resets, and color hex tables.
2. **Present in the Browser pane:** after writing `local://<name>.html`, call `browser` with `{ "action": "open", "url": "local://<name>.html", "present": true }` to show it beside chat. You may call `screenshot` or `snapshot` to verify layout/contrast when useful.
3. **Iterate with `edit`:** Axome watches the local file and reloads the live Browser tab automatically on disk edits.
4. **Do not duplicate toolbar chrome:** the Browser tab already provides Reload and a Dark/Light theme toggle (plus Back/Forward, Web Inspector, and a Console/Network drawer on desktop). Only add a theme switcher inside the mockup if comparing themes side by side.

## Injected Theme Variables

Every active Axome theme token updates live when the user toggles Dark / Light in the Browser toolbar:

- **Polarity attribute:** `<html data-theme="dark">` or `<html data-theme="light">` updates live for pure-CSS polarity overrides.
- **Surfaces & borders:** `--color-ground`, `--color-surface`, `--color-raised`, `--color-edge`, `--color-edge-strong`
- **Text:** `--color-fg`, `--color-muted`, `--color-subtle`, `--color-bright`
- **Accent:** `--color-accent`, `--color-accent-dim`, `--color-accent-bright`, `--color-on-accent`, `--color-accent-bg`, `--color-selection`, `--color-warm`
- **Semantic:** `--color-danger`, `--color-danger-bright`, `--color-danger-bg`, `--color-success`, `--color-success-bright`, `--color-success-bg`, `--color-warning`, `--color-warning-bright`, `--color-warning-bg`, `--color-info`, `--color-info-bg`, `--color-teal`, `--color-teal-bg`, `--color-purple`, `--color-purple-bg`, `--color-pink`
- **Shadows:** `--shadow-popover`, `--shadow-focus-ring`, `--shadow-kbd-inset`

## Semantic CSS Kit (`<meta name="axome-kit">`)

- **Layout:** `.stack` (vertical 12px gap), `.stack-sm` (6px gap), `.row` (wrap flex 8px gap), `.row-nowrap`, `.grid-2`, `.grid-3`, `.ml-auto`, `.flex-1`, `.truncate`, `<hr class="divider">`
- **Surfaces:** `.ground`, `.surface`, `.card` (bordered 12px radius), `.raised` (elevated popover surface)
- **Type:** `.title`, `.lg`, `.sm`, `.xs`, `.bright`, `.muted`, `.subtle`, `.accent`, `.mono`, `<kbd>`
- **Buttons:** `.btn` + modifiers `.btn-accent`, `.btn-ghost`, `.btn-outline`, `.btn-danger`, `.btn-sm`, `.btn-xs`, `.btn-icon`
- **Status & feedback:** `.badge` (`.badge-accent`, `.badge-success`, `.badge-warning`, `.badge-danger`), `.alert` (`.alert-warning`, `.alert-danger`), `.dot` (`.dot-accent`, `.dot-success`, `.dot-warning`, `.dot-danger`), `.spin`
- **Collapsible sections (zero JS):** `<details class="disclosure"><summary>Heading</summary><div>Body</div></details>`
- **Inputs:** native `<input>`, `<select>`, `<textarea>`, checkboxes, radios, and range sliders are styled automatically.

## Declarative Tabs / Variant Switcher (Zero JS)

Add `data-tabs` on a container, `data-tab="id"` on triggers (`data-active="true"` for the default), and `data-panel="id"` on panels:

```html
<!doctype html>
<meta name="axome-kit">
<div class="stack" data-tabs>
  <div class="row">
    <button class="btn btn-xs" data-tab="a" data-active="true">Option A</button>
    <button class="btn btn-xs" data-tab="b">Option B</button>
  </div>
  <div class="card" data-panel="a">Panel A content</div>
  <div class="card" data-panel="b" hidden>Panel B content</div>
</div>
```

## Custom JS & Live Theme Events

Read `window.axome` (`{ polarity, colors }`) and listen to `window.addEventListener('axome:change', (e) => { const { polarity, colors } = e.detail; ... })` so live theme switches update your script without losing state. `colors` uses camelCase keys matching the CSS tokens (e.g. `accentDim`, `onAccent`, `dangerBg`, `edgeStrong`).
