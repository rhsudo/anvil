// The issue the reader just approved: its proposal leaves the list, and the issue stays where it was approved, for Save.
import { ConnectError } from '@connectrpc/connect';
import { issue as issues } from '../api.ts';
import type { Issue } from '../../client/anvil/v1/issue_pb.ts';

/** Create it as the component starts. `id`: the session shown; `waits`: a proposal of its waits again. */
export class Approved {
	issue = $state<Issue>();
	busy = $state(false);
	error = $state('');
	/** Not saved yet. */
	readonly waits = $derived(this.issue?.progress === 'approved');

	constructor(id: () => string, waits: () => boolean) {
		$effect(() => {
			if (waits() || this.issue?.sessionId !== id()) this.issue = undefined;
		});
	}

	show = async (issueId: string) => {
		this.issue = (await issues.getIssue({ id: issueId })).issue;
	};

	/** Keeps it in Anvil's work record. */
	save = async () => {
		if (!this.issue) return;
		this.busy = true;
		this.error = '';
		try {
			this.issue = (await issues.saveIssue({ id: this.issue.id })).issue ?? this.issue;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		} finally {
			this.busy = false;
		}
	};
}
