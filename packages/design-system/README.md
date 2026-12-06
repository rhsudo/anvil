# @anvil/design-system

Anvil's desktop design system: Svelte 5 components styled with **Tailwind v4** utilities, plus a storybook that renders
every component in the app's own window chrome.

## Use it in the app

The package is a source package in this repo. Vite resolves it through the alias in `ui/vite.config.ts`, so an import
is all a screen needs:

```ts
import { Button, QueueTable, badge } from '@anvil/design-system';
```

Load the theme once, after the host's tokens (`ui/src/app.css` already does):

```css
@import "tailwindcss";
@import "./tokens.css";
@import "@anvil/design-system/theme.css";
@source "../../packages/design-system/src";
```

`theme.css` adds the desktop scale (`--ds-row-h`, `--ds-bar-h`, `--ds-radius` …), aliases the prototype's surface
names onto the host's semantic tokens, bundles the fonts (Geist and Geist Mono), and sets Anvil's one theme: dark. It overrides the
dark pair in `ui/src/tokens.css` (darker neutrals, lighter text, stronger hairlines) and applies under `<html
class="dark">`, which the app and the storybook always set. There is no light mode.

## See it

The storybook is its own server, not a route in Anvil:

```sh
just design     # http://127.0.0.1:5174
```

(Or `cd packages/design-system && npm run dev`; `npm run build` writes a static bundle to `dist/`.) It has three tabs:

- **Components** — every component with its states (default, hover, focus, disabled, loading, empty, error, success).
- **Screens** — the prototype's screens rebuilt from the components with sample data (Overview, Queue, Pull request,
  Local, Goals, Chat, Settings).
- **Tokens** — the palette, type scale, spacing and the status inks.

The storybook imports `ui/src/tokens.css` directly, so the two cannot drift.

## What belongs here

The chrome and the controls: the shell, sidebar, tab strip, status bar, toolbars, fields, the grid, the inspector's
sections, the sheet, the menu and the palette. The views `ui/` already does well stay there and only take the theme:
the diff, the file tree, chat, the terminal, the checks and their logs, the briefing bar. The Screens tab marks where
they go with a labelled placeholder rather than a second copy.

The Screens tab is the target layout for the redesign: a screen is ported to look like its story, and the story is
removed once its route ships, so the app is the reference. When the last screen is ported, the package holds only the
components, `classes.ts`, `theme.css` and the Components and Tokens tabs.

## Conventions

- No component `<style>` blocks (invariant 5). The shared class strings live in `src/classes.ts`; a component composes
  them and adds only what is specific to it.
- One component per file, named exports from `src/index.ts`.
- A component takes data and callbacks; it never owns a domain transition (invariant 2). The words and flags that are
  domain decisions (a row's `reasons`, `stale`, `canMerge`) arrive in the data; the gallery's `stories/data.ts` plays the
  server.
- Colour carries a word or a glyph, never colour alone. Status tones come from `--ds-*` aliases of the host's
  `--color-success/danger/warning/info`.
- `npm run check`, `npm run lint`, `npm test` and `npm run build` run here, and in CI (`scripts/ci.sh`). The UI's
  `npm run check` and `npm test` also cover the package's sources.
