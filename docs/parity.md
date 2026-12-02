# Parity ledger

Where Anvil stands against the donor app at `3e1d1de3`, in one table. Every group updates it: before planning, check
each screen or module the group ports against the donor's current code (is it still live, or was it replaced?) and
record the result here. A row's impact column says what a user of the donor would notice in Anvil.

Status: **ported** · **partial** (some of it, rest in a named group) · **deferred** (planned, later group) ·
**dropped** (out of scope for good) · **diverged** (ported, but not as the donor has it now).

## Screens

| Donor feature | Donor location | Status | Group | Divergence → user-visible impact |
|---|---|---|---|---|
| Settings: host, token, sign-in | `src/pages/HomePage.tsx` settings, `lib/github-auth.ts` | partial | G1, G2a | Forgejo URL + token instead of GitHub OAuth → users paste a token. Repository list, editor, AI settings come with later groups. |
| Queue: list, filters, sort, saved views | `src/pages/HomePage.tsx`, `lib/queue-*.ts`, `lib/saved-views.ts` | ported | G2a | Filtering runs on the server → same results. Unread filter and dot since G3; responses/explanation/briefing filters hidden until G10/G7/G7b. |
| Queue: star, snooze, mute | `lib/starred-prs.ts`, `lib/snooze.ts`, `lib/muted-prs.ts` | ported | G2a | Notification-held snoozes dropped (no notifications). A starred PR that left discovery keeps the title and state from its last sync and never turns unread (not re-fetched; G5). |
| Queue: group by action | `lib/queue-groups.ts` + `lib/overview.ts` | ported | G2b | — |
| Overview | `components/OverviewPage.tsx` with `lib/use-morning.ts`, `lib/overview-starred.ts` (current, the "morning" page since `aba276f1`); the lanes page is `components/OverviewPage.tsx` at `aba276f1^` | **diverged** | G2b | Anvil shows the older lanes page (Merge / Answer / Review / Fix / Waiting) → donor users now see Starred / Next up / Waiting on you sections instead. The morning page is deferred and not yet in any group. |
| Overview: replies in Answer | `lib/attention.ts` replies, `lib/workbench.ts` responses | deferred | G10 | The server does not read reply state yet → Answer shows only "Changes requested" rows; "Awaiting your reply" never appears. |
| Overview: freshness line | `lib/overview-freshness.ts` | dropped | G2b | Anvil shows the queue's sync line ("Checked 2 min ago") instead of "Checking status for N PRs…" → less detail while a sync runs. |
| Overview: front-page tiles | `lib/overview.ts` `overviewTiles` | dropped | G2b | Only the morning page used them. |
| Overview: "new since last visit" | `lib/overview.ts` visits | deferred | G15 | The donor's dot tracks Overview visits, not PR reads → no new-row dots on the Overview. |
| Overview / queue quick actions (Merge, Rerun) | `components/OverviewPage.tsx`, `PrActions` | deferred | G5, G11 | Rows have Open and Snooze only. |
| Overview keyboard (j/k, Enter, a, z) and row menu | `components/OverviewPage.tsx` at `aba276f1^` | deferred | G15 | Mouse only on the Overview for now. |
| Overview team review requests | `lib/attention.ts` `teamRequests` | partial | G2b | Off, as the donor's default; there is no setting for it yet → team-only requests do not enter Review. |
| PR page header | `components/PrSummary.tsx` | partial | G3, G5, G11 | Title, state, repo#, author, updated, Open in Forgejo. Star, snooze, actions, description and the other tabs come later. |
| Changes tab: diff with gap bars | `components/PrChangesView.tsx`, `ChangesDiff.tsx`, `DiffFileHeader.tsx`, `lib/diff-gaps.ts`, `lib/diff-files.ts` | partial | G3, G4, G7 | Hunks come from Forgejo's `.diff` (3 context lines); ↓20 / ↑20 / Show all read the file at the head. Rust parses the patch; Pierre renders each slice. Pins and whole-function (G4), explanation hidden ranges (G7) not yet. |
| Changes tab: file tree | `@pierre/trees` in `PrChangesView.tsx` | diverged | G3 | A flat, filterable file list → no folders, no viewed marks (G4). |
| Diff context-lines setting, whole-file diff | `lib/review-diff.ts` `contextLines`, jsdiff | deferred | G15 | Always Forgejo's 3 lines → widen with gap bars. |
| Diff theme, highlighter, contrast pass | `lib/diff-highlighter.ts`, settings | deferred | G15 | One built-in dark theme (`pierre-dark`), Shiki in the main thread, no worker pool. |
| Diff layout | `lib/diff-layout.ts`, `use-diff-layout.ts` | diverged | G3, G15 | Unified / Split / Wrap buttons, kept in the browser. Split applies to new and deleted files too (blank other side); the donor keeps them unified → every file follows the toggle. Keys `d`/`u`/`s` and scroll anchoring later. |
| Unread PRs | `lib/pr-read-state.ts`, `src/pr-read-store.ts` | ported | G3 | Opening a PR's page reads it. No manual mark-unread yet. |
| Code intelligence | `lib/syntax-scope.ts`, `lib/moved-*.ts` | deferred | G4 | — |
| Summary, commits, checks | `lib/pr-summary.ts`, `lib/checks-view.ts` | deferred | G5 | — |
| Merge readiness | `lib/merge-readiness.ts` | partial | G2b, G5 | The ready check moved to G2b for the Merge lane. Merge state comes from `mergeable`, checks and the base branch's required approvals and merge rights. Required status-check contexts and signed commits are not read → a PR can rarely look ready when Forgejo would refuse the merge. |
| AI provider | `lib/provider.ts`, `lib/providers/` | deferred | G6 | pi replaces the donor's providers. |
| Explanations, diagrams | `lib/explanation-*.ts`, `lib/d2-*.ts` | deferred | G7, G8 | — |
| AI briefings | briefing fields in `lib/workbench*.ts`, `lib/queue-filters.ts` | deferred | G7b | — |
| Chat | `lib/chat-*.ts` | deferred | G9 | — |
| Comments, reviews | `lib/review-*.ts` | deferred | G10 | — |
| Merge and PR actions | `lib/pr-actions.ts` | deferred | G11 | — |
| Suggestions, quick edits | `lib/suggestion*.ts` | deferred | G12 | — |
| Conflict resolution | `lib/conflict-*.ts` | deferred | G13 | Stack parts dropped. |
| Local Git reviews | `lib/local-*.ts` | deferred | G14 | Any remote, not only github.com. |
| Navigation, palette, shortcuts, deep links | `lib/navigation-*.ts`, `lib/deep-link*.ts` | deferred | G15 | The donor's custom URL scheme becomes local URLs. |

## Dropped for good

| Donor feature | Impact |
|---|---|
| GitHub (Octokit, GraphQL, notifications feed) | Forgejo only; no GitHub notifications as sync triggers. |
| The donor's two AI CLI providers | pi is the only provider. |
| Electron shell, auto-update, single instance, tray | A browser tab on a local service; update by replacing the binary. |
| Stacks | No stack rows, restack, or stack conflict plans. |
| Notifications | No desktop notifications or per-repo notification levels. |
| Menubar panel | None. |
| Telemetry / analytics | None. |
| Browser extension | None. |
| Open in editor | None. |

## Cross-cutting

| Area | Status | Note |
|---|---|---|
| Design tokens, Tailwind v4 | ported (G2a) | `ui/src/tokens.css` copied unchanged. Donor web fonts (Plus Jakarta Sans, JetBrains Mono) not yet ported → system font. |
| Text collation | diverged (G2a) | Case-insensitive numeric sort, not accent-insensitive (no ICU). |
