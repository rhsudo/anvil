// The console's layout: tabs, each one pane or a group of panes split side by side (row) or one above the other
// (col), nested. A pane is a terminal session, the built-in Search pane or a repository's Pair pane. Plain data, so it is
// kept in the browser and survives a restart; the server knows nothing of it.

export type SessionPane = { kind: 'session'; session: string };
export type SearchPane = { kind: 'search'; key: string };
export type PairPane = { kind: 'pair'; key: string };
export type Pane = SessionPane | SearchPane | PairPane;
export type Split = { dir: 'row' | 'col'; ratio: number; a: Node; b: Node };
export type Node = Pane | Split;
export type Tab = { key: string; root: Node; focus: string };
/** Where a pane joins another: beside it (left, right) or above or below it. */
export type Side = 'left' | 'right' | 'top' | 'bottom';

/** The singleton Search pane's key. */
export const SEARCH_PANE_KEY = 'search';
export const sessionPane = (session: string): SessionPane => ({ kind: 'session', session });
export const searchPane = (key = SEARCH_PANE_KEY): SearchPane => ({ kind: 'search', key });
export const pairPane = (repo: string): PairPane => ({ kind: 'pair', key: repo });

export const isPane = (n: Node): n is Pane => 'kind' in n;
export const isSearchPane = (p: Pane): p is SearchPane => p.kind === 'search';
export const isPairPane = (p: Pane): p is PairPane => p.kind === 'pair';

/** Stable pane identity: a session's id or a search pane's key. */
export const paneId = (p: Pane): string => (p.kind === 'session' ? p.session : p.key);

/** All panes in a node, left to right, top to bottom. */
export const panesOf = (n: Node): Pane[] => (isPane(n) ? [n] : [...panesOf(n.a), ...panesOf(n.b)]);

/** Pane identities in a node, left to right, top to bottom. */
export const paneIdsOf = (n: Node): string[] => panesOf(n).map(paneId);

/** The sessions in a node, left to right, top to bottom (search panes have none). */
export const sessionsOf = (n: Node): string[] => panesOf(n).flatMap((p) => (p.kind === 'session' ? [p.session] : []));

/** The node without `keep`'s rejects: a split that loses one side becomes the other. */
export function prune(n: Node, keep: (pane: Pane) => boolean): Node | undefined {
	if (isPane(n)) return keep(n) ? n : undefined;
	const a = prune(n.a, keep);
	const b = prune(n.b, keep);
	return a && b ? { ...n, a, b } : (a ?? b);
}

/** `add` joins `node` at the pane with identity `target`, on `side` of it, half and half. */
export function insert(node: Node, target: string, add: Node, side: Side): Node {
	if (isPane(node)) {
		if (paneId(node) !== target) return node;
		const dir = side === 'left' || side === 'right' ? 'row' : 'col';
		const first = side === 'left' || side === 'top';
		return { dir, ratio: 0.5, a: first ? add : node, b: first ? node : add };
	}
	return { ...node, a: insert(node.a, target, add, side), b: insert(node.b, target, add, side) };
}

/** A purpose session that isn't over: paused, at rest, waiting its turn, or crashing between restarts, it has no process. */
export const isLive = (s: { state: string }) => ['running', 'paused', 'awaiting', 'waiting', 'crashing'].includes(s.state);

/** A purpose session's state in words. */
export function stateLabel(s: { state: string; waking: boolean; waitsFor?: string }): string {
	if (s.state === 'waiting') return `Waiting: ${s.waitsFor}`;
	if (s.state === 'awaiting') return s.waking ? 'waiting to wake' : 'waiting on its pull request';
	return s.state === 'crashing' ? 'keeps exiting' : s.state;
}

/** A session keeps its tab while it is live: a purpose session by its state, a plain session while its process runs. */
export const keepsTab = (s: { running: boolean; state: string }) => (s.state ? isLive(s) : s.running);

let made = 0;
export const newTab = (root: Node): Tab => ({ key: `t${Date.now().toString(36)}${(made++).toString(36)}`, root, focus: paneIdsOf(root)[0] ?? '' });

/** Takes the pane with identity `id` out of whichever tab holds it; a tab left empty goes. */
export function detach(tabs: Tab[], id: string): Tab[] {
	return tabs.flatMap((t) => {
		const root = prune(t.root, (pane) => paneId(pane) !== id);
		if (!root) return [];
		const ids = paneIdsOf(root);
		return [{ ...t, root, focus: ids.includes(t.focus) ? t.focus : (ids[0] ?? '') }];
	});
}

/**
 * The tabs as the running sessions allow: an ended session leaves its pane (and a tab with none left goes), Search and
 * Pair panes stay, and a running session in no tab gets a tab of its own, at the end. `placed`: sessions put in a tab that
 * the list doesn't have yet (just started).
 */
export function settle(tabs: Tab[], runningIds: string[], knownIds: string[], placedIds: string[]): Tab[] {
	const running = new Set(runningIds);
	const known = new Set(knownIds);
	const placed = new Set(placedIds);
	const keep = (pane: Pane) => pane.kind !== 'session' || running.has(pane.session) || (!known.has(pane.session) && placed.has(pane.session));
	const kept = tabs.flatMap((t) => {
		const root = prune(t.root, keep);
		if (!root) return [];
		const left = paneIdsOf(root);
		return [{ ...t, root, focus: left.includes(t.focus) ? t.focus : (left[0] ?? '') }];
	});
	const shown = new Set(kept.flatMap((t) => paneIdsOf(t.root)));
	return [...kept, ...[...running].filter((s) => !shown.has(s)).map((s) => newTab(sessionPane(s)))];
}

/** A tab read back from storage, or nothing when it isn't one; old stored session panes get their kind. */
export function parseTabs(raw: unknown): Tab[] {
	const node = (n: unknown): Node | undefined => {
		if (!n || typeof n !== 'object') return undefined;
		const o = n as Record<string, unknown>;
		if (o.kind === 'session' && typeof o.session === 'string') return sessionPane(o.session);
		if (o.kind === 'search' && typeof o.key === 'string') return searchPane(o.key);
		if (o.kind === 'pair' && typeof o.key === 'string') return pairPane(o.key);
		if (o.kind === undefined && typeof o.session === 'string') return sessionPane(o.session);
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
		const ids = paneIdsOf(root);
		const focus = typeof o.focus === 'string' && ids.includes(o.focus) ? o.focus : (ids[0] ?? '');
		return [{ key: o.key, root, focus }];
	});
}
