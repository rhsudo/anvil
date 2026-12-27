// Where a model call's work shows, from what the server says about it (`QueueCall`): the status bar links each run
// there. The route is resolved by the caller (the layout), so this stays a plain function its tests can run.

/** What this reads of a `QueueCall` (the generated message has more; it fits as is). */
export interface QueuedCall {
	kind: string;
	chatId: string;
	repo: string;
	pr?: { owner: string; repo: string; index: number; local?: { path: string; mode: string; base: string } };
}

export type QueueTarget =
	| { to: 'pr'; owner: string; repo: string; index: string; tab: 'guide' | 'review' }
	| { to: 'local'; query: string }
	| { to: 'localPr'; query: string }
	| { to: 'chat'; id: string }
	| { to: 'queue' }
	| { to: 'overview' }
	| { to: 'pair'; repo: string }
	| { to: 'none' };

export function queueTarget(call: QueuedCall): QueueTarget {
	switch (call.kind) {
		case 'chat':
			return call.chatId ? { to: 'chat', id: call.chatId } : { to: 'none' };
		case 'guide':
		case 'review': {
			const pr = call.pr;
			// A Local PR: a local ref with its number.
			if (pr?.local && pr.index) {
				const query = new URLSearchParams({ path: pr.local.path, n: String(pr.index), tab: call.kind });
				return { to: 'localPr', query: query.toString() };
			}
			if (pr?.local) {
				const query = new URLSearchParams({ path: pr.local.path, mode: pr.local.mode, base: pr.local.base, tab: call.kind });
				return { to: 'local', query: query.toString() };
			}
			return pr?.owner ? { to: 'pr', owner: pr.owner, repo: pr.repo, index: String(pr.index), tab: call.kind } : { to: 'none' };
		}
		case 'briefing':
			return { to: 'queue' };
		case 'overview':
			return { to: 'overview' };
		case 'pair':
			return call.repo ? { to: 'pair', repo: call.repo } : { to: 'none' };
		default:
			return { to: 'none' };
	}
}
