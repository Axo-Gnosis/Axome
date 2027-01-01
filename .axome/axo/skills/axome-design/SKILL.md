---
name: axome-design
description: Axome's authoritative design system. Tokens, surfaces, type scale, shadows, motion, iconography, voice, and component recipes. Use this skill whenever you touch UI in Axome — building new components, refactoring styling, updating primitives, reviewing design choices, or designing a new surface (dialog, panel, row, menu). Trigger on any edit to src/app.css, src/lib/components/ui/**, or Svelte files under src/lib. Also use when questions arise about Axome's palette, typography, surface hierarchy, focus states, shadows, radii, or iconography. Supersedes extensions/handoff/ and extensions/Axome Design System/.
---

# Axome Design System

Warm base16 terminal palette. Peach accent. Dark-only. Dense by default. Flat chrome, rounded popovers, one accent color used sparingly. Type is small, tight, unhurried. The interface should disappear behind the work.

This file is the single source of truth. The live tokens live in `src/app.css`. When the two disagree, this file wins and `src/app.css` gets updated to match.

---

## 1 · How the system is consumed

Three places interact with tokens:

| Surface                                            | What it uses                             | Rule                                                                                     |
| -------------------------------------------------- | ---------------------------------------- | ---------------------------------------------------------------------------------------- |
| `src/app.css` `@theme` block                       | The canonical token set                  | Edit here first; Tailwind v4 emits utilities from it.                                    |
| Svelte components under `src/lib/components/ui/**` | Tailwind utilities emitted from `@theme` | Consume via utilities (`bg-surface`, `text-base`, `shadow-popover`). Never hardcode hex. |
| Feature components under `src/lib/components/**`   | Primitives from `ui/*`                   | Never reach for `bits-ui` directly. Never restyle what a primitive already does.         |

If you need a token that does not exist, add it to `@theme`, update this doc in the same commit.

---

## 2 · Color tokens

### 2.1 Base16 reference

Axome's palette is a warm base16 scheme. These are the raw ANSI slots. You rarely reference them directly; the named roles below are the usable API.

| Slot | Hex       | Role                |
| ---- | --------- | ------------------- |
| 00   | `#131313` | ground / black      |
| 01   | `#ff7672` | danger / red        |
| 02   | `#98ff7f` | success / green     |
| 03   | `#ffe572` | warning / yellow    |
| 04   | `#f29d84` | accent-dim / orange |
| 05   | `#763724` | warm brown          |
| 06   | `#ffb59f` | accent / peach      |
| 07   | `#fff3ef` | bright              |
| 08   | `#a59c99` | muted gray          |
| 09   | `#ffa29f` | danger-bright       |
| 10   | `#b7ffa5` | success-bright      |
| 11   | `#ffeea5` | warning-bright      |
| 12   | `#ffc0ad` | accent-bright       |
| 13   | `#ffcbbb` | pink                |
| 14   | `#ffddd3` | peach               |
| 15   | `#fffaf8` | max                 |

### 2.2 Surface hierarchy

Four steps, darkest to lightest. Every element sits on exactly one.

| Token     | Hex       | Where it lives                                                                                           |
| --------- | --------- | -------------------------------------------------------------------------------------------------------- |
| `ground`  | `#131313` | App background, terminal pane, editor canvas, active project tab fuses with this.                        |
| `surface` | `#201c1a` | Sidebars, panel headers, tab bars, inputs, default buttons. |
| `raised`  | `#2f2926` | Active sidebar tabs, command palette body, cards inside a panel, tooltip/dropdown body.                   |
| `overlay` | `#3c3532` | Menus, context menus, tooltips when they need extra lift above a `raised` surface.                       |

**Stepping rule.** Step up or down when you nest. Never same-level nesting (`raised` inside `raised`). If the container is `raised`, children step to `surface` (down) or `overlay` (up). Feature cards inside a `bg-raised` dialog go to `bg-overlay`; an input inside an `bg-overlay` card goes to `bg-surface`.

### 2.3 Borders

| Token         | Hex       | Use                                                              |
| ------------- | --------- | ---------------------------------------------------------------- |
| `edge`        | `#3a322e` | Default — dividers, panel borders, input borders, card outlines. |
| `edge-strong` | `#4a403a` | Emphasized separators under pressure. Rare.                      |

### 2.4 Foreground hierarchy

Strict. Darker values carry less visual weight. Use the _lowest_ level that works — the whole interface should feel calm.

| Token    | Hex       | Use                                                                               |
| -------- | --------- | --------------------------------------------------------------------------------- |
| `max`    | `#fffaf8` | Top-of-hierarchy labels: on-accent text (black-on-peach buttons), hero wordmarks. |
| `bright` | `#fff3ef` | Dialog titles, active states, card titles, hover-emphasized text.                 |
| `fg`     | `#e2e2e2` | Body text, default content, form labels.                                          |
| `muted`  | `#a59c99` | Secondary text, captions, default icon color, inactive tab labels.                |
| `subtle` | `#6e6864` | Disabled text, timestamps, tertiary detail, placeholder.                          |

### 2.5 Accent

One warm peach. The brand color. Used for activity, focus, the active-view indicator in the activity bar, primary CTAs, commit hashes, the agent "working" pulse.

| Token           | Hex                      | Use                                                                                 |
| --------------- | ------------------------ | ----------------------------------------------------------------------------------- |
| `accent`        | `#ffb59f`                | Foreground accent. Text, icons, focused input border, tab underline.                |
| `accent-dim`    | `#f29d84`                | Filled accent surface — primary CTA background.                                     |
| `accent-bright` | `#ffc0ad`                | Hover of a filled accent surface. Primary button hover goes _brighter_, not darker. |
| `accent-bg`     | `rgba(255,181,159,0.13)` | Tinted fill for selected rows, active-accent chips.                                 |

**Rule.** One accent, used sparingly. If you catch yourself painting decoration with it, stop.

### 2.6 Semantic

| Purpose     | `fg`      | `bright`         | `bg`         | `border`        |
| ----------- | --------- | ---------------- | ------------ | --------------- |
| **Danger**  | `danger`  | `danger-bright`  | `danger-bg`  | `danger-border` |
| **Success** | `success` | `success-bright` | `success-bg` | `success/40`    |
| **Warning** | `warning` | `warning-bright` | `warning-bg` | `warning/40`    |

**Alert recipe:**

```html
<div class="border border-danger-border bg-danger-bg text-danger-bright">…</div>
```

Session state lives on **status dots**, not on badges or alert banners. Inbox rows use a reason glyph and text instead (§11.21).

### 2.7 Extended decorative

`selection` (text-selection bg), `warm` (deep brown), `pink`, `peach` (peach-light). Use only for decorative highlights. Never for semantic state.

---

## 3 · Type

### 3.1 Families

**Interface (`font-sans`):** `Paper Mono UI`, bundled default. Paper Mono v1.000 (100–800) with all six features on the face: coding ligatures `ss01`, duospace `ss02`, narrow space `ss03`, small arrows `ss04`, single-story a `cv01`, slashed zero `zero`. Everything that isn't code, a path, or a key cap. The `--font-sans` chain is `'Paper Mono UI', 'Symbols Nerd Font Mono', system-ui, sans-serif`.

**Code (`font-mono`):** `Paper Mono`, bundled default. Same file, but only `ss01`, `ss04`, `cv01`, `zero`; duospace and narrow space change advance widths and would break Monaco columns and the xterm cell grid. Used by the editor, diffs, mono UI text and terminal; terminal ligatures come from the xterm character joiner (`terminal/ligatures.ts`). The `--font-mono` chain is `'Paper Mono', 'Symbols Nerd Font Mono', monospace` — no SF Mono, JetBrains, or Cascadia in the chain.

**Icon fallback:** Symbols Nerd Font Mono (Nerd Fonts v3.5.1) is bundled behind Paper Mono in both chains and fills Nerd Font icon glyphs per glyph. Keep its face free of `unicode-range` so the terminal font preload fetches it before xterm builds its glyph atlas.

**Features live on `@font-face`, not on elements.** Never add `font-feature-settings` to components; a user-chosen family must not inherit Paper Mono's stylistic sets.

**User override:** Settings → Appearance → Typography (`typography` in global `settings.jsonc`) puts a freeform family ahead of each bundled chain at runtime; terminals may override the code font. Components therefore reference `font-sans` / `font-mono` / `var(--font-*)` and never hardcode a family; canvas-measured surfaces (Monaco, xterm) read `settings/state/typography.svelte.ts`.

Mono is for _data_: session IDs, file paths, kbd keys, timestamps, branch names, kicker labels, terminal output.

### 3.2 Scale

All sizes ship as Tailwind utilities (`text-2xs` … `text-5xl`). Use the named scale; no new `text-[…]` literals in new code.

| Utility     | Size             | Line height | Weight default | Use                                               |
| ----------- | ---------------- | ----------- | -------------- | ------------------------------------------------- |
| `text-2xs`  | 10.4px · 0.65rem | 1.2         | 500            | Micro-labels, badges, kbd.                        |
| `text-xs`   | 10.9px · 0.68rem | 1.25        | 500            | Section labels (UPPERCASE), button-xs, subtitles. |
| `text-sm`   | 11.5px · 0.72rem | 1.3         | 400            | Small buttons, dense list rows, tooltips, tabs.   |
| `text-base` | 13.1px · 0.82rem | 1.4         | 400            | **Default UI body.** Buttons, inputs, labels.     |
| `text-md`   | 13.6px · 0.85rem | 1.4         | 600            | Card titles, provider labels, emphasized rows.    |
| `text-lg`   | 14.4px · 0.9rem  | 1.4         | 600            | Section headers inside dialogs.                   |
| `text-xl`   | 16px · 1rem      | 1.35        | 700            | Settings section headings, view headers.          |
| `text-2xl`  | 17.6px · 1.1rem  | 1.3         | 700            | Card titles in hero contexts.                     |
| `text-3xl`  | 20px · 1.25rem   | 1.2         | 700            | Empty-state headings, section hero.               |
| `text-4xl`  | 24px · 1.5rem    | 1.15        | 500            | Settings H2, page titles.                         |
| `text-5xl`  | 32px · 2rem      | 1.1         | 500            | Onboarding hero, wordmark.                        |

**Weights move with the scale.** Chrome sizes (`xxs`/`xs`) sit at 500, body sizes (`sm`/`base`) at 400, emphasis (`md`/`lg`) at 600, headings (`xl`/`2xl`) at 700, hero (`4xl`/`5xl`) at 500 so the warm background does the emotional lifting.

### 3.3 Tracking

- Default tracking for Paper Mono.
- `tracking-wide` + `uppercase` on section labels (`START`, `RECENT`).
- `tracking-tight` (letter-spacing: -0.01em) on hero wordmarks only.

---

## 4 · Iconography

### 4.1 Hugeicons for UI chrome

- All UI icons come from `@hugeicons/core-free-icons` (free, Stroke Rounded), imported directly by their `*Icon` export name. There is no barrel.
- Render through `$lib/icons/Icon.svelte` (`<Icon icon={Search01Icon} size={14} />`). Icons are data: registries and props hold `IconData`, not components. Import the type from `$lib/icons/Icon.svelte`.
- Native stroke width is 1.5. Override `strokeWidth` only for tiny glyphs (checkbox check/minus use 3).
- Sizes by context:
  - **9–11px** — badges, status glyphs.
  - **12px** — inline with `text-sm` chrome (kbd hints, command palette icons).
  - **14–16px** — buttons, menu items, panel header actions.
  - **14px tall** — the Axome logo in the sidebar header.
  - **28–30px** — empty-state hero icons.
- Color inherited from `color:`. Match the surrounding text role (`text-muted` secondary, `text-bright` hover, `text-accent` active, `text-danger`/`text-success`/`text-warning` for semantics).
- Config-supplied names (task icons) render through `$lib/icons/NamedIcon.svelte` with a required fallback.
- When choosing a new icon, reuse the variant already used for the same concept: close `XIcon`, delete `Delete02Icon`, search `Search01Icon`, settings `Settings01Icon`, folder `Folder01Icon`.
- Never add `@hugeicons/svelte`: its wrapper doesn't re-render when the `icon` prop changes.

### 4.2 Brand SVGs

Raw assets live under `src/lib/assets/` and are imported (`?url`), never served from a public folder, so Vite hashes them and a missing file fails the build. There is no `static/` directory.

- `axome.svg` — app logo, cropped to its artwork: size it by height (`h-3.5 w-auto`), never in a square box. `github.svg`, `nixos.svg`.
- Monochrome marks (wordmarks, Nix) paint through `MaskIcon` so they take the text color. Supply `label` for meaningful standalone images; omit it for decorative marks inside labelled controls.

### 4.3 File-type icons

`src/lib/assets/bearded/*.svg` (Bearded Icons, ~400 files, plus Axome's logo). `src/lib/icons/fileIconMap.ts` resolves a filename or path to an icon name, using upstream Bearded's file-name and extension mappings plus Axome overrides; `FileIcon` maps the name to its bundled URL.

### 4.4 Emoji ban

Never. No unicode-character-as-icon either. If you need a glyph, use Hugeicons or a bundled brand SVG.

---

## 5 · Radii

Axome is flat by default. Rounding exists only where a surface visibly _floats_ or a chip explicitly wants to read as a pill.

Values are Tailwind v4's: `rounded-sm` and bare `rounded` are both 4px (v3's 2px `rounded-sm` is now `rounded-xs`, unused).

| Utility        | Size   | Use                                                                                                             |
| -------------- | ------ | --------------------------------------------------------------------------------------------------------------- |
| `rounded-none` | 0      | Sidebar and tab bar chrome, tabs, panel headers. The default for chrome.                                        |
| `rounded`      | 4px    | Inputs, select triggers, the segmented `TabsList`. The lightest rounding that reads as "this element is a control." |
| `rounded-sm`   | 4px    | Checkbox, menu items, `Chip`.                                                                                   |
| `rounded-md`   | 6px    | Kbd chips, `ToggleChip`, code blocks.                                                                           |
| `rounded-lg`   | 8px    | Buttons, icon buttons, dropdown and context menu content, tooltips, card alerts, palette items. Floating surfaces. |
| `rounded-xl`   | 12px   | Command palette, `WindowDialog`, markdown-rendered `kbd`.                                                       |
| `rounded-2xl`  | 16px   | `Dialog.Content` only. The largest radius in the app.                                                           |
| `rounded-full` | 9999px | Status dots, badges, switch, slider, avatars.                                                                   |

**Rule.** Chrome (sidebars, tab bars, tabs) is square. Only things that _detach from_ the chrome — buttons, dialogs, menus, tooltips, the command palette — carry rounding. Status dots are circles because they are dots.

---

## 6 · Shadows

Elevation shadow is reserved for **floating surfaces only**. Cards, buttons, inputs, sidebars, panel headers — no shadow. They use surface steps + borders to establish hierarchy. The inbox selection edge glow (§11.21) signals path identity, not elevation.

| Token               | Value                              | Use                                                                        |
| ------------------- | ---------------------------------- | -------------------------------------------------------------------------- |
| `shadow-popover`    | `0 16px 48px rgba(0,0,0,0.5)`      | Command palette, dropdowns, context menus, tooltips, toasts. Nothing else. |
| `shadow-kbd-inset`  | `inset 0 -1px 0 var(--color-edge)` | Kbd chips — the key-cap bottom-edge cue.                                   |
| `shadow-focus-ring` | `0 0 0 2px rgba(255,181,159,0.35)` | Focus outline for interactive non-input elements. See §8.                  |

**Never use Tailwind's default `shadow-sm` / `shadow-md`**. Their values don't match the warm background. If you feel a card needs elevation, you probably need to step to the next surface token instead.

---

## 7 · Motion

### 7.1 Easing

| Utility          | Value                           | Use                                                           |
| ---------------- | ------------------------------- | ------------------------------------------------------------- |
| `ease-out-expo`  | `cubic-bezier(0.16, 1, 0.3, 1)` | Dramatic entrances — dialog appear, command palette drop.     |
| `ease-out-quart` | `cubic-bezier(0.25, 1, 0.5, 1)` | Default for everything else.                                  |
| `ease-default`   | `cubic-bezier(0.2, 0, 0, 1)`    | Pane-level transitions where `ease-out-quart` feels too soft. |
| `ease-drawer`    | `cubic-bezier(0.22, 1, 0.36, 1)` | Left drawer docking/sliding and right panel opening/closing. |

### 7.2 Duration

| Utility            | Value | Use                                                            |
| ------------------ | ----- | -------------------------------------------------------------- |
| `duration-instant` | 80ms  | Color shifts on color-only hover that shouldn't feel animated. |
| `duration-fast`    | 150ms | **Default** for color/border/opacity transitions.              |
| `duration-med`     | 240ms | Dropdown open, tooltip appear, toast in.                       |
| `duration-slow`    | 400ms | Dialog open, pane drag settle.                                 |

### 7.3 Named animations

| Class                  | What it does                                  | Where                                                   |
| ---------------------- | --------------------------------------------- | ------------------------------------------------------- |
| `beam-sweep-x` / `beam-sweep-y` | 3s horizontal or vertical gradient sweep | `TabBeam` loading track (used by `NotificationItem.svelte`). |
| `animate-working-wave` | 3s muted → peach foreground color wave       | Live chat “Working for …” label only.                   |
| `animate-working-dot`  | Staggered muted → peach color activity       | The three inline dots beside the live working label.   |

The beam is not generic and must not be reused for working status. Working animations are named in `src/app.css` `@theme`, use only `muted`, `accent`, and `accent-bright`, and never bounce or scale. The label's gradient is clipped to foreground text, not a gradient surface. Disable both animations under `prefers-reduced-motion`, leaving a legible static label and dots. Stop and its Esc key cap remain unanimated. Other motion uses color/opacity transitions with the duration + easing tokens above.

### 7.4 Interaction rules

- **No scale on press.** Axome is a dev tool; shrinking on click feels wrong.
- **Color shifts toward `bright`**, never brightness filters.
- **Swept lists are instant, pointed controls fade.** Any list the cursor sweeps across — file tree, sidebar lists, diff stacks, menu items, settings nav and list rows — takes no color transition at all: the highlight applies and clears on the first frame, VS Code-style. A fade never becomes visible during a fast sweep, so don't put `transition-colors` on row hovers. Single click targets (buttons, inputs, chips, tabs) keep the `transition-colors` fade.
- **Resize handles are instant.** No animation on drag.
- **Entrance fade** via CSS `BlurFade` stays limited to stage-level entrances: empty state, new-session picker. Fixed 6px blur and upward Y entrance; defaults are `duration={0.4}` and `yOffset={8}`, with `delay` for sequencing. Headers may use `duration={0.5}` and `yOffset={10}`. Don't blanket every render.

---

## 8 · Focus states

Axome uses two mechanisms depending on element type. Pick the right one per primitive.

### 8.1 Border-swap (inputs)

Inputs, textareas, the command input — change border color on focus.

```html
<input class="border border-edge bg-surface outline-none focus:border-accent" />
```

No outline, no ring. The border change is the whole focus indicator.

### 8.2 Focus ring (non-input interactive elements)

Buttons, icon buttons, tabs, menu triggers, list rows — show a ring on `:focus-visible` only so it stays invisible to mouse users.

```html
<button class="focus-visible:shadow-focus-ring focus-visible:outline-none">…</button>
```

**Never use Tailwind's `ring-*` utilities.** They layer another shadow on top of whatever the element already has; we use the token `shadow-focus-ring` directly so it's clearly a focus indicator, not decoration.

If an element already has a `shadow-popover` (dropdowns, tooltips that are themselves focusable), you may combine with `shadow-[var(--shadow-focus-ring),var(--shadow-popover)]` — the focus ring wins on top.

---

## 9 · Spacing & density

Axome is dense but not cramped. Stay on the Tailwind 4px scale. Common rhythms:

- **Inline gap** — `gap-1.5` (6px) tight, `gap-2.5` (10px) default, `gap-4` (16px) generous.
- **Row height** — `h-7`/`h-8` (28–32px) for list rows, `h-6` (24px) for compact sidebars.
- **Card padding** — `p-3` default, `p-4`/`p-5` for dialog content.
- **Panel headers** — `px-3 py-2` (12px horiz × 8px vert).
- **List item padding** — `px-3 py-1.5`.

Fixed chrome dimensions (these are load-bearing):

- Window header line: **36px** (`h-9`). The left sidebar header, the tab strip and the right panel's title (`SidebarPanel`) sit side by side, so their bottom borders must form one line. Headers further down stay at 32px (`PanelHeader`).
- Window footer line: **36px** (`h-9`), for the same reason: the left sidebar footer and the terminal status bar. The logo opens the sidebar header; the **Float Sidebar** toggle closes the footer.
- Sidebar rail: **36px** wide (`RAIL_WIDTH_CLASS`, `w-9`), matches the left sidebar's logo column and the tab bar's **Expand tabs** button column.
- Kbd chip: **24px** tall (`h-6`).
- Status dot: **8px** circle.

If you catch yourself writing `p-[11px]` or `h-[33px]`, step back to one of the above.

---

## 10 · Voice & tone

Terse, terminal-native, developer-to-developer. No marketing copy. The reader has shipped software before.

### Casing

- **Title Case** — menu labels, buttons, tab titles (`Open Repository`, `New Session`, `Discard All`).
- **UPPERCASE + letter-spacing** — sidebar section dividers (`START`, `RECENT`), via `text-xs font-semibold tracking-wide uppercase text-muted`.
- **lowercase.with-dots** / **kebab-case** — filenames, branches, commands (`main`, `src-tauri`, `app:dev`).
- **Sentence case** — longer prose inside dialogs and empty-state bodies.

### Pronouns

- **"You"** is used sparingly and only when the user performed the action: _"You have 3 unsaved files."_
- Never _"we"_ or _"our"_. Axome does not personify itself.
- **One exception: the new-chat hero.** Its headline pair speaks as axo, to the person about to start work, and may say _"we"_, _"let's"_ and _"I"_ (`greetings.ts`). It is the only copy with a voice of its own; chrome, notes, dialogs and errors around it stay factual.

### Vocabulary

- **Session** — a running coding-agent process tied to a project.
- **Project** — a local git repository the user has added.
- **Provider** — the backing CLI.
- **Pane / Tab** — visual containers inside a project view.
- **Stage / Unstage / Discard / Stash** — git verbs, never translated.
- **Live / Idle / Exited / Failed** — session statuses.

### Examples

- Empty state: _"Axome"_ / _"Agentic Development Environment"_.
- Destructive confirm: _"This will permanently discard all unstaged changes and remove untracked files. This cannot be undone."_
- Session exit: _"Session exited. Showing restored terminal history."_

### Banned

- Emoji. Emoticons. Exclamation marks in chrome.
- _"Let's get started!"_, _"Sure thing!"_, _"Oops!"_, _"Whoops"_, _"Awesome!"_. The hero's dry _"Let's…"_ lines are the exception above; they still take no exclamation marks.
- Generic "Are you sure?" confirms. State what will happen, factually.

---

## 11 · Component recipes

These are the authoritative sizes + variants for each primitive. If a primitive in `src/lib/components/ui/*` disagrees with what's here, the primitive is wrong.

### 11.1 Component shape

Every primitive under `ui/*` follows this exact shape:

```svelte
<script lang="ts" module>
  import { tv, type VariantProps } from 'tailwind-variants'

  export const fooVariants = tv({
    base: '…',
    variants: { variant: { … }, size: { … } },
    defaultVariants: { variant: '…', size: '…' }
  })

  export type FooVariant = VariantProps<typeof fooVariants>['variant']
  export type FooSize = VariantProps<typeof fooVariants>['size']
</script>

<script lang="ts">
  import { cn } from '$lib/utils/cn'
  import type { HTMLAttributes } from 'svelte/elements'
  import type { Snippet } from 'svelte'

  let {
    variant = '…',
    class: className,
    children,
    ...rest
  }: HTMLAttributes<HTMLElement> & {
    variant?: FooVariant
    class?: string
    children?: Snippet
  } = $props()
</script>

<element data-slot="foo" class={cn(fooVariants({ variant }), className)} {...rest}>
  {#if children}{@render children()}{/if}
</element>
```

Rules:

- `<script lang="ts" module>` for variants + types.
- `data-slot="foo"` on root.
- `cn(fooVariants({…}), className)` — user `className` always last so callers can override.
- `{...rest}` spread last.
- `{#if children}{@render children()}{/if}` — never unconditional.
- Filename is PascalCase, prefixed with the component so editor tabs stay unambiguous (`DropdownMenuItem.svelte`, `SidebarRow.svelte`); the folder is kebab-case (`dropdown-menu/`, `sidebar-row/`).
- Folder has `index.ts` re-exporting default + variant types.
- Compound components (`dropdown-menu`, `context-menu`, `dialog`, `popover`, `tabs`, `tooltip`, `command`, `alert`, `resizable`) export short part names (`Root`, `Trigger`, `Content`, `Item`, …) and are consumed as a namespace: `import * as DropdownMenu from '$lib/components/ui/dropdown-menu'` → `<DropdownMenu.Item>`, `<Dialog.Content>`, `<Alert.Root>`. Never long names like `DropdownMenuItem`. The namespace name wins collisions: rename the local identifier, and inside `ui/*` alias raw bits imports (`Dialog as DialogPrimitive`).
- Standalone components, variant functions and types stay named exports, imported alongside the namespace: `import { InfoTooltip } from '$lib/components/ui/tooltip'`, `import { PaletteDialog, commandItemVariants } from '$lib/components/ui/command'`.

### 11.2 Button

`variant`: `default | ghost | text | outline | destructive | accent`
`size`: `default | sm | xs | icon`

| Variant     | Classes                                                                           |
| ----------- | --------------------------------------------------------------------------------- |
| default     | `bg-surface border border-edge text-fg hover:border-accent/40 hover:text-bright`  |
| ghost       | `bg-transparent border-none text-muted hover:bg-surface hover:text-bright`        |
| text        | `bg-transparent border-none rounded-none text-muted hover:text-bright`            |
| outline     | `bg-transparent border border-edge text-fg hover:border-accent hover:text-bright` |
| destructive | `bg-danger-bg border border-danger-border text-danger hover:text-danger-bright`   |
| accent      | `bg-accent-dim border border-accent-dim text-ground hover:bg-accent`              |

| Size    | Classes                |
| ------- | ---------------------- |
| default | `px-4 py-2 text-base`  |
| sm      | `px-3 py-1.5 text-sm`  |
| xs      | `px-2.5 py-1 text-xs`  |
| icon    | `size-7 p-0`           |

Base: `inline-flex shrink-0 items-center justify-center gap-2 whitespace-nowrap rounded-lg font-medium transition-colors focus-visible:shadow-focus-ring focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50`. Labels never wrap or squeeze; constrain the surrounding layout instead.

### 11.3 IconButton

Ghost icon-only button (`iconButtonVariants`: `size`: `sm` `w-5 h-5` default | `md` `w-7 h-7`; `tone`: `default` | `danger`; `active`: `boolean`) with optional `tooltip: string` (which also drives `aria-label`; omit only when nested inside another tooltip or covered by `ariaLabel`) and optional `shortcut: string`.

`active` also supplies `aria-pressed`: omitted for non-toggles, explicitly `false` for inactive toggles. Tooltip placement defaults to `bottom`; callers specify only other sides.

### 11.4 Input / Select / Textarea

`inputVariants` in `ui/input/Input.svelte` owns the shared field recipe, re-exported from `ui/input`:

`w-full bg-surface border border-edge rounded px-2.5 py-1.5 text-base text-fg outline-none placeholder:text-subtle focus:border-accent transition-colors`.

Textarea adds only `resize-none`. Native attributes pass through; Textarea exposes typed `HTMLTextareaAttributes` and `data-slot="textarea"`.

**Select** is `ui/select`, a Bits UI select (never a native `<select>`: WebKitGTK draws its popup with system chrome). The trigger reuses `inputVariants` plus a trailing `ArrowDown01Icon` and the open state's accent border; the list reuses the menu recipe (`menuContentVariants({ source: 'select' })`, `menuItemClass`) at least as wide as the trigger, with an accent check on the selected row. Use `SimpleSelect` (`items`, `value`, `onValueChange`, `placeholder`) for flat lists; compose `Select.Root/Trigger/Content/Item/Group/GroupHeading` for groups or custom rows.

Focus uses border-swap (see §8.1). No outline.

### 11.5 Kbd

`inline-flex items-center justify-center h-6 min-w-6 px-1.5 rounded-md border border-edge bg-surface font-mono text-sm font-medium text-fg shadow-kbd-inset select-none pointer-events-none`.

`KeyHint` (also `ui/kbd`) is the unboxed form for a key named inside a control or a line of hints: `font-mono text-2xs font-normal text-muted`, e.g. `Move Here <KeyHint keys="Enter" />` in a button. Use `Kbd` when the key stands alone as a chip, `KeyHint` when it rides along with a label.

### 11.6 Badge

Pill, `rounded-full`. `inline-flex items-center px-2 py-0.5 text-xs uppercase tracking-wide font-medium`.

| Variant | Classes                      |
| ------- | ---------------------------- |
| default | `bg-edge text-muted`         |
| success | `bg-success/15 text-success` |
| warning | `bg-warning/15 text-warning` |
| danger  | `bg-danger/15 text-danger`   |
| accent  | `bg-accent-bg text-accent`   |

Badges carry **information**, not state. For session state see §11.7 and the inbox exception in §11.21.

### 11.7 Status dot

`ui/status-dot`: `StatusDot` with `tone`, `size` (`sm` = `size-1.5`, `md` = `size-2` default, `lg` = `size-2.5`) and `corner` (pinned bottom-right of an icon, cut out with a `border-ground` border since `ring-*` is banned). Pass `label` when the dot is the only carrier of its state. `statusToneText` maps a tone to its text colour; `ToneStatus { tone, text }` is the shared state shape for anything that shows a dot plus a description.

| Status    | Fill         | Animation      |
| --------- | ------------ | -------------- |
| `idle`    | `bg-muted`   | —              |
| `working` | `bg-accent`  | —              |
| `waiting` | `bg-warning` | —              |
| `success` | `bg-success` | —              |
| `danger`  | `bg-danger`  | —              |

Active states (`working`, `danger`) may add a 3px halo via `shadow-[0_0_0_3px_rgba(…)]` at 15% opacity.

### 11.8 Tab

**Split-pane tab** (`TabButton` inside `TabStrip`, `RightSplitPane.svelte`): `h-full shrink-0 gap-1.5 border-r border-edge/50 pr-1.5 pl-2.5 text-xs`. Active = `bg-ground text-bright`. Inactive = `bg-transparent text-muted hover:bg-raised/60 hover:text-fg`. No beam; the background change is the indicator. Temporary (preview) tabs render italic until promoted via double-click.

Close affordance (`Cancel01Icon`, 12px): `opacity-70` on active, `opacity-0` on inactive, revealing to `opacity-100` on hover/focus, `text-muted hover:bg-overlay hover:text-bright`.

`TabButton` keeps its native `auxclick` listener bound and checks the optional consumer callback inside it. Locking disables the callback, not the listener; conditionally removing a spread handler can leave a stale native listener calling `undefined`.

### 11.9 Dialog

`Dialog.Content` = `w-full max-w-[480px] bg-raised border border-edge rounded-2xl shadow-popover p-5`. Inside it, cards step to `bg-overlay`; inputs step to `bg-surface`. `Dialog.Title` is `text-base font-semibold text-bright`; `Dialog.Description` is `leading-relaxed whitespace-pre-line text-muted`; `Dialog.Header` is `mb-2.5`; `Dialog.Footer` is `mt-5 flex justify-end gap-2.5`.

Overlay: `fixed inset-0 bg-ground/70 backdrop-blur-sm`. The one place blur is used.

**Window dialog.** `WindowDialog` (standalone export of `ui/dialog`) is the shell for a modal that reads as a window over the app: `fixed inset-x-[4vw] inset-y-[4dvh] mx-auto max-w-7xl rounded-xl border border-edge bg-ground shadow-popover`, panes laid out by the caller. Its modal boundary is the visible window, so a backdrop click dismisses it like Esc; it registers with the modal registry. Settings is the user today; reach for it before overriding `Dialog.Content` into a large surface.

### 11.10 Dropdown / context menu

`src/lib/components/ui/menu-recipe.ts` owns the shared content, item, indicator, group-heading, shortcut and separator classes for both families. Every wrapper in `ui/dropdown-menu` and `ui/context-menu` sits on it, follows shadcn-svelte's shape (bits primitive props + bindable `ref` + `data-slot`), and the two families export identical parts: `Content`, `Item`, `CheckboxItem`, `RadioGroup`, `RadioItem`, `Group`, `GroupHeading`, `Separator`, `Shortcut`, `SubTrigger`, `SubContent`, plus `Root`/`Trigger`/`Sub` primitive re-exports. Bits options (`closeOnSelect`, `textValue`, `side`, `sideOffset`, `align`, …) pass straight through.

Content (`menuContentVariants`) = `z-50 min-w-[180px] overflow-x-hidden overflow-y-auto rounded-lg border border-edge bg-raised py-1 text-sm shadow-popover`, capped at the bits available-height var so tall menus scroll. **Menus default to `text-sm`**; don't re-add it per call site. SubContent uses the same recipe.

Items = `relative flex cursor-pointer items-center gap-2 rounded-sm px-3 py-1.5 text-fg select-none outline-none focus-visible:shadow-focus-ring`. State is all data attributes, so consumers never pass styling state:

- Highlight: `data-highlighted:bg-surface` (no `hover:`/`focus:`). Fills are guarded with `not-data-disabled:`.
- Disabled (`data-disabled`): `cursor-not-allowed text-muted/50`, no fill. Bits rejects selection before running the consumer action.
- Destructive (`destructive` prop → `data-destructive`): `text-danger`, highlight `bg-danger-bg`, icons `text-danger`.
- `inset` prop → `data-inset:ps-8`, lining text up with checkbox/radio labels. Available on Item, SubTrigger and GroupHeading.
- Icons: `[&_svg]:shrink-0`; SVGs without a `text-` class render `text-muted`. No automatic size: pass `size={14}` on `Icon`.

Use `onSelect` on Item for mouse and keyboard activation; `onclick` is not part of the wrapper contract. Bits checks disabled before the action and closes afterwards, so an action may mark itself busy or open a dialog without leaving its menu and body lock behind. `event.preventDefault()` on the selection event cancels closing; `closeOnSelect={false}` keeps the menu open intentionally.

CheckboxItem / RadioItem = item recipe + `ps-8`, with the indicator (`CheckIcon`, or `CircleIcon` at `size-2 fill-current`, rendered by `Icon`) absolutely placed in the left padding. `closeOnSelect={false}` keeps the menu open.

GroupHeading = `px-3 py-1 text-xs font-medium uppercase tracking-wide text-muted`. It must sit inside `Group` or `RadioGroup` (bits group context).

Shortcut = `<span>` with `ms-auto ps-6 text-xs text-subtle`, placed last in an item.

Separator = `mx-2 my-1 h-px bg-edge`.

### 11.11 Reserved (former decorative card removed)

Do not add decorative gradient cards. Use `bg-surface` with a 1px `edge` border and surface steps instead.

### 11.12 Command palette

`paletteSurfaceVariants` in `ui/command` owns the shared shell (`bg-raised border border-edge rounded-xl shadow-popover`), and `PaletteDialog` wraps it for modal palettes (`CommandCenter.svelte`, `Browser.svelte`: `max-w-3xl`, 12px viewport gutters, top at 15vh, height capped at 80dvh, backdrop dismiss). A palette asked for from a control opens against that control instead, as a `Popover.Content` with the same surface (`Browser` given an `anchor`: the composer's Attach and folder buttons, `side="top"`, `w-176`); a second press of the control closes it. Reach for the centred dialog only when nothing on screen asked. Inline/popover palettes (`PromptSuggestions.svelte`, `ModelPicker.svelte`) reuse `paletteSurfaceVariants`, `commandItemVariants`, `commandGroupHeadingVariants`, `paletteEmptyVariants`, and `Command.List` scroll-padding. `PaletteFooter` is data-driven (`hints` + `dismiss`, prepending `↑`/`↓ navigate` and trailing `Esc` automatically) — never hand-roll `<Kbd>` footer markup in consumers. A palette that ends in a commit instead of a pick (Browser choosing a destination) passes `children`: the target on the left in mono, one `accent` `xs` button with a `KeyHint` on the right. While that commit runs, `PaletteDialog`'s `dismissible={false}` ignores Esc and backdrop clicks. Folder previews step down to `bg-surface`.

### 11.13 Toast / notification

Use `shadow-popover` + surface `bg-overlay`. Enter with `toastIn` (fade + slight Y offset, `duration-med` with `ease-out-expo`).

### 11.14 Alert (inline, non-floating)

```html
<div class="border-{semantic}/40 bg-{semantic}-bg text-{semantic}-bright border">…</div>
```

Variants: `info` (use `accent`), `success`, `warning`, `danger`. Leading icon uses the strong color (`[&>svg]:text-{semantic}`). Alerts are inline — no shadow.

`layout`: `card` (default, `rounded-lg px-3 py-2.5 text-sm`) | `banner` (`rounded-none border-x-0 border-t-0 px-2.5 py-1.5 text-xs`). Use `banner` for edge-to-edge Git notices instead of overriding card classes.

### 11.15 Rail and applets

Everything on the right rail and in the sidebar footer uses `RailButton` (`app-shell/sidebar/RailButton.svelte`): an `IconButton size="md"` with `tooltipSide` (default `'right'`), `active` pinning the hover look, and a bottom-right `StatusDot corner` unless `status` is idle or `showStatusDot` is `false`. Bits triggers wrap it through their `child` snippet.

- **Left sidebar header** (`LeftSidebar.svelte`, `h-9`): `AppInfo` (Axome logo wrapping `RailApplet` with runtime stats and GitHub link) + **AXOME** button (starts a new chat in Space); right side has conditional **Recover plan chat** (`HistoryIcon`, when recoverable seeds exist) + **Open project** (`FolderAddIcon`).
- **Left sidebar footer** (`LeftSidebar.svelte`, `h-9`): **Settings** (`RailButton`, opens Settings and carries the settings-issue dot), **Notifications** (`NotificationsApplet`), **Subscriptions** (`SubscriptionsApplet`, `showStatusDot={false}`), **Machines** (`MachinesApplet`), and on the right the **Float Sidebar** toggle (`IconButton`, `LayoutAlignLeftIcon`, `active={!pinned}`, `toggle-sidebar` / `Ctrl+Alt+B`).
- **Right rail** (`UnifiedRightRail.svelte`, `w-9`): project panels **Files** (`FolderOpenIcon`), **Git** (`GitBranchIcon`, change-count badge and operation dot), and **Notes** (`NoteIcon`); a hairline divider and active chat panels via `ChatRailItems` (**Session** `ProgressRing`, **Toolbox**, **Session Files**, conditional **Memory**, **Subagents & Teams**, **Background Jobs**, conditional **Plan**); **Nix** (`NixApplet`) docked at the bottom.

Panel applets (`AppInfo`, `NotificationsApplet`, `SubscriptionsApplet`, `MachinesApplet`, `NixApplet`) wrap `RailApplet`: a popover with a header (icon tile, label, status line), a body, and an optional action row. Every applet:

- renders nothing when it has nothing to offer;
- exposes its state as one `ToneStatus { tone, text }`; the corner dot, the tooltip `"<label> · <text>"`, the aria name and the panel status line all derive from it, so state is never shown by colour alone;
- stays cheap while closed: work it owns runs only while open; per-folder activation belongs to `WorkbenchView`;
- styles panel rows with `appletRowClass` (menu-item highlight to `bg-surface`, no hover transition) and section labels with `appletHeadingClass`.

### 11.16 Spinner

`ui/progress`: `Spinner` is the one loading indicator: Hugeicons `RefreshCwIcon` rendered by `Icon`, whose paths spin around the viewBox center (`*:origin-[12px_12px] *:animate-spin`). Never spin the element box: at fractional display scales WebKit snaps a spinning layer to device pixels and the glyph swings off-center. It paints in `currentColor`, so tint it with a text class (`text-muted` in headers, inherited inside filled chips). Pass `label` when it is the only loading cue; it then reads as `role="status"`.

Views that keep themselves current carry no Refresh buttons; a section shows a `Spinner` beside its heading or in its toolbar only while a background refresh runs. A view with no live source keeps its Rescan button and swaps the icon for `Spinner` while scanning. Don't hand-roll another spinning icon.

### 11.17 Settings

`features/settings/dialog/SettingsDialog.svelte` sits in a `WindowDialog` (§11.9). Left: a `w-60 bg-surface` sidebar with an `h-12` Settings header, uppercase group labels (App, Agent, Workspace, Languages), page rows `gap-0.5` apart (selected `bg-accent-bg text-bright`, hover `bg-raised`, no hover transition; selection and hover never share a colour), and — only when the page scrolls — its sections as sub-entries on a left hairline (current one `border-accent`). Right: an `h-12` title bar (page name, Close), then a centred `max-w-3xl` column with the page description and host caption, then the view.

Views compose two layout pieces and nothing else for structure:

- `SettingsSection` — `text-xl` heading, optional description and `actions`, hairline between sections. Every section is a sidebar sub-entry, so titles are short Title Case nouns.
- `SettingRow` — label (`text-base text-fg`) and description (`text-sm text-muted`) left, control right; `stacked` for paths, free text and lists. It renders a `<label>`; use `as="div"` for multi-control rows.

No cards: hierarchy comes from spacing and hairlines. User-entry lists inside a section are hairline-divided rows.

### 11.18 Chip and model picker

`ui/chip` `Chip` is the inline token used for composer parts and `@role` names: `rounded-sm px-1`, `default` (`bg-raised text-fg`) or `accent` (`bg-accent-bg text-accent`) tone, mono for `@role`.

Every model choice uses `ModelPicker` (`features/chat/elements/model-picker`), never a select or text field. One single-column popover (`paletteSurfaceVariants` at `w-96`, `max-w-[calc(100vw-1rem)]`) sets the model, its reasoning effort and its service tier: a `PaletteSearch`, a virtualized list (`none`, Roles as accent chips with their resolved model, then models grouped by provider with mono context size), a bottom `bg-surface` options dock (`EffortSlider` — the borderless `EffortGlyph` rolling inside an `h-8` `bg-ground` pill trough with a directional accent/warning wash and detent dots, plus a collapsible `Tier` pill and `bg-ground` card drawer when the model offers multiple service tiers or has a tier warning), and a `PickerFooter` with `Use ↵`. Effort and tier are held until Use, Enter or a double-click. Focus stays in the search field while picking: `↑`/`↓` navigate the list, `←`/`→` adjust thinking effort at any moment, `Enter` commits, and `Tab` moves normally to the Tier toggle, Tier choices, slider, and `Use`. `PickerFooter` shows the `←`/`→` thinking hint. The `ghost` trigger (composer toolbar) is the `EffortGlyph` (an animated radial gauge sweeping from empty `off`, 1/8 `minimal`, 1/4 `low`, 2/4 `medium`, 3/4 `high` to full `xhigh`, igniting a `warning` halo + star flare on `max`), then the model name; its tooltip names only the shortcuts (open, cycle effort), since the popover shows the rest; the `field` trigger (forms) spells the selector out. `custom` lets forms accept a typed `provider/model` or `@role` that isn't listed. Forms editing one stored `model:effort:tier` selector use `SelectorPicker`, which wraps `ModelPicker` with "Default" effort and "Chat's tier" stops and goes through `resolveSelector`/`canonicalSelector`; an unknown model offers every effort level.

`ui/slider` `Slider` is the single-value slider: `h-5` pill track in `bg-surface`, filled range `bg-accent-dim`, `bg-max` thumb with `shadow-focus-ring` focus; `ticks` dots every step (`bg-subtle`, `bg-ground/40` inside the range) for discrete scales.

### 11.19 Diff stack

`surfaces/diff/DiffStack.svelte` renders every multi-file diff. File header: 28px on `raised` (`overlay` on hover), status letter, file icon, mono path, `+`/`-` counts, actions right. "N unmodified lines" rows: 24px on `surface`. Code sits on `ground` in the editor theme; changed lines take `success` / `danger` washes at 8% (line), 12% (gutter) and 22% (inline emphasis). Gutter actions are solid `1lh` square buttons with `ground` icons, stacked just past the line number: `success` (stage) over `danger` (revert), or `accent` (unstage). Header actions are `IconButton`s (`sm`, 12px icon, `accent/15` hover so they read on `raised`). No padding between a header, its code and the next file. A failed first load replaces "Loading diff…" with the error in `text-danger` and a **Retry** `Button`; a failed refresh toasts and keeps the rows.

### 11.20 Markdown editor

Markdown files open in **Writing**, a CodeMirror view (`renderers/codemirror/markdown/`) over the file's Monaco model; **Source** is Monaco itself. Writing's colours live in its CodeMirror themes as `var(--color-*)`, never hex. The canvas is `ground`; prose is `font-sans` at `text-base` with a 1.6 line height, and Markdown syntax is hidden away from the selection. `.mdx` opens in Source by default; the view and width are remembered per machine. The tab header carries Writing's widths as a `Tabs` group (Narrow `88ch`, Wide `120ch` default, Full), then a Writing | Source `Tabs` group, last before Save so it never moves when the widths hide. Code fences and frontmatter sit on `surface`. Alerts use the preview's semantic colours (note `accent`, tip `success`, important `pink`, warning `warning`, caution `danger`) as a 0.25em left border and title colour. Find and Go to Line are `raised` floating panels with `shadow-popover`, anchored top right, square on top and 8px on the bottom corners; their controls are `Input` and `IconButton`.

SVG files follow the same shape: a Preview | Source `Tabs` group, Preview by default, remembered per machine. The picture fits the pane over a `subtle`/`muted` checkerboard, so black and white artwork both show through transparency.

### 11.21 Sidebar project groups and chat rows

The left sidebar has one unified tree: **Space** at the top (no section heading, `Saturn01Icon` prefix, hairline divider below), then **Pinned**, **Active**, and **Recent** as `SidebarDivision`s with a count. Empty sections disappear. Projects across machines with the exact same path merge into one group.

**Project rows** (`ProjectGroupRow`): one 28px line (`h-7`, `pl-2.5` matching section headers and chat rows) with a 13px path-colored icon (`Saturn01Icon` on Space, `FolderOpenIcon` when expanded with chats, `Folder01Icon` when collapsed or empty) and the project name in `getPathColor`. At rest, expanded projects show only their combined terminal count (`TerminalIcon` + count, `text-accent` running or `text-danger` failed) when non-zero; collapsed projects show chat count (`Message01Icon` + count, colored by highest attention tone) and terminal count. Hovering or keyboard focus swaps the counts for **Collapse/Expand** (only when the project has chats) and **+** (`Add01Icon`, New Chat Here). Clicking a project expands it if collapsed and opens its empty new-chat stage; middle-clicking collapses/expands it. Highlighted with `.sidebar-current` when its new-chat draft is selected.

**Chat rows** (`InboxRow` / `InboxRowContent`): aligned flush with section headers and project rows (`pl-2.5`), with a `13px` icon (`NamedIcon`, fallback `MessagesSquareIcon`), right-aligned age on the title row (hidden on hover/focus when a quick action is available), and adaptive height — **1 line** when local, default branch (`main`/`master`/none), and idle; **2 lines** when remote, non-default branch, offline, or working (`machine`, `GitBranchIcon` + branch, state glyph/`Spinner`); **3 lines** for `Question`, `Review`, `Failed`, `Interrupted`, and `New reply` (2-line detail). Middle-clicking marks an idle chat Done or stops a busy chat. Use Hugeicons glyphs or the shared `Spinner` **instead of** status dots: waiting/interrupted use `warning`, failures `danger`, work `accent`, replies `bright`. Unread titles are semibold; viewing clears unread emphasis while questions/reviews stay until resolved and failures/interruptions stay until the next turn. **Done** chats are excluded from the tree and opened via search (`is:done`) or a project’s **Show Done Chats** menu item. Search rows always render all three rows: title + timestamp, `[machine:]project` + `GitBranchIcon` + branch + state, and `You:`/`Agent:` preview.

Use `getPathColor` for project names (remote machine stays muted). Only the selected chat or active project draft repeats that color on a 3px left edge with a 10px glow and a 270° wash (18/8/1.5% at 0/46/100%, 22/10/3% on hover): the shared `.sidebar-current` class in `app.css`, fed by `--path-color`. Keep the peach focus ring independent of selection and hover instant.

### 11.22 Chat header, empty stage, and split chat toggle

**Header** (`ChatHeader`, through `Conversation`'s `header` slot, outside the scroller): `flex h-9 min-w-0 items-center gap-2` on `ground`, no border, spanning the pane rather than the transcript column so it aligns vertically with the 36px sidebar and tab headers. A 28px `IconButton` holds the chat's icon (`NamedIcon`, fallback `MessagesSquareIcon`) in `text-accent`; the title is a `TitleField` at `text-base font-semibold` (text that becomes an `Input` when clicked). When split tabs exist for the folder, a 28px `IconButton` at the far right switches `PaneLayout` (`'chat' | 'split' | 'tabs'`) to `'chat'` (`SquareChevronRightIcon`, "Expand chat") and flips to `SquareChevronLeftIcon` ("Show tabs") to restore `'split'`. Turns fade under the header once the transcript is scrolled.

**Folder** (`ChatFolder`, in the composer toolbar after Attach): a `ghost` `sm` button like the model picker at the other end (`max-w-64 hover:bg-raised`), no icon, the path in mono with its leading part `text-subtle` and the folder name in `getPathColor`. The leading part truncates first. A folder that no longer exists is `text-danger`, its path struck through.

**Empty stage** (`ChatEmptyStage`, new-chat / empty-project stage): sits on the composer, bottom-left of the transcript column and as wide as the input. Mounts together with the draft composer once the folder catalog is known (never waiting for `chat_create` / `chat_attach`). One headline pair (`text-4xl font-bold text-bright` over `text-base text-muted`) via `BlurFade`, persona cards (one row of four `default` buttons, rest behind `text` **All agents**), a **Which machine?** radio row of `default` cards (`ComputerIcon` / `ServerStack01Icon` + branch or `Offline`) whenever more than one machine has the project path, and a compact row of three `default` `sm` buttons above the composer (**Find a File**, **New Terminal**, **Show Files**).

**Expand tabs** (`RightSplitPane`): the 36px tab bar starts with a `w-9` bordered cell (`border-r border-edge`) holding an `IconButton` (`size="md"`) using `SquareChevronLeftIcon` ("Expand tabs") to set `PaneLayout` to `'tabs'` and hide the chat column, flipping to `SquareChevronRightIcon` ("Show chat") to restore `'split'`. Opening an external file passes `expandTabs: true`, setting `PaneLayout` to `'tabs'`. Selecting any chat or closing the last tab restores chat automatically. The right rail holds no split toggle, and the left sidebar header keeps a conditional **Recover plan chat** (`HistoryIcon`) button beside **Open project** (`FolderAddIcon`).

**Turn rail** (`TurnRail`): one 6px `bg-subtle/80` dot per turn down the right edge, the current one 8px `bg-bright`, hovered `bg-muted`. Past 30 turns, tens fold into 6×14px pills, except the ten you are in and its nearer neighbour. Tens count from the first turn so a pill never changes meaning. A dot previews its turn, a pill lists its ten prompts. A rail taller than the pane scrolls to keep the current dot in view.

**Icon picker**: a `Dialog` at `max-w-[420px]` with a `SearchInput` over a 10-column grid of 28px `IconButton`s (16px icons, slug as tooltip, the current one `active`), `ghost` footer actions.

**Composer hints**: beside the placeholder, `text-sm text-subtle` with the trigger characters in `font-mono text-muted`. They are decoration: the field's accessible name stays the placeholder.

---

## 12 · Do / Don't

### Do

- Use semantic tokens (`bg-surface`, `text-muted`, `border-edge`) exclusively.
- Use the named type scale (`text-base`, `text-md`, `text-lg`).
- Use `tailwind-variants` for every primitive with >1 state.
- Pass `className` through `cn()` with user class **last**.
- Use mono for data (IDs, paths, timestamps, kbd chips).
- Use status dots for session/process state except in inbox rows (§11.21).
- Use surface _steps_ to imply hierarchy; skip shadows.
- Pulse accent only on things that are actively working.

### Don't

- Don't write raw hex codes in Svelte files.
- Don't use Tailwind palette colors (`text-orange-400`, `bg-slate-800`).
- Don't add new `text-[…]` literals. Named scale only.
- Don't nest same-level surfaces.
- Don't use `ring-*`. Use `shadow-focus-ring` or border-swap.
- Don't use `shadow-sm` / `shadow-md` / other Tailwind default shadows.
- Don't gradient-fill backgrounds. Exceptions: the selected inbox or project row (§11.21), and the chat's two `ground → transparent` scroll fades, above the composer and under the header (scrims over scrolling content, not decoration).
- Don't write `<slot>`. Children are `Snippet` props rendered with `{@render children()}`.
- Don't emoji. Don't unicode-icon. Don't exclamation-mark in chrome.
- Don't reach for `bits-ui` in feature code. Use `ui/*` wrappers.
- Don't copy-paste a 300-char class string. Extract a primitive.

---

## 13 · Review checklist

Before handing UI work back, run this against your diff.

1. **Svelte 5.** No `export let`, no `$:`, no `createEventDispatcher`, no `<slot>`. `$props() / $state / $derived / $effect` only. `$effect` only for real side effects, never to mirror state.
2. **TypeScript.** Every `<script>` is `<script lang="ts">`. Props explicitly typed. Variant types exported from module script. No `any`.
3. **Tokens.** Grep diff for `\#[0-9a-fA-F]{3,8}` → no results in `.svelte` files. No palette colors. No new `text-[…]` literals.
4. **Component shape.** `data-slot` on root. `cn(variants({…}), className)` with user class last. `{#if children}{@render children()}{/if}`. `{...rest}` last.
5. **Surfaces.** Every element on exactly one of `ground | surface | raised | overlay`. No same-level nesting.
6. **Accent.** Used only for activity, focus, primary CTA, working indicators. Pulse only on working things.
7. **Focus.** Input = border-accent swap. Everything else = `focus-visible:shadow-focus-ring`.
8. **Shadows.** Only on floating/popover surfaces.
9. **Motion.** Uses named easing + duration tokens. Not hand-rolled cubic-beziers.
10. **Voice.** No emoji, no fluff, Title Case on CTAs.
11. **Primitive reuse.** No raw `bits-ui` imports in feature code. No restyle of what a primitive already does.

Output a short block at the end of a UI task:

```
Design review:
✓ Svelte 5 runes, no export let / $: / dispatchers / slots
✓ TS typed, variant types exported
✓ Tokens only — grepped for hex, none
✓ Surfaces compose cleanly (surface → raised → overlay)
✓ Accent confined to <specific interactions>
✓ Focus uses shadow-focus-ring / border-accent as appropriate
✓ No forbidden shadows
✓ Named motion tokens used
✓ Voice matches house style
```
