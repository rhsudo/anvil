# The phone's prototype

Anvil on a phone, as the reader approved it on 2026-12-26: every page, at phone size. The storybook (`just design`) shows
it under **Mobile**; it also opens by itself at <http://127.0.0.1:5174/mobile-prototype/>.

- **Its data is made up.** Nothing here is read from Anvil, and nothing it does reaches one.
- **It is for trying out ideas.** Its code is a sketch: match what it looks like and does, don't copy the code. It is
  outside `src`, so the app neither builds it nor scans it for styles.
- **Its controls are the design system's:** the class strings in `../src/mobile/classes.ts`, on the tokens in
  `../src/theme.css`. Change one there and it changes here. `style.css` holds only how the screens are arranged, and what
  the design system doesn't have (the diff, the terminal, the charts).

## Where later decisions differ

| The prototype | What was decided |
|---|---|
| A Phones page in Settings, with pairing | A password. Settings has Browser access instead: on or off, change the password, sign out everywhere |
| Running AI is listed only under More | A count in the top bar of every page; a tap lists each run, with Stop |
| + in the Inbox starts a new issue | + in the Inbox opens a short menu: New issue or New message |
| Every page has a phone layout | A page not built yet says so, with a button that opens its desktop version. VS Code only says so |
