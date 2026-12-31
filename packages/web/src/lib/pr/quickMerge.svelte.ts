// The Overview's quick Merge on a Ready row (donor OverviewPage.tsx), for both layouts: reads what the PR allows now, then
// the same form as the PR's own page. The row leaves the lane when the queue next syncs.
import { ConnectError } from '@connectrpc/connect';
import { pr } from '#lib/api.ts';
import { prParams } from '#lib/links.ts';
import { localPr } from '#lib/prLinks.ts';
import type { PrActions } from '../../client/anvil/v1/pr_pb.ts';
import type { PullRequest } from '../../client/anvil/v1/queue_pb.ts';
import { MergeForm } from './actions.svelte.ts';

export class QuickMerge {
	readonly #member: () => PullRequest;
	#actions = $state<PrActions>();
	readonly #ref = $derived.by(() => {
		const m = this.#member();
		const local = localPr(m.url);
		if (local) return { owner: '', repo: '', index: m.number, local: { path: local.path, mode: '', base: '' } };
		const p = prParams(m.repo, m.number);
		return { owner: p.owner, repo: p.repo, index: m.number };
	});
	/** Why it cannot merge now: the forge's reason, or the read that failed. */
	note = $state('');
	noting = $state(false);
	/** What the PR allows is being read. */
	reading = $state(false);
	readonly form = new MergeForm(
		() => ({ prRef: this.#ref, actions: this.#actions, headSha: this.#member().headSha }),
		(a) => (this.#actions = a)
	);

	constructor(member: () => PullRequest) {
		this.#member = member;
	}

	start = async () => {
		if (this.reading) return;
		this.reading = true;
		this.note = '';
		try {
			this.#actions = (await pr.getPrActions({ pr: this.#ref })).actions;
			this.note = this.#actions?.blocked.merge ?? '';
		} catch (e) {
			this.note = ConnectError.from(e).rawMessage;
		}
		this.reading = false;
		if (this.note) this.noting = true;
		else this.form.start();
	};
}
