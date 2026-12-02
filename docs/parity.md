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
| Overview | `components/OverviewPage.tsx` with `lib/use-morning.ts`, `lib/overview-starred.ts` (current, the "morning" page since `aba276f1`); the lanes page is `components/OverviewPage.tsx` at `aba276f1^` | **diverged** | G2b | Anvil shows the older lanes page (Merge / Answer / Review / Fix / Waiting) → donor users now see Starred / Next up / Waiting on you sections instead. The morning page is deferred and not yet in any group. Waiting starts open (the donor's starts collapsed), so the reader's own PRs show; a collapse is kept in the browser. |
| Overview: replies in Answer | `lib/attention.ts` replies, `lib/workbench.ts` responses | deferred | G10 | The server does not read reply state yet → Answer shows only "Changes requested" rows; "Awaiting your reply" never appears. |
| Overview: freshness line | `lib/overview-freshness.ts` | dropped | G2b | Anvil shows the queue's sync line ("Checked 2 min ago") instead of "Checking status for N PRs…" → less detail while a sync runs. |
| Overview: front-page tiles | `lib/overview.ts` `overviewTiles` | dropped | G2b | Only the morning page used them. |
| Overview: "new since last visit" | `lib/overview.ts` visits | deferred | G15 | The donor's dot tracks Overview visits, not PR reads → no new-row dots on the Overview. |
| Overview / queue quick actions (Merge, Rerun) | `components/OverviewPage.tsx`, `PrActions` | deferred | G5, G11 | Rows have Open and Snooze only. |
| Overview keyboard (j/k, Enter, a, z) and row menu | `components/OverviewPage.tsx` at `aba276f1^` | deferred | G15 | Mouse only on the Overview for now. |
| Overview team review requests | `lib/attention.ts` `teamRequests` | partial | G2b | Off, as the donor's default; there is no setting for it yet → team-only requests do not enter Review. |
| PR page header | `components/PrSummary.tsx` | partial | G3, G5, G11 | Title, state, repo#, author, updated, Open in Forgejo; Summary and Changes tabs (G5a). Star, snooze, actions and the other tabs come later. |
| Changes tab: diff with gap bars | `components/PrChangesView.tsx`, `ChangesDiff.tsx`, `DiffFileHeader.tsx`, `lib/diff-gaps.ts`, `lib/diff-files.ts` | partial | G3, G4, G7 | Hunks come from Forgejo's `.diff` (3 context lines); ↓20 / ↑20 / Show all read the file at the head. Rust parses the patch; Pierre renders each slice. A long hunk's 200-row slices read as one block, unlike the donor's: no padding at the seams, one sideways scroll position and width per column (`sharedScroll` in `ui/src/lib/diff.svelte.ts`), a scrollbar on the last slice only. Breadcrumbs, Show whole function, show scope and pinned signatures since G4a; explanation hidden ranges (G7) not yet. |
| Changes tab: file tree | `components/ChangesSymbolTree.tsx` (`@pierre/trees`), `lib/tree-symbols.ts`, `lib/tree-symbol-paths.ts` | diverged | G3, G4b | A Svelte tree, not `@pierre/trees` (which needs symbols encoded as fake paths, `tree-symbol-paths.ts`): folders (single-child chains joined) › files › changed symbols, filterable by path. A viewed file is muted and struck through where the donor shows ✓ in place of its counts; no checkboxes, no Viewed context menu (a folder's ✓ / ↺ shows on hover). Row icons as the donor's: a chevron on any row with rows under it (folders, files with symbols, symbols with children), then a folder, the file's type (`@pierre/vscode-icons`, `ui/src/lib/file-icons.ts` copied), or the symbol's lucide kind icon tinted by its change; drawn as CSS masks, not Pierre's sprite. No keyboard navigation inside the tree, no multi-select; files keep the diff's order inside a folder. |
| Diff context-lines setting, whole-file diff | `lib/review-diff.ts` `contextLines`, jsdiff | deferred | G15 | Always Forgejo's 3 lines → widen with gap bars. |
| Diff theme, highlighter, contrast pass | `lib/diff-highlighter.ts`, settings | deferred | G15 | One built-in dark theme (`pierre-dark`), Shiki in the main thread, no worker pool. |
| Diff layout | `lib/diff-layout.ts`, `use-diff-layout.ts` | diverged | G3, G15 | Unified / Split / Wrap buttons, kept in the browser. Split applies to new and deleted files too (blank other side); the donor keeps them unified → every file follows the toggle. Keys `d`/`u`/`s` and scroll anchoring later. |
| Unread PRs | `lib/pr-read-state.ts`, `src/pr-read-store.ts` | ported | G3 | Opening a PR's page reads it. No manual mark-unread yet. |
| Hunk breadcrumbs, Show whole function, show scope | `lib/syntax-scope.ts`, `lib/hunk-scopes.ts`, `lib/show-scope.ts`, `lib/diff-here.ts`, `ChangesDiff.tsx` | partial | G4a | Native tree-sitter 0.27 on the server with the donor's 10 grammars at its pinned versions and its tag queries byte-for-byte → same definitions. Crumbs show the hunk header's text until the file parses, then resolve. The old side is read at the PR's merge base when a hunk only deletes. No scope rail beside the line numbers (the hunk header's Collapse button marks it instead); the "here" band marks new-side rows only and is not re-applied across re-renders; long chains are not folded to "…". |
| Code intelligence settings | `components/CodeIntelligenceSettings.tsx`, `lib/code-intelligence.ts` | ported | G4a | Checkboxes instead of toggles; no grammar sizes (grammars are compiled in, not downloaded). Saved on each switch, as the donor does. |
| File kinds | `lib/file-kinds.ts` | partial | G4a | Path rules only, used to skip generated files. `.gitattributes`, classification service and the file filters UI are not yet assigned to a group. |
| Changed symbols, outline bar | `lib/symbol-outline.ts`, `lib/outline-listing.ts`, `components/DiffOutline.tsx` | partial | G4b | Computed on the server from the parsed sides. Sticky under the file header, its chips wrapping up to five rows and then scrolling inside: a summary, then a chip per review item that jumps to it. No ticks, no "x/y viewed", no "All viewed". The old side is parsed only when a hunk only deletes (G4a's plan), so a modified file's deleted lines count towards the new side's symbols. |
| Viewed (files), `v`, Mark folder viewed | `lib/file-view-progress.ts`, `lib/tree-symbol-review.ts`, `lib/tree-viewed-files.ts`, `components/TreeViewedMenu.tsx`, `PrChangesView.tsx` keys | partial | G4b | Diverged by the user's choice: files are ticked, symbols are not (the donor ticks each symbol and marks the file when the last one is). The goal's fact 17 was corrected to match (2026-12-02): per-file viewed progress, symbols listed but not ticked. `v` marks the file being read Viewed and goes to the next unviewed file; on a viewed file it unticks; Shift+V undoes; `n` / `N` go to the next / previous unviewed file. A file ticked Viewed folds to its header; unticking opens it; a file the PR opens with Viewed starts folded. Marks live in SQLite per account, keyed by the file change's content, so a push that leaves a file alone keeps them. `SetViewed` still takes symbol ids (server tests cover them), unused by the UI. Not ported: per-symbol progress, review prints and carry-over, auto-view on scroll, "N changed since viewed", Reset viewed with Undo, multi-select. A jump to a removed symbol or one inside a hidden gap goes to its file. |
| Explanation section Symbols line | `lib/section-symbols.ts` | deferred | G7 | — |
| Quiet changes | `lib/semantic-noise.ts`, `lib/import-nodes.ts`, Quiet part of `lib/explanation-noise.ts`, `lib/review-diff.ts` filter, `lib/quiet-changes-header.ts`, `components/QuietChanges.tsx` | ported | G4c | Classified on the server (both sides parsed; the old text rebuilt from the patch). The four toggles live in the browser with the diff appearance and go with each file request. Not ported: `formattingEquivalent` (merge conflicts), Explanation "Reduce noise". |
| `w` (show or hide quiet changes) | `lib/quiet-changes.ts` | ported | G4c | No command palette yet; no reader anchoring while bars open or close. |
| Moved code | `lib/moved-symbols.ts`, `lib/moved-symbols-plan.ts`, `lib/moved-symbols-view.ts`, pure parts of `lib/moved-symbols-core.ts` | ported | G4c | Matched across the whole PR on the server (`GetMoves`), cached per head. The donor's store (prefetch queue, holds, LRU, retries) is not ported. Per-symbol move mirrors do not apply: files are ticked, not symbols. Note placement is the unified diff's in both layouts. Moves are of definitions in code (the 8 move languages), as the donor: a line moved in a config file (a `Cargo.toml` dependency from `[dev-dependencies]` to `[dependencies]`) stays a delete and an add, since moving it between sections changes its meaning. No setting turns moves off, as the donor; a "Show moved code" toggle was considered and deferred (2026-12-02). `lib/conflict-moved.ts` (merge conflicts) is a later group. |
| Renamed, contents unchanged | `lib/pr-changes.ts` `isUnchangedMove`, `components/PrFileInspection.tsx` | ported | G4c | From the diff's `similarity index 100%`, not by fetching both sides. "Show file" reads the new side and shows it as one context hunk. |
| Summary tab | `components/PrFeedbackView.tsx`, `components/Markdown.tsx`, `components/ui/timeline.tsx`, `lib/feedback-timeline.ts`, `lib/feedback.ts`, `lib/markdown-headings.ts` (all live at `3e1d1de3`) | diverged | G5a | A PR opens on Summary, as the donor's (it opened on Changes before G5a); the tab is in the URL (`?tab=changes`) and Changes stays loaded while hidden. Description: rendered and sanitized on the server (`pulldown-cmark` + `ammonia`), headings scoped under the page title, task boxes disabled and labelled, relative links and images pointed at Forgejo at the head commit. Timeline from Forgejo's issue timeline: comments, reviews (verdict from the PR's reviews), pushes (subjects from the PR's commits), force-pushes, review requests, merged / closed / reopened; other event kinds are left out as the donor's. A push reads as its pusher's (the donor uses each commit's author) → one push never splits by git name. A commit force-pushed away reads "(no longer on the branch)". Every page of the timeline is read, so there is no "Earlier events" row. Not ported: unread marks and the New divider, filters (Unresolved / Unread / Mentions), Next unresolved and j / k, Hide Actions, review-request popover, code threads in reviews and replying (G10), the AI band (G7b), images that need a Forgejo sign-in (shown as Forgejo serves them, no authenticated fallback), Mermaid / d2 fences (code blocks until G8), the sidebar. |
| Commits tab | `components/PrCommitsView.tsx` (2890ae0a), `components/CommitDiffStream.tsx` (8ba1882b), `lib/pr-commits.ts` (a70192bf), `src/pr-commits-service.ts` (a67f68b9) (all live at `3e1d1de3`) | diverged | G5b | One commit at a time against its first parent, through the Changes diff (gaps, crumbs, outline) with `commit` set. Viewed marks are per commit (`commit:` / `commit-viewed:`), never the PR's; a commit whose files are all viewed loses its unread dot. Quiet and moves are off, as the donor's commit mode. The open commit is in the URL (`?tab=commits&commit=<sha>`), not localStorage; the newest opens by default. Not ported: ranges (shift-click) and the merge-parent picker (Forgejo gives a patch per commit only; in `ideas.md`), Verified badges (commits are listed without signatures, for speed), stacks, neighbour prefetch, virtualization, the "New commits are available" notice (the list re-reads on a push and the open commit stays), Ask (G9), Comment in Changes (G10). |
| Checks tab, job logs, base-branch CI | `components/PrChecksView.tsx`, `lib/pr-checks.ts`, `lib/check-summary.ts` | deferred | G5c | — |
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
