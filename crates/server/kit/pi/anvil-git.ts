// Anvil's branch guard for pi: Anvil makes the worktree and branch and pushes at Close, so a session's bash never
// creates or switches branches, adds worktrees or pushes. Claude Code's `anvil hook git` (relay.rs) reads the same
// RULES from this file. Installed by Anvil; edits are overwritten.
//
// shortcut: best-effort, like plan mode's filter. A command hidden in a quoted string (`sh -c "git push"`), a git
// alias, or behind a wrapper option that takes a value (`sudo -u x git push`) passes; upgrade if sessions are seen
// doing that.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

/** A git subcommand refused: always, when an arg is one of `flags`, or (`named`) when it names something and no arg is in `unless`. */
type Rule = { git: string; flags?: string[]; named?: boolean; unless?: string[] };

// JSON, one list: relay.rs parses this list, from `export const` to the closing bracket.
export const RULES: Rule[] = [
	{ "git": "checkout", "flags": ["-b", "-B", "--orphan"] },
	{ "git": "switch" },
	{ "git": "branch", "named": true, "unless": ["-d", "-D", "--delete", "-l", "--list", "--contains", "--no-contains", "--merged", "--no-merged", "--points-at"] },
	{ "git": "worktree" },
	{ "git": "push" }
];

const REASON = "Anvil makes the worktree and branch, and pushes at Close: this session only commits. Refused: ";

/** Words a command may start with before the program it runs: shell keywords and wrappers (their options skipped; `timeout` also its duration). */
const WRAPPERS = ["!", "{", "if", "then", "else", "elif", "do", "while", "until", "sudo", "env", "command", "nohup", "time", "timeout"];

/**
 * The words of each simple command in `command`: split on `;`, `&`, `|`, parentheses, newlines and command substitutions,
 * quotes and backslashes respected. A here-document's body is text, not commands: it is skipped.
 */
function segments(command: string): string[][] {
	const out: string[][] = [];
	let words: string[] = [];
	let word = "";
	let inWord = false;
	let quote: string | null = null;
	/** Here-documents opened on this line, read after it: their end words, and whether leading tabs are stripped (`<<-`). */
	let heredocs: { end: string; tabs: boolean }[] = [];
	const endWord = () => {
		if (inWord) words.push(word);
		word = "";
		inWord = false;
	};
	for (let i = 0; i < command.length; i++) {
		const c = command[i];
		const substitution = c === "`" || (c === "$" && command[i + 1] === "(");
		if (quote === "'") {
			if (c === "'") quote = null;
			else word += c;
		} else if (quote === '"' && !substitution) {
			// A substitution inside double quotes runs: it falls through and reads as a command of its own.
			if (c === '"') quote = null;
			else if (c === "\\") word += command[++i] ?? "";
			else word += c;
		} else if ((c === "'" || c === '"') && quote === null) {
			quote = c;
			inWord = true;
		} else if (c === "\\") {
			word += command[++i] ?? "";
			inWord = true;
		} else if (c !== "\n" && /\s/.test(c)) {
			endWord();
		} else if (c === "<" && command.startsWith("<<", i) && command[i + 2] !== "<" && command[i - 1] !== "<") {
			// `<<END` or `<<-END`, the end word perhaps quoted: its body starts on the next line.
			endWord();
			i += 2;
			const tabs = command[i] === "-";
			if (tabs) i++;
			while (command[i] === " " || command[i] === "\t") i++;
			let end = "";
			while (i < command.length && !/[\s;&|()<>]/.test(command[i])) {
				if (command[i] !== "'" && command[i] !== '"' && command[i] !== "\\") end += command[i];
				i++;
			}
			i--;
			if (end) heredocs.push({ end, tabs });
		} else if (";&|()\n`".includes(c) || substitution) {
			if (c === "$") i++;
			quote = null;
			endWord();
			if (words.length) out.push(words);
			words = [];
			// The line ended: skip the bodies of its here-documents, through each end line.
			if (c === "\n") {
				for (const { end, tabs } of heredocs) {
					while (i < command.length) {
						const next = command.indexOf("\n", i + 1);
						const stop = next < 0 ? command.length : next;
						const line = command.slice(i + 1, stop);
						i = stop;
						if ((tabs ? line.replace(/^\t+/, "") : line) === end) break;
					}
				}
				heredocs = [];
			}
		} else {
			word += c;
			inWord = true;
		}
	}
	endWord();
	if (words.length) out.push(words);
	return out;
}

/** The first simple command in `command` that runs a git subcommand RULES refuses, as written; `null` when none. */
export function refused(command: string): string | null {
	for (const words of segments(command)) {
		// Only the program a command runs: after `NAME=value` assignments, keywords and wrappers. `git` as an argument
		// (`echo git push`) is text.
		let at = 0;
		while (at < words.length) {
			const w = words[at];
			if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(w)) at++;
			else if (WRAPPERS.includes(w)) {
				at++;
				while (at < words.length && words[at].startsWith("-")) at++;
				if (w === "timeout") at++;
			} else break;
		}
		if (at >= words.length || !(words[at] === "git" || words[at].endsWith("/git"))) continue;
		let i = at + 1;
		// git's own options before the subcommand; these take the next word as their value.
		while (i < words.length && words[i].startsWith("-")) {
			i += ["-C", "-c", "--git-dir", "--work-tree", "--namespace"].includes(words[i]) ? 2 : 1;
		}
		if (i >= words.length) continue;
		const [sub, args] = [words[i], words.slice(i + 1)];
		const hit = RULES.some((r) => {
			if (r.git !== sub) return false;
			// A short flag may carry its value attached (`-bname`).
			if (r.flags?.length) return args.some((a) => r.flags!.some((f) => a === f || (/^-[^-]$/.test(f) && a.startsWith(f))));
			if (r.named) return args.some((a) => !a.startsWith("-")) && !args.some((a) => r.unless?.includes(a));
			return true;
		});
		if (hit) return words.join(" ");
	}
	return null;
}

export default function (pi: ExtensionAPI) {
	pi.on("tool_call", async (event) => {
		if (event.toolName !== "bash") return;
		const found = refused(String((event.input as { command?: unknown }).command ?? ""));
		if (found !== null) return { block: true, reason: REASON + found };
	});
}
