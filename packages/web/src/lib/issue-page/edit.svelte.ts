// A saved issue's title and text while they are edited (EditIssue), for IssueEdit.svelte and the phone. The draft is its own
// copy, so a live update of the page doesn't replace it.
import { ConnectError } from '@connectrpc/connect';
import { issue as issues } from '#lib/api.ts';
import type { Issue } from '../../client/anvil/v1/issue_pb.ts';

export class IssueEditing {
	readonly #was: { id: string; title: string; body: string };
	title = $state('');
	body = $state('');
	busy = $state(false);
	error = $state('');
	readonly ready = $derived(!this.busy && !!this.title.trim());

	readonly changed = $derived.by(() => this.title !== this.#was.title || this.body !== this.#was.body);

	constructor({ id, title, body }: Issue) {
		this.#was = { id, title, body };
		this.title = title;
		this.body = body;
	}

	/** Whether Anvil has it. */
	async save() {
		if (!this.ready) return false;
		this.busy = true;
		this.error = '';
		const { id, title, body } = this.#was;
		try {
			// Only what the reader changed: the rest may have changed elsewhere since.
			await issues.editIssue({ id, title: this.title === title ? undefined : this.title, body: this.body === body ? undefined : this.body });
			return true;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
			return false;
		} finally {
			this.busy = false;
		}
	}
}
