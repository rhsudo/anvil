// Terminal sessions as the server last sent them: one Watch stream, started by the layout, read by every view.
import { terminal } from './api.ts';
import type { TerminalSession } from '../client/anvil/v1/terminal_pb.ts';
import { proposals } from './issues.svelte.ts';

export const sessions = $state({
	list: [] as TerminalSession[],
	/** Why new sessions cannot start (the helper is from another Anvil); empty when they can. */
	problem: ''
});

/** Reads the list until `signal` aborts, reconnecting after a failure (Anvil restarted). */
export async function watchTerminals(signal: AbortSignal) {
	while (!signal.aborted) {
		try {
			for await (const r of terminal.watchTerminals({}, { signal })) {
				sessions.list = r.sessions;
				sessions.problem = r.helperProblem;
				proposals.list = r.proposals;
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
