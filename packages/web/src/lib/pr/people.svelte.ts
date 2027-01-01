// What blocks a pull request's merge, and its people, for both layouts: readiness as the server words it, the reviewers
// with their verdicts, assignees, labels and milestone, and the picker that changes each. Every change waits for the
// forge, then shows the PR as it is after.
import { ConnectError } from '@connectrpc/connect';
import type { InspectorField, Tone } from '@anvil/design-system';
import { pr } from '#lib/api.ts';
import type { PrRef } from '#lib/review.svelte.ts';
import type { GetPrCandidatesResponse, PrActions } from '../../client/anvil/v1/pr_pb.ts';
import type { PrView } from './state.svelte.ts';

/** The server's readiness words to the design system's tones. */
const TONES: Record<string, Tone> = { success: 'ok', danger: 'danger', warning: 'warn', info: 'info', muted: 'draft' };
const VERDICTS = ['approved', 'changes-requested', 'commented', 'dismissed', 'pending'] as const;

/** One thing a picker offers. */
export interface Choice {
	id: string;
	text: string;
	on: boolean;
	color?: string;
}

export class People {
	readonly #view: PrView;
	actions = $state<PrActions>();
	/** The actions' answers, counted: a read as it is sent, a change's own as it arrives; and the newest one shown. */
	#asked = 0;
	#shown = 0;
	error = $state('');
	/** What is being changed: a field, or an action. */
	busy = $state('');
	/** The field whose picker is open; the candidates are read when the first opens. */
	picking = $state<InspectorField | ''>('');
	candidates = $state<GetPrCandidatesResponse>();
	/** Why the candidates could not be read; the open picker says it. */
	candidatesError = $state('');
	filter = $state('');

	readonly readiness = $derived.by(
		() => this.actions && { label: this.actions.readinessLabel, tone: TONES[this.actions.readinessTone] ?? 'draft', details: this.actions.readinessDetails }
	);
	readonly reviewers = $derived.by(() => (this.actions?.reviewers ?? []).map((r) => ({ login: r.login, verdict: VERDICTS.find((v) => v === r.verdict) ?? 'pending' })));
	/** What the open picker lists, under its filter; a milestone is one choice (`milestones`). */
	readonly choices = $derived.by((): Choice[] => {
		const [a, c, field] = [this.actions, this.candidates, this.picking];
		if (!a || !c) return [];
		const wanted = this.filter.trim().toLowerCase();
		const all: Choice[] =
			field === 'reviewers'
				? c.reviewers.map((l) => ({ id: l, text: l, on: a.reviewers.some((r) => r.login === l && r.verdict === 'pending') }))
				: field === 'assignees'
					? c.assignees.map((l) => ({ id: l, text: l, on: a.assignees.includes(l) }))
					: field === 'labels'
						? c.labels.map((l) => ({ id: String(l.id), text: l.name, color: l.color, on: a.labels.some((x) => x.id === l.id) }))
						: [];
		return all.filter((i) => i.text.toLowerCase().includes(wanted));
	});
	readonly milestones = $derived.by(() => [{ value: '0', label: 'None' }, ...(this.candidates?.milestones ?? []).map((m) => ({ value: String(m.id), label: m.title }))]);

	constructor(view: PrView) {
		this.#view = view;
		$effect(() => {
			const ref = view.prRef;
			void view.updatedAt;
			if (!view.loaded) return;
			let current = true;
			const asked = this.ask(ref);
			pr.getPrActions({ pr: ref })
				.then((r) => current && this.show(r.actions, asked))
				.catch((e) => current && (this.error = ConnectError.from(e).rawMessage));
			return () => (current = false);
		});
	}

	/** Another PR, or Retry: forget the last one's. */
	reset() {
		this.actions = undefined;
		this.candidates = undefined;
		this.picking = '';
		this.error = this.busy = this.candidatesError = this.filter = '';
	}

	/** An answer's PR and its turn, for `show`: taken as a read is sent, or as a change's own answer arrives, which is newer
	 * than any read sent before it. */
	ask(ref: PrRef) {
		return { ref, turn: ++this.#asked };
	}

	/** Shows the actions, unless they are another PR's, or were read before the ones shown (a merge's, say): those would put
	 * the old state back. */
	show(a: PrActions | undefined, { ref, turn }: { ref: PrRef; turn: number }) {
		if (ref !== this.#view.prRef || turn < this.#shown) return false;
		this.#shown = turn;
		this.actions = a;
		return true;
	}

	/** Re-reads the actions; a state Forgejo changed on its own (an auto-merge ran) reloads the page too. */
	async #refresh(ref: PrRef) {
		const asked = this.ask(ref);
		try {
			const a = (await pr.getPrActions({ pr: ref })).actions;
			if (!a) return;
			const moved = a.state !== this.actions?.state || a.headSha !== this.actions?.headSha;
			if (this.show(a, asked) && moved) this.#view.reload();
		} catch {
			// The next change tries again; the last answer stays.
		}
	}

	readonly #open = $derived.by(() => this.actions?.state === 'open');
	/** While the PR is open, its checks are followed (the Checks tab's stream: every 2 s while one runs, else 15 s); when
	 * their tally or the head changes, readiness is read again. For the `$effect` of what shows it: it answers how to stop. */
	follow(): (() => void) | undefined {
		const ref = this.#view.prRef;
		if (!this.#open) return;
		const abort = new AbortController();
		let last = '';
		void (async () => {
			try {
				for await (const m of pr.watchChecks({ pr: ref }, { signal: abort.signal })) {
					// The first answer counts too: the checks may have finished between the actions' read and it.
					const key = `${m.checks?.headSha}|${m.checks?.summary}`;
					// A scheduled merge runs a moment after the checks pass: keep reading until it has.
					if (key !== last || this.actions?.autoMergeScheduled) void this.#refresh(ref);
					last = key;
				}
			} catch {
				// Stopped (left the page, or Forgejo failed): the last answer stays.
			}
		})();
		return () => abort.abort();
	}

	/** Opens a field's picker, or closes it when it is the open one. */
	readonly pick = async (field: InspectorField | '') => {
		this.picking = this.picking === field ? '' : field;
		this.filter = '';
		if (!this.picking || this.candidates) return;
		const ref = this.#view.prRef;
		this.candidatesError = '';
		try {
			const c = await pr.getPrCandidates({ pr: ref });
			if (ref === this.#view.prRef) this.candidates = c;
		} catch (e) {
			if (ref === this.#view.prRef) this.candidatesError = ConnectError.from(e).rawMessage;
		}
	};

	/** Adds a choice of the open picker, or takes it away. */
	readonly toggle = (c: Choice) => this.#edit(this.picking, c.on ? [] : [c.id], c.on ? [c.id] : []);
	readonly setMilestone = (id: string) => this.#edit('milestone', [], [], BigInt(id));

	async #edit(field: string, add: string[], remove: string[], milestoneId = 0n) {
		const ref = this.#view.prRef;
		this.busy = field;
		this.error = this.#view.actions.error = '';
		try {
			const r = await pr.editPrPeople({ pr: ref, field, add, remove, milestoneId });
			if (ref !== this.#view.prRef) return;
			if (r.actions) this.show(r.actions, this.ask(ref));
			this.#view.reload();
		} catch (e) {
			if (ref === this.#view.prRef) this.error = ConnectError.from(e).rawMessage;
		} finally {
			if (ref === this.#view.prRef) this.busy = '';
		}
	}
}
