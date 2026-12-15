// "Since you left" in the reader's words: why an item left the queue, and the decisions grouped by what they were for.

const ENDED: Record<string, string> = {
	'': 'finished',
	done: 'finished',
	ready: 'finished',
	ended: 'ended',
	setup_cancelled: 'setup cancelled',
	unstartable: "couldn't start",
	'no goal': 'no goal'
};

/** Why a done item left the queue, as the runner recorded it, in plain words. */
export const endedLabel = (ended: string) => ENDED[ended] ?? ended.replaceAll('_', ' ');

/** Items grouped by title, first-seen order kept; an untitled one under "Other". */
export function byTitle<T extends { title: string }>(list: T[]): [string, T[]][] {
	const groups = new Map<string, T[]>();
	for (const d of list) {
		const key = d.title || 'Other';
		groups.set(key, [...(groups.get(key) ?? []), d]);
	}
	return [...groups];
}

/** The Inbox page's query for a wait's `open` ("step=<goal> <step>"), encoded. */
export function inboxQuery(open: string) {
	const at = open.indexOf('=');
	return new URLSearchParams({ [open.slice(0, at)]: open.slice(at + 1) }).toString();
}
