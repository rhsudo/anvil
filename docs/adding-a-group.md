# Adding a feature group

The wiring every plan group repeats, taken from G2a (the queue). Follow it top to bottom; each step names the file and
the G2a code to copy. Line numbers are as of G2a and drift; search for the named symbol.

## 1. Proto

1. Add `proto/anvil/v1/<area>.proto` (`package anvil.v1;`, one `<Area>Service`). Request/response names must be unique
   in the package: `buf lint` (STANDARD) rejects a second `WatchRequest`, so name streams `<Area>ServiceWatchRequest`.
2. Enum-like fields are `string`s holding the donor's values, documented beside the field (`queue.proto`). Core serde
   types then convert to and from proto messages through proto3 JSON: `convert` in `crates/server/src/queue.rs:52`.
   Use `uint32` for counts the core holds as numbers; 64-bit proto ints are JSON strings and `bigint` in the browser.
3. List the file in `crates/server/build.rs:3` (`.files(&[…])`).
4. `cd ui && npm run gen` regenerates `ui/src/client/` (checked in; never edit it). Then
   `ui/node_modules/.bin/buf lint && ui/node_modules/.bin/buf breaking --against '.git#branch=main'`.

## 2. Domain code (`crates/core`)

One Rust file per donor `lib/` module, declared in `crates/core/src/lib.rs`. No I/O. Types derive serde with
`rename_all = "camelCase"` so donor JSON shapes and saved state translate 1:1. User-facing text says Forgejo and Anvil.
Tests go in `crates/core/tests/<module>.rs`, translated from the donor test, with a header naming every dropped case
(name, line, reason).

## 3. Server

1. **Forgejo calls** go in `crates/server/src/host.rs` only, returning core types, errors through `classify`.
   `forgejo-api`'s `.all()` needs an `x-total-count` header on every page or it fails.
2. **State** lives in an actor. Small actors go in `actors.rs`; a large one gets its own module (`queue.rs`). Settings
   helpers `get`, `load`, `base` are `pub(crate)` in `actors.rs:37,74,198`.
3. **Persistence**: add `crates/server/migrations/NNNN_<area>.sql`; JSON columns hold core serde types. Write through
   `ctx.wait(...)` after a user action (`QueueActor::commit`, `queue.rs:530`) so the write lands before the next
   message and a reload never misses it.
4. **Events**: add a variant to `Event` (`actors.rs:286`) and send it with `Publish` (`actors.rs:347`). The bus replays
   the latest queue snapshot to new subscribers; do the same for any state a fresh page needs at once.
5. **Register** the actor: a field in `Actors` and a `.start()` in `start_actors_with` (`lib.rs:48,62`). Inject the
   clock (`queue::Clock`) and intervals there so tests control time.
6. **Controller**: a struct in `services.rs` implementing the generated trait (`QueueSvc`, `services.rs:175`); it only
   sends messages and maps errors with `app_error` (`services.rs:30`). Register it in `app()` (`lib.rs:93`) and import
   `<Area>ServiceExt` (`lib.rs:26`).

## 4. Tests

- **Server against a mock Forgejo**: `crates/server/tests/support/mod.rs`. `start()` (`:96`) is a stateful axum
  Forgejo that records every path; `anvil()` (`:234`) starts Anvil with a test clock; `Anvil::snapshot` (`:251`)
  waits for an event as the UI would get it; `Anvil::call` posts to the ConnectRPC JSON API. Restart survival:
  start a second `anvil()` on the same database file.
- **Playwright**: a `node:http` mock Forgejo in the spec (`e2e/queue.spec.ts:35`); strip the `?` forgejo-api appends
  and send `x-total-count` on lists. Specs share one server and database (`workers: 1`), so each signs in itself.
  Run the suite once per change.

## 5. UI

1. One line in `ui/src/lib/api.ts` (`queue`, `:13`).
2. Streams: a `$state` store fed by one `for await` loop that reconnects (`ui/src/lib/queue.svelte.ts`).
3. Optimistic actions: one XState actor per action (`ui/src/lib/optimistic.ts:24,72`). It shows the expected value,
   settles when a snapshot reflects it, reverts on error, and never decides a domain result.
4. Styling: Tailwind v4 utilities on the donor's tokens (`ui/src/app.css`, `ui/src/tokens.css`), shared control classes
   in `ui/src/lib/ui.ts`. No component `<style>` blocks. Look at how the donor styles the screen first.
5. Lint rules to expect: `svelte/no-navigation-without-resolve` (use `resolve()` from `$app/paths`; external Forgejo
   links get a disable comment), and wrapping `<label>`s pull option text into accessible names, so give controls an
   explicit `aria-label`.
