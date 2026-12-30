# @anvil/design-system

Anvil's design system: Svelte 5 components styled with **Tailwind v4** utilities, for the desktop and, in its mobile
domain, for the phone. Its storybook renders every component.

## Use it in the app

The package is a source package in this repo. Vite resolves it through the alias in `packages/web/vite.config.ts`, so an import
is all a screen needs:

```ts
import { Button, QueueTable, badge } from '@anvil/design-system';
```

Load the theme once, after the host's tokens (`packages/web/src/app.css` already does):

```css
@import "tailwindcss";
@import "./tokens.css";
@import "@anvil/design-system/theme.css";
@source "../../packages/design-system/src";
```

`theme.css` adds the desktop scale (`--ds-row-h`, `--ds-bar-h`, `--ds-radius` …), aliases the prototype's surface
names onto the host's semantic tokens, bundles the fonts (Geist and Geist Mono), and sets Anvil's one theme: dark. It overrides the
dark pair in `packages/web/src/tokens.css` (darker neutrals, lighter text, stronger hairlines) and applies under `<html
class="dark">`, which the app and the storybook always set. There is no light mode.

## See it

The storybook is its own server, not a route in Anvil:

```sh
just design     # http://127.0.0.1:5174
```

(Or `cd packages/design-system && npm run dev`; `npm run build` writes a static bundle to `dist/`.) It has three tabs:

- **Components** — every component with its states (default, hover, focus, disabled, loading, empty, error, success).
- **Mobile** — every phone control with its states at phone width, and the phone's prototype.
- **Tokens** — the palette, type scale, spacing and the status inks.

The storybook imports `packages/web/src/tokens.css` directly, so the two cannot drift.

## The mobile domain

The phone's controls are a domain of this package, not a system of their own: they sit in `src/mobile/`, on the same
tokens as the desktop's.

- **The class strings** are in `src/mobile/classes.ts`, exported as one group since the desktop has the same names:
  `phone.btn('primary')`, `phone.tag('warn')`, `phone.iconBtn`. What the phone alone needs from the theme (its radii, a
  field's arrow) is in `theme.css` as `--ds-phone-*`.
- **The components** start with `Phone`: `PhoneTopBar`, `PhoneTabBar`, `PhoneSections`, `PhonePager`, `PhoneRow`, `PhoneCard`,
  `PhoneSheet`, `PhoneSelect`, `PhoneTextField`, `PhoneSwitch`, `PhoneComposer` and `PhoneToast`. Each needs an export and a
  story; `src/phone.test.ts` fails without them.
- **The prototype** the look comes from is in `mobile-prototype/`, outside `src`. It is drawn with the same class strings,
  so a change to one shows there too. Its data is made up (`mobile-prototype/README.md`).

Three rules hold for whatever is added:

1. Anything tapped is at least 44 px high and wide.
2. A text field's text is 16 px: an iPhone zooms the page for less.
3. A bar at an edge of the screen leaves room for the notch or the home bar (`env(safe-area-inset-*)`).

A select is native here, and only here: a tap opens the phone's own picker.

## What belongs here

The chrome and the controls: the shell, sidebar, tab strip, status bar, toolbars, fields, the grid, the inspector's
sections, the sheet, the menu and the palette. The views `packages/web/` already does well stay there and only take the theme:
the diff, the file tree, chat, the terminal, the checks and their logs, the briefing bar.

Every screen is ported (the UI redesign), so the app is the reference for layouts: the storybook holds the components
and the tokens, not screens. The phone's screens are still being built: until then their reference is the prototype.

## Conventions

- No component `<style>` blocks (invariant 5). The shared class strings live in `src/classes.ts` (the phone's in
  `src/mobile/classes.ts`); a component composes
  them and adds only what is specific to it.
- One component per file, named exports from `src/index.ts`.
- A component takes data and callbacks; it never owns a domain transition (invariant 2). The words and flags that are
  domain decisions (a row's `reasons`, `stale`, `canMerge`) arrive in the data; the gallery's `stories/data.ts` plays the
  server.
- A button that starts work goes through `press` (`src/press.ts`): `onclick={press(() => view.save())}`, or a form's
  `onsubmit`. The pressed button spins and takes no second press until the action's promise ends. A component that takes
  an action from its caller (`PhoneComposer`) does it itself.
- Colour carries a word or a glyph, never colour alone. Status tones come from `--ds-*` aliases of the host's
  `--color-success/danger/warning/info`.
- `npm run check`, `npm run lint`, `npm test` and `npm run build` run here, and in CI (`scripts/ci.sh`). The UI's
  `npm run check` and `npm test` also cover the package's sources.
