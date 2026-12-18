// The console's layout: tabs, each one session or a group of sessions split side by side (row) or one above the other
// (col), nested. Plain data, so it is kept in the browser and survives a restart; the server knows nothing of it.

export type Pane = { session: string };
export type Split = { dir: 'row' | 'col'; ratio: number; a: Node; b: Node };
export type Node = Pane | Split;
export type Tab = { key: string; root: Node; focus: string };
/** Where a session joins a pane: beside it (left, right) or above or below it. */
export type Side = 'left' | 'right' | 'top' | 'bottom';

export const isPane = (n: Node): n is Pane => 'session' in n;

/** The sessions in a node, left to right, top to bottom. */
export const sessionsOf = (n: Node): string[] => (isPane(n) ? [n.session] : [...sessionsOf(n.a), ...sessionsOf(n.b)]);

/** The node without `keep`'s rejects: a split that loses one side becomes the other. */
export function prune(n: Node, keep: (session: string) => boolean): Node | undefined {
	if (isPane(n)) return keep(n.session) ? n : undefined;
	const a = prune(n.a, keep);
	const b = prune(n.b, keep);
	return a && b ? { ...n, a, b } : (a ?? b);
}

/** `add` joins `node` at the pane showing `target`, on `side` of it, half and half. */
export function insert(node: Node, target: string, add: Node, side: Side): Node {
	if (isPane(node)) {
		if (node.session !== target) return node;
		const dir = side === 'left' || side === 'right' ? 'row' : 'col';
		const first = side === 'left' || side === 'top';
		return { dir, ratio: 0.5, a: first ? add : node, b: first ? node : add };
	}
	return { ...node, a: insert(node.a, target, add, side), b: insert(node.b, target, add, side) };
}

/**
 * A session keeps its tab while it is live: a purpose session by its state (paused, or crashing between restarts,
 * has no process; cancelled or closed leaves at once), a plain session while its process runs.
 */
export const keepsTab = (s: { running: boolean; state: string }) => (s.state ? ['running', 'paused', 'crashing'].includes(s.state) : s.running);

let made = 0;
export const newTab = (root: Node): Tab => ({ key: `t${Date.now().toString(36)}${(made++).toString(36)}`, root, focus: sessionsOf(root)[0] });

/** Takes `session` out of whichever tab holds it; a tab left empty goes. */
export function detach(tabs: Tab[], session: string): Tab[] {
	return tabs.flatMap((t) => {
		const root = prune(t.root, (s) => s !== session);
		if (!root) return [];
		return [{ ...t, root, focus: sessionsOf(root).includes(t.focus) ? t.focus : sessionsOf(root)[0] }];
	});
}

/**
 * The tabs as the running sessions allow: an ended one leaves its pane (and a tab with none left goes), and a running
 * one in no tab gets its own, at the end. `placed`: sessions put in a tab that the list doesn't have yet (just started).
 */
export function settle(tabs: Tab[], runningIds: string[], knownIds: string[], placedIds: string[]): Tab[] {
	const running = new Set(runningIds);
	const known = new Set(knownIds);
	const placed = new Set(placedIds);
	const keep = (s: string) => running.has(s) || (!known.has(s) && placed.has(s));
	const kept = tabs.flatMap((t) => {
		const root = prune(t.root, keep);
		if (!root) return [];
		const left = sessionsOf(root);
		return [{ ...t, root, focus: left.includes(t.focus) ? t.focus : left[0] }];
	});
	const shown = new Set(kept.flatMap((t) => sessionsOf(t.root)));
	return [...kept, ...[...running].filter((s) => !shown.has(s)).map((s) => newTab({ session: s }))];
}

/** A tab read back from storage, or nothing when it isn't one. */
export function parseTabs(raw: unknown): Tab[] {
	const node = (n: unknown): Node | undefined => {
		if (!n || typeof n !== 'object') return undefined;
		const o = n as Record<string, unknown>;
		if (typeof o.session === 'string') return { session: o.session };
		const a = node(o.a);
		const b = node(o.b);
		if (!a || !b || (o.dir !== 'row' && o.dir !== 'col')) return undefined;
		const ratio = typeof o.ratio === 'number' && o.ratio > 0.05 && o.ratio < 0.95 ? o.ratio : 0.5;
		return { dir: o.dir, ratio, a, b };
	};
	if (!Array.isArray(raw)) return [];
	return raw.flatMap((t) => {
		const o = (t ?? {}) as Record<string, unknown>;
		const root = node(o.root);
		if (!root || typeof o.key !== 'string') return [];
		const focus = typeof o.focus === 'string' && sessionsOf(root).includes(o.focus) ? o.focus : sessionsOf(root)[0];
		return [{ key: o.key, root, focus }];
	});
}
