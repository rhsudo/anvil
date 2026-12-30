// The Guide tab, for both layouts: the PR read as ordered sections, written by pi (plannotator's guided review, with the
// donor's noise reduction, file filters and styles). The setup before the first guide, the run and its Cancel, each
// section's Reviewed tick, and its pictures. How sections and files fold is the desktop's own (GuideTab.svelte).
import { ConnectError } from '@connectrpc/connect';
import { untrack } from 'svelte';
import { guide } from '#lib/api.ts';
import { same } from '#lib/comments.svelte.ts';
import { dateTime, mmss } from '#lib/duration.ts';
import { startRequest } from '#lib/optimistic.ts';
import { guideMark, type GuideMark } from '#lib/pr/marks.ts';
import type { PrRef } from '#lib/review.svelte.ts';
import { first, follow } from '#lib/stream.ts';
import type { GetSetupResponse, GuideOptions, WatchGuideResponse } from '../../client/anvil/v1/guide_pb.ts';
import type { PrFile } from '../../client/anvil/v1/pr_pb.ts';

export const STYLES = [
	{ id: 'concise', label: 'Concise' },
	{ id: 'in-depth', label: 'In depth' },
	{ id: 'educational', label: 'Educational' },
	{ id: 'custom', label: 'Custom' }
];
/** What each style asks of pi, in brief (the prompt's words are in crates/core/src/ai/guide_options.rs). */
export const STYLE_HELP: Record<string, string> = {
	concise: 'The main behaviour changes, why they matter, and the essential code. Only the sections needed; no background or incidental detail.',
	'in-depth': 'Everything that matters: interactions, edge cases, failure paths and tradeoffs, a section per mechanism.',
	educational: 'For a reader new to this area: the concepts and the reasoning behind the code, with examples tied to it.',
	custom: 'Your own instructions decide which sections it writes and how deep it goes.'
};

/** A count of tokens, in words. */
export const tokens = (n: bigint) => (n >= 1000n ? `${n / 1000n}k` : String(n));
/** The head with its hashes shortened to 7: a commit id, or a local review's "worktree@<state>". */
export const head = (sha: string) => sha.replace(/[0-9a-f]{8,}/g, (h) => h.slice(0, 7));

export interface GuideOf {
	prRef: PrRef;
	files: PrFile[];
	/** Its state is followed: on the desktop for as long as the page is, on a phone while its tab shows. */
	follow: boolean;
}

/** Create it as the page starts: what is set up outlives a change of tab and of layout. */
export class Guide {
	readonly #of: () => GuideOf;
	readonly prRef = $derived.by(() => this.#of().prRef);
	readonly #follow = $derived.by(() => this.#of().follow);
	readonly files = $derived.by(() => this.#of().files);
	readonly fileOf = (path: string) => this.files.find((f) => f.path === path);

	/** The state as the server last sent it. */
	now = $state<WatchGuideResponse>();
	error = $state('');
	setup = $state<GetSetupResponse>();
	setupError = $state('');
	options = $state<GuideOptions>();
	/** The extensions left out, as they are typed. */
	extensions = $state('');
	/** The setup form over a written guide (Regenerate). */
	editing = $state(false);
	actionError = $state('');
	redrawing = $state(false);
	/** Reviewed ticks on their way: section → the state shown meanwhile, or why it failed. */
	#ticks = $state<Record<number, { reviewed: boolean; error: string }>>({});
	#clock = $state(Date.now());
	/** How far a phone's guide was scrolled when something in it opened. */
	place = 0;
	/** The section a file was opened from on a phone, and how far it was scrolled. */
	left?: { section: number; top: number };
	#last?: PrRef;
	/** Counts `retry`. */
	tries = $state(0);

	readonly current = $derived.by(() => this.now?.guide);
	readonly writing = $derived.by(() => (this.now?.state.case === 'writing' ? this.now.state.value : undefined));
	/** For the tab: a dot while the guide writes or once it is written; none while the reader sets up a new one. */
	readonly mark: GuideMark = $derived.by(() => (!this.writing && this.editing ? {} : guideMark(this.now)));
	readonly showSetup = $derived.by(() => !!this.now && !this.writing && (this.editing || !this.current));
	readonly elapsed = $derived.by(() => mmss(this.#clock - Number(this.writing?.startedMs ?? 0)));
	readonly written = $derived.by(() => (this.current ? dateTime(this.current.writtenMs) : ''));

	readonly chosen = $derived.by(() => this.setup?.models.find((m) => m.model?.id === this.options?.model));
	readonly models = $derived.by(() =>
		(this.setup?.models ?? []).map((m) => ({
			value: m.model?.id ?? '',
			label: `${m.model?.name ?? ''}${m.model?.contextWindow ? ` · ${tokens(m.model.contextWindow)}` : ''}${m.tooLarge ? ' · too small' : ''}`,
			disabled: !!m.tooLarge
		}))
	);
	readonly levels = $derived.by(() => this.chosen?.model?.thinking ?? []);

	readonly reviewedCount = $derived.by(() => this.current?.sections.filter((_, i) => this.reviewed(i)).length ?? 0);
	/** Pictures (G8): how many the guide planned, and the sections still drawing, in the order the server draws them. */
	readonly planned = $derived.by(() => this.current?.sections.filter((s) => s.picture).length ?? 0);
	readonly drawing = $derived.by(() => this.current?.sections.flatMap((s, i) => (s.picture?.state.case === 'drawing' ? [i] : [])) ?? []);
	/** Pictures whose drawing stopped before it finished (Anvil stopped, Cancel): Draw again draws them. */
	readonly stopped = $derived.by(() => this.current?.sections.filter((s) => s.picture?.stopped).length ?? 0);

	constructor(of: () => GuideOf) {
		this.#of = of;
		// First, so nothing of another PR's is kept by what follows. The same review read again (Refresh) keeps its guide.
		$effect(() => {
			const ref = this.prRef;
			untrack(() => {
				this.setup = this.options = undefined;
				this.extensions = '';
				if (same(ref, this.#last)) return;
				this.#last = ref;
				this.now = undefined;
				this.error = this.actionError = '';
				this.editing = this.redrawing = false;
				this.#ticks = {};
				this.place = 0;
				this.left = undefined;
			});
		});
		$effect(() => {
			const ref = this.prRef;
			void this.tries;
			if (!this.#follow) return;
			this.error = '';
			return follow(
				(signal) => guide.watchGuide({ pr: ref }, { signal }),
				(s) => (this.now = s),
				(e) => (this.error = e)
			);
		});
		// The setup, read when it shows.
		$effect(() => {
			const ref = this.prRef;
			void this.tries;
			if (!this.#follow || !this.showSetup || this.setup) return;
			this.setupError = '';
			guide.getSetup({ pr: ref }).then(
				(s) => {
					if (ref !== this.prRef) return;
					this.setup = s;
					this.options = s.options;
					this.extensions = s.options?.hiddenExtensions.join(' ') ?? '';
				},
				(e) => ref === this.prRef && (this.setupError = ConnectError.from(e).rawMessage)
			);
		});
		$effect(() => {
			if (!this.writing) return;
			const t = setInterval(() => (this.#clock = Date.now()), 1000);
			return () => clearInterval(t);
		});
	}

	/** Follows its state again, and reads the setup again, after either failed. */
	readonly retry = () => void this.tries++;
	/** The reader is back: a phone that slept lost its stream. */
	readonly back = () => void ((this.error || this.setupError) && this.retry());

	/** Its state read once, for the tab's mark while another tab shows. One that can't be read keeps what it showed. */
	peek() {
		const ref = this.prRef;
		if (this.#follow) return;
		first((signal) => guide.watchGuide({ pr: ref }, { signal }))
			.then((s) => ref === this.prRef && !this.#follow && (this.now = s))
			.catch(() => {});
	}

	async #act(what: () => Promise<unknown>) {
		this.actionError = '';
		const ref = this.prRef;
		try {
			await what();
			return ref === this.prRef;
		} catch (e) {
			if (ref === this.prRef) this.actionError = ConnectError.from(e).rawMessage;
			return false;
		}
	}

	readonly generate = async () => {
		const { options: o, levels } = this;
		if (!o) return;
		const options = { ...o, hiddenExtensions: this.extensions.split(/[\s,]+/).filter(Boolean), thinking: levels.includes(o.thinking) ? o.thinking : (levels[0] ?? '') };
		if (!(await this.#act(() => guide.generate({ pr: this.prRef, options })))) return;
		this.editing = false;
		this.setup = undefined;
	};
	/** Sets up a new guide, from what the last one was given. */
	readonly regenerate = () => {
		this.setup = undefined;
		this.editing = true;
	};
	/** Stops the guide being written, or its pictures being drawn. */
	readonly cancel = () => this.#act(() => guide.cancel({ pr: this.prRef }));
	readonly drawAgain = async () => {
		this.redrawing = true;
		await this.#act(() => guide.drawPictures({ pr: this.prRef }));
		this.redrawing = false;
	};

	readonly reviewed = (i: number) => this.#ticks[i]?.reviewed ?? this.current?.sections[i]?.reviewed ?? false;
	/** A tick is on its way. */
	readonly ticking = (i: number) => !!this.#ticks[i] && !this.#ticks[i].error;
	/** Why a section's tick was not saved. */
	readonly tickError = (i: number) => this.#ticks[i]?.error ?? '';
	/** The ticks that were not saved. */
	readonly failed = $derived.by(() =>
		Object.entries(this.#ticks).flatMap(([i, t]) => (t.error ? [{ section: Number(i), title: this.current?.sections[Number(i)]?.title ?? '', error: t.error }] : []))
	);
	/** The next section not reviewed after this one, from the first again after the last; none when the others are. */
	readonly unread = (from: number) => {
		const n = this.current?.sections.length ?? 0;
		for (let i = 1; i < n; i++) if (!this.reviewed((from + i) % n)) return (from + i) % n;
		return undefined;
	};
	readonly toggle = (i: number) => {
		const [ref, next] = [this.prRef, !this.reviewed(i)];
		this.#ticks[i] = { reviewed: next, error: '' };
		startRequest(
			() => guide.setReviewed({ pr: ref, section: i, reviewed: next }),
			(s, error) => s === 'failed' && (this.#ticks[i] = { reviewed: next, error }),
			() => delete this.#ticks[i]
		);
	};
}
