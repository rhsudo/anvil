// Terminal sessions as the server last sent them: one Watch stream, started by the layout, read by every view.
import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { terminal } from './api.ts';
import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';
import type { GoalStart } from '../client/anvil/v1/work_pb.ts';
import { applyFlags } from './flags.svelte.ts';
import { proposals } from './issues.svelte.ts';
import { inboxList } from './inbox.svelte.ts';
import { applyMode, pairAvailable } from './mode.svelte.ts';
import { phoneWindow } from './phone.svelte.ts';
import { detach, insert, isLive, keepsTab, newTab, pairPane, paneId, paneIdsOf, panesOf, parseTabs, searchPane, sessionPane, sessionsOf, settle, SEARCH_PANE_KEY, type Pane, type Side, type Tab } from './consoleLayout.ts';

export const sessions = $state({
	list: [] as TerminalSession[],
	/** The goals with a group that can start now, as Anvil decides. */
	starts: [] as GoalStart[],
	/** Why new sessions cannot start (the helper is from another Anvil); empty when they can. */
	problem: '',
	/** Whether the list has come once: before it, an empty list doesn't mean nothing runs. */
	loaded: false
});

/** Reads the list until `signal` aborts, reconnecting after a failure (Anvil restarted). */
export async function watchTerminals(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			for await (const r of terminal.watchTerminals({}, { signal })) {
				sessions.list = r.sessions;
				sessions.starts = r.starts;
				sessions.problem = r.helperProblem;
				sessions.loaded = true;
				settleConsole();
				proposals.list = r.proposals;
				inboxList.threads = r.inbox?.threads ?? [];
				inboxList.waiting = r.inbox?.waiting ?? 0;
				inboxList.steps = r.inbox?.steps ?? [];
				inboxList.ci = r.inbox?.ci ?? [];
				applyMode(r.mode);
				applyFlags(r.flags);
			}
		} catch {
			if (signal.aborted) return;
		}
		await new Promise((r) => setTimeout(r, 2000));
	}
}

export const kindLabel = (kind: string) => ({ claude: 'Claude Code', pi: 'pi', shell: 'Shell' })[kind] ?? kind;

const PURPOSE: Record<string, string> = { repo: 'repository', issue: 'new issue', work: 'goal work', council: 'plan council' };
/** What a session is for; one without a purpose of its own is its CLI. */
export const purposeOf = (s: { purpose: string; kind: string }) => PURPOSE[s.purpose] ?? kindLabel(s.kind);

/** The last part of a folder path. */
export const folderName = (path: string) => path.replace(/\/+$/, '').split('/').pop() || path;

/** Where a session runs: its CLI and folder. */
export const sessionPlace = (s: { kind: string; cwd: string }) => `${kindLabel(s.kind)} · ${folderName(s.cwd)}`;

/** A session's name: what Anvil says it is for (its issue, goal or first prompt), else where it runs. */
export const sessionName = (s: { title: string; kind: string; cwd: string }) => s.title || sessionPlace(s);

/** The start a live goal work session's header offers: its goal's next group, when that can start now. */
export const startOf = (s: TerminalSession) => (isLive(s) ? sessions.starts.find((x) => x.sessionId === s.id) : undefined);

/** What a goal's group review waits for, while it waits its turn on its model; '' otherwise. */
export const reviewWaitsFor = (goalId: string) => sessions.list.find((s) => s.purpose === 'review' && s.goalId === goalId && s.waitsFor)?.waitsFor ?? '';

let token: Promise<string> | undefined;
/** The WebSocket's secret, asked once per page (it changes only when Anvil restarts; a refused socket asks again). */
export function socketToken(fresh = false) {
	if (fresh || !token)
		token = terminal
			.getTerminalToken({})
			.then((r) => r.token)
			.catch((e: unknown) => {
				// Not kept: the next view asks again rather than inheriting the failure.
				token = undefined;
				throw e;
			});
	return token;
}

const DOCK = 'anvil.repoPanel.open';
const LAYOUT = 'anvil.console.layout';
const stored = (() => {
	try {
		return JSON.parse(globalThis.localStorage?.getItem(LAYOUT) ?? '{}') as { tabs?: unknown; active?: unknown; expanded?: unknown };
	} catch {
		return {};
	}
})();
/** The console, the right panel on every page: open or not, expanded over the page or beside it, and its tabs. */
export const dock: {
	open: boolean;
	expanded: boolean;
	tabs: Tab[];
	active: string;
	repo: string;
	all: boolean;
	adding: false | 'tab' | Side;
} = $state({
	open: globalThis.localStorage?.getItem(DOCK) === '1',
	/** Over the whole page, not beside it. */
	expanded: stored.expanded === true,
	tabs: parseTabs(stored.tabs),
	/** The shown tab's key. */
	active: typeof stored.active === 'string' ? stored.active : '',
	/** The repository the page is about (the last one named): where a new session starts. */
	repo: '',
	/** The console shows every session, ended ones too, in place of its tabs. */
	all: false,
	/** The console shows New session in place of its tabs; with a side, the new one joins the shown tab there. */
	adding: false
});
/** Sessions put in a tab before the list has them; `show`: the one to bring forward once it is there. */
let placed: string[] = [];
let show = '';

function save() {
	localStorage.setItem(LAYOUT, JSON.stringify({ tabs: dock.tabs, active: dock.active, expanded: dock.expanded }));
}

/** The tabs as the session list allows (an ended session leaves, a new running one gets a tab), then saved. */
export function settleConsole() {
	// Before the list has come once, no tab is judged: every session would look ended.
	if (!sessions.loaded) return;
	const known = sessions.list.map((s) => s.id);
	placed = placed.filter((id) => !known.includes(id));
	dock.tabs = settle(
		dock.tabs,
		sessions.list.filter(keepsTab).map((s) => s.id),
		known,
		placed
	);
	const holder = show && dock.tabs.find((t) => sessionsOf(t.root).includes(show));
	if (holder) {
		dock.active = holder.key;
		holder.focus = show;
		show = '';
	}
	if (!dock.tabs.some((t) => t.key === dock.active)) dock.active = dock.tabs[0]?.key ?? '';
	save();
}

export function saveConsole() {
	save();
}

export function setDockOpen(open: boolean) {
	dock.open = open;
	localStorage.setItem(DOCK, open ? '1' : '0');
}

export function setExpanded(on: boolean) {
	dock.expanded = on;
	save();
}

function toSessionPage(id: string) {
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
	void goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(id)}`);
}

/** Opens the console on a session: its tab, with it focused (it gets a tab of its own once the list has it). The phone's
 * layout has no console: there it is the session's page. */
export function showInDock(id: string) {
	if (phoneWindow()) return toSessionPage(id);
	dock.all = false;
	dock.adding = false;
	show = id;
	setDockOpen(true);
	settleConsole();
}

const clonePane = (pane: Pane): Pane => (pane.kind === 'search' ? searchPane(pane.key) : pane.kind === 'pair' ? pairPane(pane.key) : sessionPane(pane.session));

/** The tab and pane identity holding the single Search pane, if it is already in a tab. */
function searchHolder() {
	for (const tab of dock.tabs) {
		const pane = panesOf(tab.root).find((p) => p.kind === 'search');
		if (pane) return { tab, id: paneId(pane) };
	}
	return undefined;
}

/** Opens the console on the single Search pane, focusing it if it already has a tab. */
export function openSearch() {
	dock.all = false;
	dock.adding = false;
	setDockOpen(true);
	const holder = searchHolder();
	if (holder) {
		dock.active = holder.tab.key;
		holder.tab.focus = holder.id;
		save();
		return;
	}
	const tab = newTab(searchPane());
	dock.tabs = [...dock.tabs, tab];
	dock.active = tab.key;
	save();
}

/** The tab and pane identity holding a repository's Pair pane, if it is already in a tab. */
function pairHolder(repo: string) {
	for (const tab of dock.tabs) {
		const pane = panesOf(tab.root).find((p) => p.kind === 'pair' && p.key === repo);
		if (pane) return { tab, id: paneId(pane) };
	}
	return undefined;
}

/** Opens the console on `repo`'s single Pair pane, focusing it if it already has a tab. */
export function openPair(repo: string) {
	if (!pairAvailable() || !repo) return;
	dock.all = false;
	dock.adding = false;
	setDockOpen(true);
	const holder = pairHolder(repo);
	if (holder) {
		dock.active = holder.tab.key;
		holder.tab.focus = holder.id;
		save();
		return;
	}
	const tab = newTab(pairPane(repo));
	dock.tabs = [...dock.tabs, tab];
	dock.active = tab.key;
	save();
}

/** `repo`'s Pair pane joins the shown tab beside its focused pane (on `side`), out of whichever tab had it. */
export function joinPair(repo: string, side: Side) {
	if (!pairAvailable() || !repo) return;
	const tab = dock.tabs.find((t) => t.key === dock.active);
	if (!tab) return openPair(repo);
	const existing = pairHolder(repo);
	if (existing && existing.tab.key === tab.key && tab.focus === existing.id) return openPair(repo);
	const tabKey = tab.key;
	const target = tab.focus;
	const pairId = existing?.id ?? repo;
	dock.tabs = detach(dock.tabs, pairId);
	const into = dock.tabs.find((t) => t.key === tabKey);
	if (!into) return openPair(repo);
	into.root = insert(into.root, target, pairPane(pairId), side);
	into.focus = pairId;
	dock.active = into.key;
	dock.all = false;
	dock.adding = false;
	setDockOpen(true);
	save();
}

/** The single Search pane joins the shown tab beside its focused pane (on `side`), out of whichever tab had it. */
export function joinSearch(side: Side) {
	const tab = dock.tabs.find((t) => t.key === dock.active);
	if (!tab) return openSearch();
	const existing = searchHolder();
	if (existing && existing.tab.key === tab.key && tab.focus === existing.id) return openSearch();
	const tabKey = tab.key;
	const target = tab.focus;
	const searchId = existing?.id ?? SEARCH_PANE_KEY;
	dock.tabs = detach(dock.tabs, searchId);
	const into = dock.tabs.find((t) => t.key === tabKey);
	if (!into) return openSearch();
	into.root = insert(into.root, target, searchPane(searchId), side);
	into.focus = searchId;
	dock.active = into.key;
	dock.all = false;
	dock.adding = false;
	setDockOpen(true);
	save();
}

/** `session` joins the shown tab beside its focused pane (on `side`), out of whichever tab had it. */
export function joinShown(session: string, side: Side) {
	const tab = dock.tabs.find((t) => t.key === dock.active);
	if (!tab) return showInDock(session);
	if (!sessions.list.some((s) => s.id === session)) placed = [...placed, session];
	const target = tab.focus;
	dock.tabs = detach(dock.tabs, session);
	const into = dock.tabs.find((t) => t.key === tab.key);
	if (!into) return;
	into.root = insert(into.root, target, sessionPane(session), side);
	into.focus = session;
	dock.active = into.key;
	dock.adding = false;
	save();
}

/** A whole tab joins a pane, on `side` of it (a tab dragged onto a terminal's or Search pane's edge). */
export function joinTab(key: string, target: string, side: Side) {
	const from = dock.tabs.find((t) => t.key === key);
	const into = dock.tabs.find((t) => t !== from && paneIdsOf(t.root).includes(target));
	if (!from || !into) return;
	into.root = insert(into.root, target, from.root, side);
	dock.tabs = dock.tabs.filter((t) => t !== from);
	dock.active = into.key;
	save();
}

/** The shown group comes apart: each of its panes in a tab of its own, where the group was. */
export function unsplit() {
	const at = dock.tabs.findIndex((t) => t.key === dock.active);
	if (at < 0) return;
	const group = dock.tabs[at];
	const own = panesOf(group.root).map((pane) => {
		const id = paneId(pane);
		return id === group.focus ? { ...group, root: clonePane(pane), focus: id } : newTab(clonePane(pane));
	});
	dock.tabs = [...dock.tabs.slice(0, at), ...own, ...dock.tabs.slice(at + 1)];
	save();
}

/** One pane leaves its group for a tab of its own, beside it. */
export function separate(id: string) {
	const at = dock.tabs.findIndex((t) => paneIdsOf(t.root).includes(id));
	if (at < 0) return;
	const pane = panesOf(dock.tabs[at].root).find((p) => paneId(p) === id);
	if (!pane) return;
	const rest = detach([dock.tabs[at]], id);
	const own = newTab(clonePane(pane));
	dock.tabs = [...dock.tabs.slice(0, at), ...rest, own, ...dock.tabs.slice(at + 1)];
	dock.active = own.key;
	save();
}

/** An ended session that can leave the list: not running, and (a purpose session) closed or cancelled. */
export const dismissable = (s: { running: boolean; state: string }) => !s.running && (!s.state || s.state === 'closed' || s.state === 'cancelled');

/** Dismisses every dismissable session; the first refusal is thrown. */
/** Dismisses the ended sessions of `list` (the console's: in Quiet mode, shells only). */
export async function dismissEnded(list = sessions.list) {
	const failed = (await Promise.allSettled(list.filter(dismissable).map((s) => terminal.dismissTerminal({ id: s.id })))).find((r) => r.status === 'rejected');
	if (failed) throw failed.reason;
}

/** Lists every session in the dock, ended ones too (Local's list until the dock). */
export function showAllSessions() {
	dock.all = true;
	dock.adding = false;
	setDockOpen(true);
}

/** Opens a session where it starts: a running one in the dock, an ended one on its page (its last screen). */
export function openSession(id: string) {
	if (sessions.list.some((s) => s.id === id && s.running)) return showInDock(id);
	toSessionPage(id);
}

/** The page is about `repo` now: a new session starts there. The console's tabs stay as they are. */
export function dockRepository(repo: string) {
	dock.repo = repo;
}
