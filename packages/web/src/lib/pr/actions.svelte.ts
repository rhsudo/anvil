// What can be done to a pull request, for both layouts: the actions that fit its state, the server's reason when one
// cannot run now, and the merge's form (the Overview's quick Merge has one of its own). Every action waits for the
// forge, then shows the PR as it is after.
import { ConnectError } from '@connectrpc/connect';
import { local, pr } from '#lib/api.ts';
import { comments } from '#lib/comments.svelte.ts';
import { fileViewed, type PrRef } from '#lib/review.svelte.ts';
import type { PrActions } from '../../client/anvil/v1/pr_pb.ts';
import type { PrView } from './state.svelte.ts';

type MergeKind = 'merge' | 'merge-anyway' | 'auto-merge';
/** The actions that open the merge's form. */
export const isMerge = (kind: string): kind is MergeKind => kind === 'merge' || kind === 'merge-anyway' || kind === 'auto-merge';

/** What a merge acts on. */
interface Merged {
	prRef: PrRef;
	/** What the PR allows now, once read. */
	actions?: PrActions;
	/** The head the reader looked at; Anvil refuses the merge when the PR has moved since. */
	headSha: string;
}

/** The merge confirmation: style, commit title and message, and whether the branch goes after. Left empty, the title and
 * message are Forgejo's own, or a Local PR's title and description. */
export class MergeForm {
	readonly #at: () => Merged;
	readonly #done: (a: PrActions, ref: PrRef) => void;
	/** Another PR's merge, still on its way, answers nothing here. */
	#turn = 0;
	open = $state(false);
	/** Merge now, when checks succeed, or past them. */
	kind = $state<MergeKind>('merge');
	/** Merge anyway: why, on a Local PR. */
	why = $state('');
	method = $state('merge');
	title = $state('');
	message = $state('');
	/** Edit commit message is unfolded (desktop). */
	editing = $state(false);
	deleteBranch = $state(false);
	busy = $state(false);
	error = $state('');

	readonly number = $derived.by(() => this.#at().prRef.index);
	readonly actions = $derived.by(() => this.#at().actions);
	/** What an empty title and message become. */
	readonly defaults = $derived.by(() =>
		this.#at().prRef.local
			? { title: "The pull request's title", message: "The pull request's description" }
			: { title: "Forgejo's default", message: "Forgejo's default" }
	);
	readonly deletesBranch = $derived.by(() => !this.actions?.unsupported.includes('delete-branch'));
	readonly methods = $derived.by(() => (this.actions?.methods ?? []).map((m) => ({ value: m.id, label: m.label })));
	/** The style writes a commit, so it takes a title and a message. */
	readonly titled = $derived.by(() => this.method !== 'rebase' && this.method !== 'fast-forward-only');

	readonly heading = $derived.by(() => WORDS[this.kind]);
	readonly confirm = $derived.by(() => (this.kind === 'merge' ? 'Confirm merge' : this.heading));
	readonly asksWhy = $derived.by(() => this.kind === 'merge-anyway' && !!this.actions?.mergeAnyway?.asksWhy);
	/** What Merge anyway skips; a Local merge starts no CI of the base branch's. */
	readonly skips = $derived.by(() => {
		const past = this.kind === 'merge-anyway' && this.actions?.mergeAnyway;
		if (!past) return '';
		return past.asksWhy ? past.skips : `${past.skips} If ${this.actions?.baseBranch} has CI of its own, it runs after the merge.`;
	});

	constructor(at: () => Merged, done: (a: PrActions, ref: PrRef) => void) {
		this.#at = at;
		this.#done = done;
	}

	/** Opens afresh: the repository's default style and branch choice, no message, no error. */
	start(kind: MergeKind = 'merge') {
		this.open = true;
		if (this.busy) return;
		this.kind = kind;
		this.method = this.actions?.methods[0]?.id ?? 'merge';
		this.deleteBranch = !!this.actions?.deleteBranchDefault;
		this.title = this.message = this.why = this.error = '';
		this.editing = false;
	}

	/** Another PR: forget the last one's. */
	reset() {
		this.#turn++;
		this.open = this.busy = false;
		this.error = '';
	}

	readonly submit = async () => {
		if (this.busy || (this.asksWhy && !this.why.trim())) return;
		const turn = this.#turn;
		const { prRef, headSha } = this.#at();
		const { method, title, message, deleteBranch } = this;
		this.busy = true;
		this.error = '';
		try {
			const r = await pr.runPrAction({ pr: prRef, kind: this.kind, headSha, method, title, message, deleteBranch, comment: this.why });
			if (turn !== this.#turn || !r.actions) return;
			this.open = false;
			this.#done(r.actions, prRef);
		} catch (err) {
			if (turn === this.#turn) this.error = ConnectError.from(err).rawMessage;
		} finally {
			if (turn === this.#turn) this.busy = false;
		}
	};
}

const WORDS: Record<string, string> = {
	merge: 'Merge',
	'merge-anyway': 'Merge anyway',
	'auto-merge': 'Merge when checks succeed',
	'cancel-auto-merge': 'Cancel auto-merge',
	'update-merge': 'Update branch by merge',
	'update-rebase': 'Update branch by rebase',
	'mark-ready': 'Mark ready for review',
	'convert-draft': 'Convert to draft',
	close: 'Close',
	reopen: 'Reopen',
	'delete-branch': 'Delete branch'
};

export class Actions {
	readonly #view: PrView;
	readonly merge: MergeForm;
	/** Close asks first, and takes a comment where the forge keeps one. */
	closing = $state(false);
	comment = $state('');
	/** Why the last action was refused. */
	error = $state('');

	readonly takesComment = $derived.by(() => !this.#view.people.actions?.unsupported.includes('closing-comment'));
	/** The actions that fit the PR's state and its forge, with the server's reason when one cannot run now; the rest are not
	 * shown at all. */
	readonly listed = $derived.by(() => {
		const a = this.#view.people.actions;
		if (!a) return [];
		const kinds =
			a.state !== 'open'
				? [...(a.state === 'closed' ? ['reopen'] : []), 'delete-branch']
				: [
						a.autoMergeScheduled ? 'cancel-auto-merge' : 'merge',
						...(a.mergeAnyway ? ['merge-anyway'] : []),
						...(a.blocked['auto-merge'] ? [] : ['auto-merge']),
						'update-merge',
						'update-rebase',
						a.draft ? 'mark-ready' : 'convert-draft',
						'close'
					];
		return kinds.filter((id) => !a.unsupported.includes(id)).map((id) => ({ id, label: WORDS[id], why: a.blocked[id] }));
	});
	/** Nothing can be done to this PR any more: a merged Local one. */
	readonly none = $derived.by(() => !!this.#view.people.actions && !this.listed.length);
	readonly viewed = $derived.by(() => this.#view.files.filter((f) => fileViewed(f.path, f.viewed)).length);
	/** The reader's comments not sent yet; undefined until they are read. */
	readonly unsent = $derived.by(() => comments.data?.drafts.length);

	constructor(view: PrView) {
		this.#view = view;
		this.merge = new MergeForm(
			() => ({ prRef: view.prRef, actions: view.people.actions, headSha: view.p?.headSha ?? '' }),
			(a, ref) => this.#done(a, ref)
		);
	}

	/** Another PR, or Retry: forget the last one's. */
	reset() {
		this.merge.reset();
		this.closing = false;
		this.comment = this.error = '';
	}

	#done(a: PrActions | undefined, ref: PrRef) {
		const people = this.#view.people;
		if (a) people.show(a, people.ask(ref));
		this.closing = false;
		this.comment = this.error = '';
		people.error = '';
		this.#view.reload();
	}

	/** Runs an action, or opens what it asks first: a merge's form, or Close's comment. */
	readonly act = async (kind: string) => {
		this.error = '';
		if (isMerge(kind)) this.merge.start(kind);
		else if (kind === 'close') this.closing = true;
		else await this.#run(kind);
	};
	readonly close = () => this.#run('close', this.comment);

	/** Pushes a merged Local PR's repository to `remote` again, then reads the PR: a push that fails again says why there. */
	readonly pushAgain = async (remote: string) => {
		const { prRef, people } = this.#view;
		if (people.busy || !prRef.local) return;
		people.busy = 'push';
		people.error = this.error = '';
		try {
			await local.pushRepo({ path: prRef.local.path, remotes: [remote] });
			const asked = people.ask(prRef);
			const { actions } = await pr.getPrActions({ pr: prRef });
			people.show(actions, asked);
		} catch (e) {
			if (prRef === this.#view.prRef) this.error = ConnectError.from(e).rawMessage;
		} finally {
			if (prRef === this.#view.prRef) people.busy = '';
		}
	};

	async #run(kind: string, comment = '') {
		const { prRef, people, p } = this.#view;
		if (people.busy) return;
		people.busy = kind;
		people.error = this.error = '';
		try {
			const r = await pr.runPrAction({ pr: prRef, kind, headSha: p?.headSha, comment });
			if (prRef === this.#view.prRef) this.#done(r.actions, prRef);
		} catch (e) {
			if (prRef === this.#view.prRef) this.error = ConnectError.from(e).rawMessage;
		} finally {
			if (prRef === this.#view.prRef) people.busy = '';
		}
	}
}
