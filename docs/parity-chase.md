# Parity ledger: Chase

This table maps each feature in Chase's docs (`docs/{agent,workbench,architecture,capabilities,automations,compression}.md` at `8074ebd`) to where Anvil stands on it. The goal is "Port Chase: its Rust code index, search, agent tools and editor features into Anvil" (`goals/port-chase-its-rust-code-index-search-ag/`).

Status:
- **have**: Anvil already does this its own way.
- **port**: comes across in this goal, in the named group.
- **drop**: out of scope, for the reason given.

Chase is MIT-licensed (THIRD_PARTY_NOTICES.md). Each ported file opens with a "Ported from Chase's …" header.

## Workbench (`docs/workbench.md`)

| Chase feature | Chase location | Status | Group | Reason |
|---|---|---|---|---|
| VS Code workbench (`monaco-vscode-api`): explorer, editor, settings | `packages/workbench` | port | G2, G3 | The Workbench sub-tab of Local changes. It is cut to what Anvil uses: no composer, login, remote or Chase agent. |
| Node extension host (the sidecar server) | `crates/chase-exthost`, `scripts/fetch-vscode-server.ts` | port | G1 | Chase runs Microsoft's server on a loopback TCP port with a token. Anvil builds Code-OSS's server from source, pins it by sha256 (Forgejo package), runs it on a 0600 Unix socket with a scrubbed environment, and relays it (docs/decisions.md, Workbench server). |
| Start screen: open folder, clone, SSH, GitHub | `packages/workbench` start | drop | — | Anvil opens the workbench on a Local changes tab's folder; repositories are added in Anvil. |
| Drag and drop onto explorer, editor, terminal | workbench | port | G3 | Comes with the workbench. Dropping onto a chat does not apply: Anvil has no chat panel. |
| Git SCM view (Chase's own `chase-git`) | `crates/chase-git` | drop | — | The workspace is `vscode-remote`, so VS Code's built-in git runs in the server (G3: stage, commit). Anvil's Commits and Changes tabs already exist. |
| GitHub sign-in, PR review comments in the gutter | workbench GitHub | have | — | Anvil reviews Forgejo PRs on its own PR page; there is no GitHub. |
| Preview (webview tab, DevTools, agent snapshot/click/eval) | `chase.preview.*` | drop | — | Live Preview from Open VSX covers the page preview (G3). Agent-driven browser control is not in this goal. |
| Tab completion (ghost text, FIM profiles, context, postprocessing) | `crates/chase-complete`, workbench provider | port | G5 | Runs on Anvil's pi integration with a Completion model set in Settings. Off until the reader turns it on. Status-bar toggle and 5-minute snooze. |
| Tab completion: local GGUF via llama.cpp, remote FIM endpoint | `chase-complete/src/llama.rs`, `model_store.rs`, providers | drop | — | Anvil's AI goes through pi only; no model downloads or provider keys. |
| Remote: LAN HTTPS, token URL, QR, Chase CA | `crates/chase-http` | drop | — | Anvil's browser mode serves on localhost behind its Origin and token checks; no LAN exposure. |
| Extensions from Open VSX | workbench gallery | port | G3 | Open VSX gallery. Nothing installs unless the reader picks it; versions stay pinned. |
| WASM extensions (`json-tools`, `toml-lsp`, `secret-scan`) | `crates/chase-wasm`, `extensions/` | drop | — | Open VSX extensions cover these needs; a second extension system is not worth it. |
| Integrated terminal (Rust PTY) | `crates/chase-pty` | have | — | Anvil has its own terminals (`crates/server/src/local/pty.rs`). The workbench's terminal runs in the server (G3). |
| File and text search | `crates/chase-search`, `chase-fs` | drop | — | Runs in the server (`vscode-remote` workspace) (G3). |
| Test discovery | workbench | port | ANVIL-176 | VS Code's Test Explorer; an extension finds the tests. |
| SSH folders, notebooks | workbench | drop | — | Not asked for. |
| Debugger, debug welcome | workbench | port | ANVIL-341 | VS Code's own, with its adapter for JavaScript and TypeScript (js-debug) in the server; other languages' adapters are extensions (`docs/decisions.md`, What extensions can drive). |
| UI language (14 locales) | `crates/chase-i18n`, `packages/i18n` | drop | — | Anvil is English only. |
| Keyring | `crates/chase-keyring` | have | — | Anvil keeps its own secrets; the workbench gets none (fact 6). |

## Agent (`docs/agent.md`)

| Chase feature | Chase location | Status | Group | Reason |
|---|---|---|---|---|
| Agent side panel: modes (Agent, Plan, Ask, Debug, Multitask) | `crates/chase-agent`, `packages/composer` | have | — | Anvil's terminal agents (Claude Code, pi) with plan mode, goals and groups. |
| Checkpoints, keep or undo hunks, rewind | `chase-agent` | have | — | Agents work in a git worktree per group; Anvil reviews the diff. |
| `@` context, image paste, follow-up queue, session history | composer | have | — | The agent CLIs provide these in Anvil's terminals. |
| `Task` subagents, custom agent types | `chase-agent` | have | — | Claude Code's and pi's own subagents. |
| Code index: SQLite FTS5 (BM25) over chunks, with a file watcher | `crates/chase-index` | port | G4 | chase-index, FTS5 and BM25 only, as the `code_search` MCP tool for Anvil's terminal agents. |
| Code index: embeddings and reciprocal rank fusion | `crates/chase-index` | drop | — | Embeddings run a model in the background, against invariant 6 (AI only on request). |
| Settings → Storage: index size and pruning | chase-index | drop | — | Not in this goal; the index is a file per repository beside Anvil's database. |
| Tools: Read/Write/Grep/Glob/Shell/WebFetch, MCP calls | `chase-agent` tools, `crates/chase-mcp` | have | — | The agent CLIs' own tools, plus Anvil's MCP server. |
| Tools: `CodebaseSearch`, `SymbolSearch`, `FileSearch` | `chase-agent` + `chase-index` | port | G4 | `code_search` (keyword). Symbol and file-name search are not in this goal. |
| Tools: Preview control, Debug hypotheses | `chase-agent` | drop | — | No preview control in Anvil; debugging is the agent CLI's own. |
| Providers, Auto routing | `crates/chase-llm` | drop | — | pi is Anvil's one AI integration. |

## Capabilities (`docs/capabilities.md`)

| Chase feature | Chase location | Status | Group | Reason |
|---|---|---|---|---|
| Skills, commands (project `.chase/` and global) | composer | have | — | Anvil's CLI directories carry the reader's skills and commands (docs/decisions.md, Agent sessions). |
| MCP servers (stdio, HTTP), start/stop panel | `crates/chase-mcp` | have | — | The agent CLIs' own MCP config; Anvil adds its own server. |
| Custom agents (`.chase/agents/*.md`) | composer | have | — | The agent CLIs' subagent definitions. |

## Automations (`docs/automations.md`)

| Chase feature | Chase location | Status | Group | Reason |
|---|---|---|---|---|
| Saved unattended agents: schedule, file-watch, git and webhook triggers, worktree isolation, stop limits | `crates/chase-automations` | drop | — | Against invariant 6 (AI only on request). Anvil's goals run groups the reader starts. |

## Compression (`docs/compression.md`)

| Chase feature | Chase location | Status | Group | Reason |
|---|---|---|---|---|
| Context compression: truncate, llm, hybrid | `crates/chase-compress` | drop | — | The agent CLIs manage their own context. |

## Architecture (`docs/architecture.md`)

| Chase piece | Status | Reason |
|---|---|---|
| Tauri window, Rust backend | have | Anvil is a Tauri app with a Rust server. |
| `packages/workbench` (only place that imports `@codingame/*`) | port | Same rule in Anvil (G2). |
| `packages/composer`, `adapters`, `ipc`, `i18n` | drop | No composer. Files, PTY and search run in the server. Anvil's IPC is its own (`crates/server/src/ipc.rs`). |
| `crates/chase-http` (LAN origin server) | drop | See Remote above. |
