// Terminal sessions as the server last sent them: one Watch stream, started by the layout, read by every view.
import { goto } from '$app/navigation';
import { resolve } from '$app/paths';
import { terminal } from './api.ts';
import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';
import { proposals } from './issues.svelte.ts';
import { inboxList } from './inbox.svelte.ts';
import { verifierToFollow } from './follow.ts';

export const sessions = $state({
	list: [] as TerminalSession[],
	/** Why new sessions cannot start (the helper is from another Anvil); empty when they can. */
	problem: ''
});

/** Reads the list until `signal` aborts, reconnecting after a failure (Anvil restarted). */
export async function watchTerminals(signal: AbortSignal) {
	while (!signal.aborted) {
		// The first list after a (re)connect is what already runs: a page load follows no verifier.
		let first = true;
		try {
			for await (const r of terminal.watchTerminals({}, { signal })) {
				const verifier = first ? undefined : verifierToFollow(sessions.list, r.sessions);
				first = false;
				sessions.list = r.sessions;
				if (verifier) showInDock(verifier);
				sessions.problem = r.helperProblem;
				proposals.list = r.proposals;
				inboxList.threads = r.inbox?.threads ?? [];
				inboxList.waiting = r.inbox?.waiting ?? 0;
				inboxList.steps = r.inbox?.steps ?? [];
				inboxList.ci = r.inbox?.ci ?? [];
			}
		} catch {
			if (signal.aborted) return;
		}
		await new Promise((r) => setTimeout(r, 2000));
	}
}

export const kindLabel = (kind: string) => ({ claude: 'Claude Code', pi: 'pi', shell: 'Shell' })[kind] ?? kind;

/** The last part of a folder path. */
export const folderName = (path: string) => path.replace(/\/+$/, '').split('/').pop() || path;

/** Where a session runs: its CLI and folder. */
export const sessionPlace = (s: { kind: string; cwd: string }) => `${kindLabel(s.kind)} · ${folderName(s.cwd)}`;

/** A session's name: what Anvil says it is for (its issue, goal or first prompt), else where it runs. */
export const sessionName = (s: { title: string; kind: string; cwd: string }) => s.title || sessionPlace(s);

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
// The pick survives a reload of the window, not a restart: a session it names may have ended, and then the dock falls back.
const PICK = 'anvil.dock.pick';
const saved = (key: string) => globalThis.sessionStorage?.getItem(`${PICK}.${key}`) ?? '';
const savePick = () => {
	sessionStorage.setItem(`${PICK}.shown`, dock.shown);
	sessionStorage.setItem(`${PICK}.for`, dock.pickedFor);
	sessionStorage.setItem(`${PICK}.split`, dock.split);
};
/** The terminal dock, the right panel on every page: open or not, and the session the reader picked in it. */
export const dock = $state({
	open: globalThis.localStorage?.getItem(DOCK) === '1',
	/** The picked session's id; empty: the page's repository session. */
	shown: saved('shown'),
	/** The repository the pick was made on; empty: the next one a page names. */
	pickedFor: saved('for'),
	/** The repository the dock is about (the page's, else the last). */
	repo: '',
	/** The dock shows every session, ended ones too, in place of a terminal. */
	all: false,
	/** A second session pinned beside the shown one (Split); empty: one session. */
	split: saved('split')
});

/** Pins `id` beside the session the dock shows, or (empty) ends the split. */
export function splitDock(id: string) {
	dock.split = id;
	savePick();
}

export function setDockOpen(open: boolean) {
	dock.open = open;
	localStorage.setItem(DOCK, open ? '1' : '0');
}

/** Shows a session in the dock and opens it (empty: the repository's session). It stays until a page about another repository. */
export function showInDock(id: string) {
	dock.all = false;
	dock.shown = id;
	dock.pickedFor = dock.repo;
	savePick();
	setDockOpen(true);
}

/** Lists every session in the dock, ended ones too (Local's list until the dock). */
export function showAllSessions() {
	dock.all = true;
	setDockOpen(true);
}

/** Opens a session where it starts: a running one in the dock, an ended one on its page (its last screen). */
export function openSession(id: string) {
	if (sessions.list.some((s) => s.id === id && s.running)) return showInDock(id);
	// eslint-disable-next-line svelte/no-navigation-without-resolve -- the route is resolved; only the query differs
	void goto(`${resolve('/local/terminal')}?id=${encodeURIComponent(id)}`);
}

/** The page is about `repo` now: a pick made on another repository gives way to this one's session. */
export function dockRepository(repo: string) {
	if (dock.shown && dock.pickedFor && dock.pickedFor !== repo) dock.shown = '';
	else if (dock.shown) dock.pickedFor = repo;
	savePick();
	dock.repo = repo;
}
