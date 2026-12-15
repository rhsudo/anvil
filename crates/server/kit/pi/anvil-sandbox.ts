// Anvil's OS sandbox for a pi purpose session (setup, group, New issue, review), as Claude Code's own sandbox holds
// theirs: each bash command runs under @anthropic-ai/sandbox-runtime (Seatbelt on macOS, bubblewrap on Linux) with the
// rules Anvil gives the session in ANVIL_SANDBOX (cli_dirs.rs, `Sandbox::runtime`). No sandbox, no command: if
// sandbox-runtime is missing or fails to start, every bash call is refused, never run unconfined. A setup session
// (ANVIL_PURPOSE) also may not use write or edit. With ANVIL_DENY_BASH (purpose sessions and the AI review) it refuses
// searches over the whole disk or home folder, as Claude Code's deny rules do. Without either it does nothing.
// Installed by Anvil; edits are overwritten. pi's `!` commands are the reader's own and stay unconfined.
import { mkdirSync } from "node:fs";
import { homedir } from "node:os";
import { isAbsolute, resolve } from "node:path";
import type { BashOperations, ExtensionAPI } from "@earendil-works/pi-coding-agent";

/** A started sandbox, or why there is none. */
export type Sandbox = { wrap(command: string): Promise<string> } | { error: string };

type Runtime = {
	SandboxManager: {
		isSupportedPlatform(): boolean;
		initialize(config: unknown): Promise<void>;
		wrapWithSandbox(command: string): Promise<string>;
	};
};

const REFUSED = "Refused: this session runs its commands only in Anvil's OS sandbox, and it could not start: ";

/** Starts sandbox-runtime with `config` (`load` imports it; a test swaps it). Any failure is the reason, never thrown. */
export async function start(
	config: unknown,
	load: () => Promise<Runtime> = () => import("@anthropic-ai/sandbox-runtime") as Promise<Runtime>
): Promise<Sandbox> {
	try {
		// The temp folder sandbox-runtime hands commands as TMPDIR (Anvil's CLAUDE_CODE_TMPDIR): Claude Code makes it
		// for its own sessions, so on a machine that never ran one it may not exist.
		const temp = process.env.CLAUDE_CODE_TMPDIR;
		if (temp) mkdirSync(temp, { recursive: true, mode: 0o700 });
		const { SandboxManager } = await load();
		if (!SandboxManager.isSupportedPlatform()) return { error: "sandbox-runtime does not support this platform" };
		await SandboxManager.initialize(config);
		return { wrap: (command) => SandboxManager.wrapWithSandbox(command) };
	} catch (e) {
		return { error: e instanceof Error ? e.message : String(e) };
	}
}

/** `local`'s exec with each command wrapped in `sandbox`; with none, refused before anything runs. */
export function confined(local: BashOperations, sandbox: Promise<Sandbox>): BashOperations {
	return {
		exec: async (command, cwd, options) => {
			const s = await sandbox;
			if ("error" in s) throw new Error(REFUSED + s.error);
			return local.exec(await s.wrap(command), cwd, options);
		}
	};
}

/** The Claude Code Bash rule patterns (`*` any text) Anvil denies, from ANVIL_DENY_BASH (cli_dirs.rs,
 * `disk_wide_search_patterns`). */
export function denyPatterns(raw: string | undefined): string[] {
	try {
		const v: unknown = JSON.parse(raw ?? "[]");
		return Array.isArray(v) ? v.filter((p): p is string => typeof p === "string") : [];
	} catch {
		return [];
	}
}

/** The pattern `command` matches, any of its parts (split at `&&`, `||`, `;`, `|`), whole, as Claude Code matches a
 * rule; or null. */
export function deniedCommand(command: string, patterns: string[]): string | null {
	const parts = command.split(/&&|\|\||[;|\n]/).map((p) => p.trim().replace(/\s+/g, " "));
	for (const pattern of patterns) {
		const re = new RegExp(`^${pattern.split("*").map((s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join(".*")}$`);
		if (parts.some((p) => re.test(p))) return pattern;
	}
	return null;
}

/** Why `tool` is refused in a session for `purpose`: a setup, verifier or review session changes no files, as Claude Code's denies Edit and Write. */
export function refusedTool(purpose: string | undefined, tool: string): string | null {
	if (purpose === "setup" && (tool === "write" || tool === "edit"))
		return "A goal setup session changes no files: write and edit are refused. Propose through Anvil's tools instead.";
	if (purpose === "verify" && (tool === "write" || tool === "edit"))
		return "A verifier changes no files: write and edit are refused. Record what you found through Anvil's tools.";
	if (purpose === "review" && (tool === "write" || tool === "edit"))
		return "A review session changes no files: write and edit are refused. Report with record_review.";
	return null;
}

/** The paths ANVIL_SANDBOX's `filesystem.denyRead` names (the reader's credentials, cli_dirs.rs `credential_paths`). */
export function unreadable(config: unknown): string[] {
	const v = (config as { filesystem?: { denyRead?: unknown } } | undefined)?.filesystem?.denyRead;
	return Array.isArray(v) ? v.filter((p): p is string => typeof p === "string") : [];
}

/** The denied path a file tool's `path` (relative to `cwd`, or `~/…`) falls in, or null: pi's read, grep, find and ls
 * run outside the sandbox, so they are held to its denyRead here. */
export function unreadablePath(path: string, cwd: string, denied: string[]): string | null {
	const home = path === "~" || path.startsWith("~/") ? homedir() + path.slice(1) : path;
	const full = isAbsolute(home) ? resolve(home) : resolve(cwd, home);
	return denied.find((d) => full === d || full.startsWith(d.endsWith("/") ? d : d + "/")) ?? null;
}

type PiTools = Pick<typeof import("@earendil-works/pi-coding-agent"), "createBashTool" | "createLocalBashOperations">;

export default function (pi: ExtensionAPI) {
	return register(pi);
}

/** The extension, with pi's tool module imported by `loadPi` (a test swaps it). Never throws: pi would drop the whole
 * extension, its refusals with it, and run its own bash unconfined. If the sandboxed bash can't be registered, bash
 * is refused instead. */
export async function register(
	pi: ExtensionAPI,
	loadPi: () => Promise<PiTools> = () => import("@earendil-works/pi-coding-agent")
): Promise<void> {
	const raw = process.env.ANVIL_SANDBOX;
	const deny = denyPatterns(process.env.ANVIL_DENY_BASH);
	if (!raw && deny.length === 0) return;
	const purpose = process.env.ANVIL_PURPOSE;
	let config: unknown;
	try {
		config = raw ? JSON.parse(raw) : undefined;
	} catch {
		config = undefined;
	}
	const denied = unreadable(config);
	let broken: string | null = null;
	pi.on("tool_call", async (event) => {
		if (event.toolName === "bash") {
			const command = (event.input as { command?: unknown } | undefined)?.command;
			const hit = deniedCommand(typeof command === "string" ? command : "", deny);
			if (hit !== null)
				return {
					block: true,
					reason: `Refused: a search over the whole disk or home folder (${hit}). Search the repository, or a folder you were given.`
				};
			if (broken !== null) return { block: true, reason: REFUSED + broken };
		}
		const path = (event.input as { path?: unknown } | undefined)?.path;
		const secret = typeof path === "string" ? unreadablePath(path, process.cwd(), denied) : null;
		if (secret !== null)
			return { block: true, reason: `Refused: ${secret} holds the reader's credentials, which no session reads. Anvil writes to Forgejo for you.` };
		const reason = refusedTool(purpose, event.toolName);
		if (reason !== null) return { block: true, reason };
	});
	if (!raw) return;
	const sandbox = config === undefined ? Promise.resolve<Sandbox>({ error: "ANVIL_SANDBOX is not JSON" }) : start(config);
	try {
		const { createBashTool, createLocalBashOperations } = await loadPi();
		const bash = createBashTool(process.cwd(), { operations: confined(createLocalBashOperations(), sandbox) });
		pi.registerTool({
			...bash,
			execute: async (id, params, signal, onUpdate, ctx) => bash.execute(id, params, signal, onUpdate, ctx)
		});
	} catch (e) {
		broken = `its bash tool could not be registered (${e instanceof Error ? e.message : String(e)})`;
	}
}
