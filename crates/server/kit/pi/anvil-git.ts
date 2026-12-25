// Anvil's git guard for pi: a goal's session reads the repository's .git and never writes it. Anvil makes its commits,
// merges, branches and pushes, so a git command that writes there is refused, naming what to do instead (the sandbox
// refuses it too, without saying). Claude Code's `anvil hook git` (relay.rs) reads the same RULES from this file.
// Installed by Anvil; edits are overwritten.
//
// shortcut: best-effort, like plan mode's filter. A command hidden in a quoted string (`sh -c "git push"`), a git
// alias, or behind a wrapper option that takes a value (`sudo -u x git push`) passes; upgrade if sessions are seen
// doing that.
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

/** A git subcommand refused, and what to `use` instead: always, or (`named`) when it names something and no arg is in `unless`. */
type Rule = { git: string; named?: boolean; unless?: string[]; use: string };

// JSON, one list: relay.rs parses this list, from `export const` to the closing bracket.
export const RULES: Rule[] = [
	{ "git": "add", "use": "the `commit` tool, with a message and the paths, or everything" },
	{ "git": "commit", "use": "the `commit` tool, with a message and the paths, or everything" },
	{ "git": "merge", "use": "the `merge_main` tool; resolve a conflict in the files, then call `commit`" },
	{ "git": "pull", "use": "the `merge_main` tool; resolve a conflict in the files, then call `commit`" },
	{ "git": "fetch", "use": "nothing: Anvil fetches, and pushes when the group closes" },
	{ "git": "push", "use": "nothing: Anvil fetches, and pushes when the group closes" },
	{ "git": "checkout", "use": "`git checkout-index -f -- <file>` puts a file back as last committed, `git show <commit>:<file> > <file>` as an older commit has it. Anvil makes the branch" },
	{ "git": "restore", "use": "`git checkout-index -f -- <file>` puts a file back as last committed, `git show <commit>:<file> > <file>` as an older commit has it. Anvil makes the branch" },
	{ "git": "switch", "use": "nothing: Anvil makes the worktree and its branch" },
	{ "git": "branch", "named": true, "unless": ["-l", "--list", "--contains", "--no-contains", "--merged", "--no-merged", "--points-at"], "use": "nothing: Anvil makes the worktree and its branch" },
	{ "git": "worktree", "use": "nothing: Anvil makes the worktree and its branch" },
	{ "git": "stash", "use": "`git diff > .scratch/fix.patch`, then `git apply -R .scratch/fix.patch`, and later `git apply .scratch/fix.patch`" },
	{ "git": "mv", "use": "`mv`; the `commit` tool sees the move" },
	{ "git": "rm", "use": "`rm`; the `commit` tool sees it is gone" },
	{ "git": "rebase", "use": "the `merge_main` tool; resolve a conflict in the files, then call `commit`" },
	{ "git": "reset", "use": "undo it in the files, then call the `commit` tool. Pull requests merge by squash, so the history needs no tidying" },
	{ "git": "revert", "use": "undo it in the files, then call the `commit` tool. Pull requests merge by squash, so the history needs no tidying" },
	{ "git": "cherry-pick", "use": "undo it in the files, then call the `commit` tool. Pull requests merge by squash, so the history needs no tidying" }
];

const REASON = "This session never writes the repository's .git: Anvil does. ";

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

/** The first simple command in `command` that runs a git subcommand RULES refuses, as written, and what to use instead; `null` when none. */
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
		const hit = RULES.find(
			(r) => r.git === sub && (!r.named || (args.some((a) => !a.startsWith("-")) && !args.some((a) => r.unless?.includes(a))))
		);
		if (hit) return `Refused: ${words.join(" ")}. Instead: ${hit.use}.`;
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
