// A saved issue's moves between its states, for IssueState.svelte and the phone. The page shows the change when the server
// records it (WatchIssue), so nothing here is optimistic.
import { ConnectError } from '@connectrpc/connect';
import { issue as issues } from '#lib/api.ts';
import { shown } from '#lib/shown.svelte.ts';
import type { Issue } from '../../client/anvil/v1/issue_pb.ts';

export class IssueMoves {
	note = $state('');
	/** Close or Park, once picked: the note it needs shows only then. */
	pending = $state<'closed' | 'parked' | ''>('');
	busy = $state(false);
	error = $state('');
	readonly #issue: () => Issue;

	constructor(issue: () => Issue) {
		this.#issue = issue;
	}

	/** Whether Anvil took it: it refuses a close without evidence and a park without a reason, and says why. */
	async move(state: string) {
		if (this.busy) return false;
		const { id } = this.#issue();
		this.busy = true;
		this.error = '';
		const text = this.note.trim();
		// A url is the pull request that fixed it; anything else is a note.
		const evidence = state === 'closed' ? { evidenceKind: /^https?:\/\//.test(text) ? 'pr' : 'note', evidence: text } : {};
		try {
			await issues.setIssueState({ id, state, reason: state === 'parked' ? text : '', ...evidence });
			await shown(() => this.#issue()?.id !== id || this.#issue().state === state);
			this.cancel();
			return true;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
			return false;
		} finally {
			this.busy = false;
		}
	}
	cancel = () => {
		this.pending = '';
		this.note = '';
	};
}
