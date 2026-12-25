// Anvil's OS sandbox for a pi purpose session (setup, group, New issue, review), as Claude Code's own sandbox holds
// theirs: each bash command runs under @anthropic-ai/sandbox-runtime (Seatbelt on macOS, bubblewrap on Linux) with the
// rules Anvil gives the session in ANVIL_SANDBOX (cli_dirs.rs, `Sandbox::runtime`). No sandbox, no command: if
// sandbox-runtime is missing or fails to start, every bash call is refused, never run unconfined. pi's own file tools
// run outside that sandbox, so they are held to its rules here: nothing in denyRead is read, and write and edit stay in
// the allowWrite folders, minus denyWrite. A review or council session (ANVIL_PURPOSE) may not use those two at all.
// With ANVIL_DENY_BASH (purpose sessions and the AI review) it refuses searches over the whole disk or home folder, as
// Claude Code's deny rules do. Without either it does nothing.
// Installed by Anvil; edits are overwritten. pi's `!` commands are the reader's own and stay unconfined.
import { lstatSync, mkdirSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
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
			// As Claude Code does: Anvil's script (the session's own build caches) first, in the same shell and sandbox.
			const first = process.env.CLAUDE_ENV_FILE ? '. "$CLAUDE_ENV_FILE"\n' : "";
			return local.exec(await s.wrap(first + command), cwd, options);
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

/** The read-only purposes (cli_dirs.rs `read_only`), each with the tool it reports through. */
const READ_ONLY = new Map([
	["review", "record_review"],
	["council", "record_council"]
]);

/** Why `tool` is refused in a session for `purpose`: a read-only session changes no files, as Claude Code's denies Edit and Write. */
export function refusedTool(purpose: string | undefined, tool: string): string | null {
	const report = READ_ONLY.get(purpose ?? "");
	if (report === undefined || (tool !== "write" && tool !== "edit")) return null;
	return `This ${purpose} session changes no files: write and edit are refused. Report with ${report}.`;
}

/** The paths ANVIL_SANDBOX's `filesystem` lists under `rule` (cli_dirs.rs, `Sandbox::runtime`). */
function listed(config: unknown, rule: "denyRead" | "allowWrite" | "denyWrite"): string[] {
	const v = (config as { filesystem?: Record<string, unknown> } | null | undefined)?.filesystem?.[rule];
	return Array.isArray(v) ? v.filter((p): p is string => typeof p === "string") : [];
}

/** `path` with its links followed and, on macOS, its letters in the disk's case; what doesn't exist yet stays as written. */
function real(path: string): string {
	try {
		return realpathSync.native(path);
	} catch {
		const parent = dirname(path);
		return parent === path ? path : join(real(parent), basename(path));
	}
}

const plainSpaces = (path: string) => path.replace(/[\u00A0\u2000-\u200A\u202F\u205F\u3000]/g, " ");

/** The paths pi may take a tool's `path` for, whichever exist, relative to its folder. pi 1.11.0 expands only `~` and a
 * file URL; 0.78.0 first makes the spaces plain and drops a leading `@` (both in `dist/utils/paths.js`). Throws on a file URL
 * that names no path. */
function readings(path: string): string[] {
	return [path, path.replace(/^@/, "")]
		.flatMap((p) => [p, plainSpaces(p)])
		.map((p) => (p === "~" || p.startsWith("~/") ? homedir() + p.slice(1) : p.startsWith("file://") ? fileURLToPath(p) : p));
}

/** `path` and the other spellings pi's tools look up when nothing has it as written (pi 0.78.0 and 1.11.0,
 * `dist/core/tools/path-utils.js`): read in both, edit in 1.11.0. */
function spellings(path: string): string[] {
	return [path, plainSpaces(path)].flatMap((p) => {
		const accents = p.normalize("NFD");
		return [p, p.replace(/ (AM|PM)\./gi, "\u202F$1."), accents, p.replace(/'/g, "\u2019"), accents.replace(/'/g, "\u2019")];
	});
}

/** Every spelling of `reading` in `cwd`: of the name alone, and of the whole path. */
const spelled = (reading: string, cwd: string): string[] => [
	...spellings(reading).map((p) => resolve(cwd, p)),
	...spellings(resolve(cwd, reading))
];

/** Whether `p` is `dir` or in it; a last `*` in `dir` is any text. */
const inside = (p: string, dir: string): boolean =>
	dir.endsWith("*") ? p.startsWith(dir.slice(0, -1)) : p === dir || p.startsWith(dir.endsWith("/") ? dir : dir + "/");

/** The denied path a write or edit of `path` falls in, or null: these tools run outside the sandbox too. In any letter case,
 * as macOS disks take them. */
export function unwritablePath(path: string, cwd: string, denied: string[]): string | null {
	return unreadablePath(path, cwd, denied, false, (p) => p.toLowerCase());
}

/** The denied path (a last `*` is any text) a file tool's `path` (relative to `cwd`, `~/…` or a file URL) falls in, or null: pi's read, grep, find
 * and ls run outside the sandbox, so they are held to its denyRead here. With `searched` (grep, find), also one inside `path`. */
export function unreadablePath(path: string, cwd: string, denied: string[], searched = false, as = (p: string) => p): string | null {
	let places: string[];
	try {
		places = [...new Set(readings(path).flatMap((p) => spelled(p, cwd)))];
	} catch {
		return path; // a URL that names no path: nothing to read there, so refused
	}
	const hit = (p: string, d: string) => inside(p, d) || (searched && inside(d, p));
	return denied.find((d) => places.some((p) => hit(as(p), as(d)) || hit(as(real(p)), as(real(d))))) ?? null;
}

/** Whether something is at `path`, a link that leads nowhere too. */
const present = (path: string): boolean => lstatSync(path, { throwIfNoEntry: false }) !== undefined;

/** Where a write to `path` lands, its links followed; null when that can't be told: a link that leads nowhere (a write
 * would make the file it names) or a folder that can't be read. */
function landing(path: string): string | null {
	try {
		return realpathSync.native(path);
	} catch {
		const parent = dirname(path);
		if (parent === path || present(path)) return null;
		const at = landing(parent);
		return at === null ? null : join(at, basename(path));
	}
}

/** Whether a write or edit of `path` may land outside the `allowed` folders: every place pi may open must be in one. An
 * allowed folder that is a link counts for nothing: a session's shell can swap a shared one (the temp folder, the caches). */
function outside(path: string, cwd: string, allowed: string[]): boolean {
	try {
		const folders = allowed.filter((d) => !lstatSync(d, { throwIfNoEntry: false })?.isSymbolicLink()).map(real);
		const places = new Set(readings(path).flatMap((p) => [resolve(cwd, p), ...spelled(p, cwd).filter(present)]));
		return [...places].some((p) => {
			const at = landing(p);
			return at === null || !folders.some((d) => inside(at, d));
		});
	} catch {
		return true;
	}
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
	const denied = listed(config, "denyRead");
	const fixed = listed(config, "denyWrite");
	const allowed = listed(config, "allowWrite");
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
		const searches = event.toolName === "grep" || event.toolName === "find";
		const path = (event.input as { path?: unknown } | undefined)?.path ?? (searches ? "." : undefined);
		const secret = typeof path === "string" ? unreadablePath(path, process.cwd(), denied, searches) : null;
		if (secret !== null)
			return { block: true, reason: `Refused: ${secret} holds the reader's own files (credentials, conversations, history, or a folder macOS guards with a popup), which no session reads. Search the repository, or a folder you were given. Anvil writes to Forgejo for you.` };
		const reason = refusedTool(purpose, event.toolName);
		if (reason !== null) return { block: true, reason };
		const writes = event.toolName === "write" || event.toolName === "edit";
		const kept = writes && typeof path === "string" ? unwritablePath(path, process.cwd(), fixed) : null;
		if (kept !== null)
			return { block: true, reason: `Refused: no session writes ${kept}: Anvil's git trusts it. Commit with the commit tool, and merge the default branch with merge_main.` };
		if (raw && writes && (typeof path !== "string" || outside(path, process.cwd(), allowed)))
			return { block: true, reason: `Refused: ${String(path)} is, or may lead, outside the folders this session writes: ${allowed.join(", ") || "none"}.` };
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
