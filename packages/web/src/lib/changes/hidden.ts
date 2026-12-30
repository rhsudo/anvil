// What the diff still hides, from the server's list and what the reader opened since. The same keys open a bar in the diff
// and take it off the list.

/** One hunk or whole file the diff hides, as the server lists it (`HiddenChange`). */
export interface Change {
	path: string;
	reason: string;
	label: string;
	key: string;
	readBefore: boolean;
	lines: number;
	rangeLabel: string;
	oldStart: number;
	oldEnd: number;
	newStart: number;
	newEnd: number;
}
/** Changes that open together: one, or a run of a file's hunks read before, as the diff folds them. */
export interface HiddenRow {
	path: string;
	label: string;
	at: string;
	lines: number;
	changes: Change[];
}
/** What holds a file's hunks read before open: its lines with a comment (`after:12`), and the lines last jumped to. */
export interface Kept {
	spots: string[];
	aim?: { start: number; end: number };
}

/** The key that opens a hunk read before; a quiet one opens by its own key. */
export const readKey = (hunk: string) => `r:${hunk}`;
/** What opens it: `file` opens everything in the file, `whole` a rename that changed nothing. */
export const keysOf = (c: Change): string[] =>
	c.reason === 'lock-file' ? ['lock', 'file'] : c.reason === 'renamed' ? ['whole'] : !c.key ? ['file'] : [...(c.reason === 'quiet' ? [c.key] : []), ...(c.readBefore ? [readKey(c.key)] : [])];

const holds = (c: Change, { spots, aim }: Kept) =>
	(!!aim && aim.start <= c.newEnd && aim.end >= c.newStart) ||
	spots.some((s) => {
		const [side, line] = [s.split(':')[0], Number(s.split(':')[1])];
		return side === 'after' ? line >= c.newStart && line <= c.newEnd : line >= c.oldStart && line <= c.oldEnd;
	});

export function stillHidden(changes: Change[], opened: Record<string, string[]>, kept: (path: string) => Kept): HiddenRow[] {
	const rows: HiddenRow[] = [];
	for (const c of changes) {
		const keys = opened[c.path] ?? [];
		if (c.key && keys.includes('file')) continue;
		if (keysOf(c).every((k) => keys.includes(k) || (k === readKey(c.key) && holds(c, kept(c.path))))) continue;
		const last = rows.at(-1);
		if (c.reason === 'read-before' && last?.path === c.path && last.changes[0].reason === 'read-before') {
			last.changes.push(c);
			last.lines += c.lines;
			last.label = `${last.changes.length.toLocaleString()} changes read before`;
			last.at = '';
		} else rows.push({ path: c.path, label: c.label, at: c.rangeLabel, lines: c.lines, changes: [c] });
	}
	return rows;
}

/** "You read 12 of 40 changed lines": what isn't hidden. */
export const youRead = (changed: number, rows: HiddenRow[]) =>
	`You read ${(changed - rows.reduce((n, r) => n + r.lines, 0)).toLocaleString()} of ${changed.toLocaleString()} changed ${changed === 1 ? 'line' : 'lines'}`;
