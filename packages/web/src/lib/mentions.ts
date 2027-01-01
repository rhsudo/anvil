// The composer's @ list (goals/inbox-read-shows-only-threads-agents-can, group 2): which sessions the reader can pick
// while typing an @, and what they have typed after it. Pure, so it is tested without a page.

import { isLive } from './consoleLayout.ts';

/** The sessions an @ offers: the repository session and the goal sessions (setup, plan, group, review). */
const AGENTS = ['repo', 'work', 'review'];

export type Taggable = { id: string; running: boolean; kind: string; state: string; purpose: string; repo: string };

/** The @ being typed at the end of `text`: where it is and what follows it, or null when the text ends in none. */
export function mentionAt(text: string): { at: number; query: string } | null {
	// An @ at the start or after a space, then the rest of the line (names have spaces: "Repository: anvil").
	const m = /(^|\s)@([^\n@]{0,80})$/.exec(text);
	return m ? { at: m.index + m[1].length, query: m[2] } : null;
}

/** Whether an @ reaches it: a running agent session, or a goal's work session that isn't over. At rest, the message wakes it; paused, it is told at its Resume. */
export const reachable = (s: { running: boolean; kind: string; state: string; purpose: string }) => (s.running || (s.purpose === 'work' && isLive(s))) && s.kind !== 'shell';

/** The reachable agent sessions of `repo` whose name holds `query` (any case): the repository session first. */
export function mentionCandidates<T extends Taggable>(sessions: T[], repo: string, query: string, name: (s: T) => string): T[] {
	const q = query.trim().toLowerCase();
	return sessions
		.filter((s) => reachable(s) && AGENTS.includes(s.purpose) && s.repo === repo && name(s).toLowerCase().includes(q))
		.sort((a, b) => Number(b.purpose === 'repo') - Number(a.purpose === 'repo') || name(a).localeCompare(name(b)));
}

/** A pick or Escape closed the list of the @ `closed`: it stays shut while the reader goes on typing after that @, and
 * opens again for any other @ (a new one, or the text replaced or sent). */
export function stillShut(typing: { at: number; query: string } | null, closed: { at: number; query: string } | null): boolean {
	return !!typing && !!closed && typing.at === closed.at && typing.query.startsWith(closed.query);
}

/** Whether `text` names one of the sessions called `names` as the server reads it (`mentioned`, local/inbox.rs): at an @,
 * the longest name that ends there, unless two sessions share it. */
export const namesOne = (text: string, names: string[]) =>
	[...text.matchAll(/@/g)].some(({ index }) => {
		const rest = text.slice(index + 1);
		const here = names.filter((n) => rest.startsWith(n) && !/^[\p{Alphabetic}\p{N}_./-]/u.test(rest.slice(n.length)));
		const longest = Math.max(...here.map((n) => n.length));
		return here.filter((n) => n.length === longest).length === 1;
	});

/** A tag chip's label: the name cut to its first 30 characters, plus the CLI when another chip has the same name. */
export function tagLabel(name: string, cli: string, twin: boolean): string {
	const short = name.length > 30 ? `${name.slice(0, 29).trimEnd()}…` : name;
	return twin ? `${short} · ${cli}` : short;
}
