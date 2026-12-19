# Search engines: spike counts and starting set

Group 1 of goal ANVI-338 measured candidate search engines with
`scripts/search-engine-probe.mjs` before any search code exists. The counts are a
dated snapshot of live engines, not a promise of future behaviour; the probe is
kept in `scripts/` so they can be re-measured (`node scripts/search-engine-probe.mjs`,
add `--save` to write the first `empty` body per engine to `.scratch/search-probe/`).

## Run

- Date: 2026-12-19 (final run started 2026-12-19T17:46:16.942Z, after two empty-page inspection corrections to the captcha markers)
- Queries (verbatim, one per reader's kind per language):
  1. `rust std vec documentation`
  2. `typescript handbook generics`
  3. `rust error E0499 cannot borrow as mutable more than once`
  4. `typescript error TS2345 argument of type`
  5. `rust reqwest post json example`
  6. `typescript zod parse example`
- Headers (defined once as `HEADERS` in the probe; Group 2's Rust client must send
  this exact explicit set):
  - `User-Agent`: `Mozilla/5.0 (X11; Linux x86_64; rv:159.0) Gecko/20100101 Firefox/159.0`
  - `Accept`: `text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8`
  - `Accept-Language`: `en-US,en;q=0.5`
  - `Accept-Encoding`: `gzip, deflate, br, zstd`
- Pacing: `ENGINE_GAP_MS = 3000` (at least 3000 ms between requests to the same
  engine; engines run concurrently, queries within an engine in order). This is
  Group 2's per-engine minimum gap.
- `REQUEST_TIMEOUT_MS = 15000`
- Plain HTTP GETs only: no browser, no retries, no captcha solving, no UA/IP
  rotation. Node 24 in CI's container; Node built-ins only.

## Outcome grid

Each cell is `outcome (HTTP status)`. Challenge markers are checked before the
status code, so a 429 or 403 challenge page counts as `captcha`.

| Engine | Q1 | Q2 | Q3 | Q4 | Q5 | Q6 |
|---|---|---|---|---|---|---|
| google | empty (200) | empty (200) | empty (200) | empty (200) | empty (200) | empty (200) |
| bing | answered (200) | answered (200) | answered (200) | answered (200) | answered (200) | answered (200) |
| brave | captcha (429) | captcha (429) | captcha (429) | captcha (429) | captcha (429) | captcha (429) |
| google-scholar | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) |
| marginalia | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) |
| rightdao | answered (200) | answered (200) | answered (200) | answered (200) | answered (200) | answered (200) |
| stract | refused (404) | refused (404) | refused (404) | refused (404) | refused (404) | refused (404) |
| yep | captcha (403) | captcha (403) | captcha (403) | captcha (403) | captcha (403) | captcha (403) |
| duckduckgo | answered (200) | answered (200) | answered (200) | answered (200) | answered (200) | answered (200) |
| mojeek | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) |
| startpage | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) | captcha (200) |

## Per-engine counts

Every engine's total is 6.

| Engine | answered | captcha | refused | rate-limited | empty | error |
|---|---:|---:|---:|---:|---:|---:|
| google | 0 | 0 | 0 | 0 | 6 | 0 |
| bing | 6 | 0 | 0 | 0 | 0 | 0 |
| brave | 0 | 6 | 0 | 0 | 0 | 0 |
| google-scholar | 0 | 6 | 0 | 0 | 0 | 0 |
| marginalia | 0 | 6 | 0 | 0 | 0 | 0 |
| rightdao | 6 | 0 | 0 | 0 | 0 | 0 |
| stract | 0 | 0 | 6 | 0 | 0 | 0 |
| yep | 0 | 6 | 0 | 0 | 0 | 0 |
| duckduckgo | 6 | 0 | 0 | 0 | 0 | 0 |
| mojeek | 0 | 6 | 0 | 0 | 0 | 0 |
| startpage | 0 | 6 | 0 | 0 | 0 | 0 |

## Empty pages inspected

The probe was run with `--save` so the first page classified `empty` per engine
could be checked, as the approved plan asked:

- **google**: a 1,079-byte partial response starting with `)]}'` (Google's
  anti-XSSI prefix) with no result markup at all. It is not a changed result page,
  so the result marker was left as-is and it counts as `empty`.
- **google-scholar**: a "Verifying your request..." / "Please wait while we verify
  your session." JavaScript verification page. That is a challenge, so the
  captcha markers were corrected to include `verifying your request` and
  `please wait while we verify`, and the probe was re-run; google-scholar now
  counts as `captcha`.
- **marginalia**: a "Wait A Moment" holding page ("The search engine is currently
  seeing a lot of fairly aggressive bot activity", a countdown and a
  `location.replace(...)` redirect). That is a challenge page, not an empty result
  set, so the captcha markers were corrected to include `wait a moment` and
  `aggressive bot activity`, and the probe was re-run; marginalia now counts as
  `captcha`.

The counts above are from the final run after those marker corrections. No
answering engine showed changed result markup, so only the captcha marker
constants were corrected.

## Chosen starting set

Rule: rank engines by `answered` count over the six queries; break ties by fewer
`captcha`/`refused`/`rate-limited` outcomes; choose the highest-answered engines
aiming for at least three, including every engine tied at the cutoff.

Three engines answered all six queries (the highest `answered` count, well above
the "at least half the queries" threshold of 3); no other engine answered any.
The starting set is therefore those three:

1. **Bing** — answered 6/6 (captcha 0, refused 0, rate-limited 0, empty 0, error 0)
2. **RightDao** — answered 6/6 (captcha 0, refused 0, rate-limited 0, empty 0, error 0)
3. **DuckDuckGo** — answered 6/6 (captcha 0, refused 0, rate-limited 0, empty 0, error 0)

No fourth engine is tied at the cutoff. Group 2 ports these three first and keeps
the others measured above as candidates for later.

## Notes for Group 2

- Reuse the exact explicit `HEADERS` set above and at least `ENGINE_GAP_MS` (3000
  ms) between requests to the same engine so the spike predicts real refusal
  rates. Node's `fetch` still adds implicit transport headers (`Host`,
  `Connection`, and any framing it chooses); check how `reqwest` sets those and
  keep the explicit set identical.
- The eight metasearch2 request recipes (Google, Bing, Brave, Google Scholar,
  Marginalia, RightDao, Stract, Yep) come from metasearch2 0.2.4 (CC0-1.0,
  https://github.com/mat-1/metasearch2), `src/engines/search/*.rs`. DuckDuckGo,
  Mojeek and Startpage are plain requests of our own. Credit metasearch2 in
  `THIRD_PARTY_NOTICES.md` when its code is ported.
- The counts are a dated snapshot (2026-12-19). Engines that answered with
  challenges here (Brave, Google Scholar, Yep, Mojeek, Startpage) may recover or
  worsen later; the probe is kept for re-measuring.
