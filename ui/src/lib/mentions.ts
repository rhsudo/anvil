// The composer's @ list (goals/inbox-read-shows-only-threads-agents-can, group 2): which sessions the reader can pick
// while typing an @, and what they have typed after it. Pure, so it is tested without a page.

/** The sessions an @ offers: the repository session and the goal sessions (setup, plan, group, review). */
const AGENTS = ['repo', 'setup', 'plan', 'group', 'review'];

export type Taggable = { id: string; running: boolean; kind: string; purpose: string; repo: string };

/** The @ being typed at the end of `text`: where it is and what follows it, or null when the text ends in none. */
export function mentionAt(text: string): { at: number; query: string } | null {
	// An @ at the start or after a space, then the rest of the line (names have spaces: "Repository: anvil").
	const m = /(^|\s)@([^\n@]{0,80})$/.exec(text);
	return m ? { at: m.index + m[1].length, query: m[2] } : null;
}

/** The running agent sessions of `repo` whose name holds `query` (any case): the repository session first. */
export function mentionCandidates<T extends Taggable>(sessions: T[], repo: string, query: string, name: (s: T) => string): T[] {
	const q = query.trim().toLowerCase();
	return sessions
		.filter((s) => s.running && s.kind !== 'shell' && AGENTS.includes(s.purpose) && s.repo === repo && name(s).toLowerCase().includes(q))
		.sort((a, b) => Number(b.purpose === 'repo') - Number(a.purpose === 'repo') || name(a).localeCompare(name(b)));
}

/** A pick or Escape closed the list of the @ `closed`: it stays shut while the reader goes on typing after that @, and
 * opens again for any other @ (a new one, or the text replaced or sent). */
export function stillShut(typing: { at: number; query: string } | null, closed: { at: number; query: string } | null): boolean {
	return !!typing && !!closed && typing.at === closed.at && typing.query.startsWith(closed.query);
}

/** A tag chip's label: the name cut to its first 30 characters, plus the CLI when another chip has the same name. */
export function tagLabel(name: string, cli: string, twin: boolean): string {
	const short = name.length > 30 ? `${name.slice(0, 29).trimEnd()}…` : name;
	return twin ? `${short} · ${cli}` : short;
}
