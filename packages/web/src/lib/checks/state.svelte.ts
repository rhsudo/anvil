// The Checks tab, for both layouts: the head's jobs and commit statuses, attention first, superseded runs apart; the open
// check's steps and its log, stored by Anvil once the job completes; running a failed job again, asking an agent to fix it, and a Local PR's checks run,
// run again and stopped. The donor's Graph view, annotations and stacks are not ported (docs/parity.md).
import { ConnectError } from '@connectrpc/connect';
import { local, pr } from '#lib/api.ts';
import { assistant } from '#lib/mode.svelte.ts';
import type { PrRef } from '#lib/review.svelte.ts';
import { LocalRunState, type GetChecksResponse, type GetJobLogResponse, type PrCheck } from '../../client/anvil/v1/pr_pb.ts';

export interface ChecksOf {
	prRef: PrRef;
	/** A push lists the checks again. */
	updatedAt: string;
	/** The check in the URL (`?job=`); empty: the first listed, or on a phone the first that failed. */
	selected: string;
	/** The tab is showing: checks and logs follow the forge only while it is. */
	open: boolean;
	/** A phone: the list or one check, so the list reads only the log of the check that failed. */
	paged?: boolean;
	/** Told the tab's count ("5/6"), as the server words it. */
	ontally: (tally: string) => void;
}

/** Reads a server stream into `onmessage` until it is stopped; an error lands in `onerror`. */
function follow<T>(read: (signal: AbortSignal) => AsyncIterable<T>, onmessage: (m: T) => void, onerror: (e: string) => void) {
	const abort = new AbortController();
	void (async () => {
		try {
			for await (const m of read(abort.signal)) onmessage(m);
		} catch (e) {
			if (!abort.signal.aborted) onerror(ConnectError.from(e).rawMessage);
		}
	})();
	return () => abort.abort();
}

/** Create it as the tab's component starts: it follows the checks, and the open one's log. */
export class Checks {
	readonly #of: () => ChecksOf;
	readonly prRef = $derived.by(() => this.#of().prRef);
	readonly #updatedAt = $derived.by(() => this.#of().updatedAt);
	readonly #selected = $derived.by(() => this.#of().selected);
	readonly #open = $derived.by(() => this.#of().open);
	#attempt = $state(0);

	/** The checks, live: the server reads them again every 2 s while one runs, every 15 s otherwise. */
	now = $state<GetChecksResponse>();
	error = $state('');
	/** Run, Run again and Stop close the tab's streams while they are on their way: a browser allows six connections to Anvil,
	 * each stream holds one, and a page with Guide, Review and a live log would leave Stop waiting for a free one. */
	acting = $state(false);
	/** Why the last of them failed, and the check it was for; none for a local run. */
	failed = $state<{ id?: string; why: string }>();

	/** A local review (Local changes): the folder's working tree, number 0. Its run's state comes from the server. */
	readonly folder = $derived.by(() => this.prRef.index === 0 && !!this.prRef.local);
	readonly #runState = $derived.by(() => this.now?.runState ?? LocalRunState.UNSPECIFIED);
	/** A local run is queued (no job yet) or running. */
	readonly live = $derived.by(() => !!this.now && (this.now.running > 0 || this.#runState === LocalRunState.QUEUED || this.#runState === LocalRunState.RUNNING));
	readonly runLine = $derived.by(
		() =>
			(
				({
					[LocalRunState.QUEUED]: 'Queued: it starts when the run ahead of it ends.',
					[LocalRunState.STOPPED]: 'Stopped: this run was stopped before it finished.',
					[LocalRunState.INTERRUPTED]: `Interrupted: Anvil stopped${this.folder ? '' : ', or the pull request closed,'} while this run was queued or running.`,
					[LocalRunState.NO_JOBS]: 'No jobs: the workflows have none for this event.'
				}) as Partial<Record<LocalRunState, string>>
			)[this.#runState]
	);
	/** What the list says when it has none. */
	readonly none = $derived.by(() =>
		this.folder && !this.now?.headSha
			? "No checks have run on these files yet. Run checks runs the repository's workflows on the working tree."
			: this.folder
				? 'No checks reported for these files.'
				: 'No checks reported for this commit.'
	);

	// No filters: the server lists failing checks first, then running ones (crates/core/src/pr/checks.rs).
	readonly listed = $derived.by(() => this.now?.checks ?? []);
	readonly superseded = $derived.by(() => this.now?.superseded ?? []);
	supersededOpen = $state(false);
	/** The check that failed, whose log a phone's list shows first: one that failed before one that was cancelled. */
	readonly failure = $derived.by(() => {
		const wrong = this.listed.filter((c) => c.group === 'attention');
		return wrong.find((c) => c.label !== 'Cancelled') ?? wrong[0];
	});
	/** The open check. */
	readonly check = $derived.by(() =>
		this.#selected ? [...this.listed, ...this.superseded].find((c) => c.id === this.#selected) : this.#of().paged ? this.failure : this.listed[0]
	);

	/** The open check's log, live: each step's text as it grows, until the job completes and Anvil stores it. */
	log = $state<GetJobLogResponse>();
	stepLogs = $state<Record<number, string>>({});
	logError = $state('');
	readonly #logKey = $derived.by(() => (this.#open && !this.acting && this.check?.kind === 'actions' ? `${this.check.jobId}:${this.check.attempt}` : ''));

	#clock = $state(Date.now());

	constructor(of: () => ChecksOf) {
		this.#of = of;
		$effect(() => this.#list());
		$effect(() => this.#log());
		$effect(() => {
			if (this.superseded.some((c) => c.id === this.#selected)) this.supersededOpen = true;
		});
		// A running check's duration ticks each second.
		$effect(() => {
			if (!this.#open || !this.now?.running) return;
			const timer = setInterval(() => (this.#clock = Date.now()), 1000);
			return () => clearInterval(timer);
		});
	}

	#list() {
		const ref = this.prRef;
		void [this.#updatedAt, this.#attempt];
		if (!this.#open || this.acting) return;
		this.error = '';
		return follow(
			(signal) => pr.watchChecks({ pr: ref }, { signal }),
			(r) => {
				this.now = r.checks;
				this.#of().ontally(r.checks?.tally ?? '');
			},
			(e) => (this.error = e)
		);
	}

	#log() {
		const [ref, key] = [this.prRef, this.#logKey];
		void this.#attempt;
		this.log = undefined;
		this.stepLogs = {};
		this.logError = '';
		if (!key) return;
		const [jobId, attempt] = key.split(':');
		return follow(
			(signal) => pr.watchJobLog({ pr: ref, jobId: BigInt(jobId), attempt: Number(attempt) }, { signal }),
			(r) => {
				this.log = r.log;
				for (const step of r.log?.steps ?? []) this.stepLogs[step.number] = step.text;
			},
			(e) => (this.logError = e)
		);
	}

	readonly retry = () => void this.#attempt++;

	async #act(what: () => Promise<string | undefined>, id?: string) {
		if (this.acting) return;
		this.acting = true;
		this.failed = undefined;
		try {
			const why = await what();
			if (why) this.failed = { id, why };
		} catch (e) {
			this.failed = { id, why: ConnectError.from(e).rawMessage };
		} finally {
			this.acting = false;
		}
	}

	/** A failed Forgejo job again, and the jobs that depend on it. */
	readonly again = (c: PrCheck) =>
		this.#act(async () => {
			await pr.rerunCheck({ pr: this.prRef, jobId: c.jobId });
			return undefined;
		}, c.id);

	/** Agents can be asked, and the ones asked are shown: Assistant mode only. */
	readonly agents = $derived.by(assistant);
	/** Has an agent fix a failed check; the list then names its session. */
	readonly askFix = (c: PrCheck) =>
		this.#act(async () => {
			await pr.askFix({ pr: this.prRef, checkId: c.id });
			return undefined;
		}, c.id);

	// A Local PR's checks are Anvil's own runs (act in containers): the reader runs them again, or stops them.
	readonly #at = $derived.by(() => ({ path: this.prRef.local?.path ?? '', number: this.prRef.index }));
	readonly run = () =>
		this.#act(async () => {
			const r = await local.runLocalChecks(this.#at);
			return r.ran ? undefined : `${this.folder ? 'These files have' : 'This head has'} no workflow files (.forgejo/workflows or .github/workflows): there is nothing to run.`;
		});
	readonly stop = () =>
		this.#act(async () => {
			await local.stopLocalChecks(this.#at);
			return undefined;
		});

	/** How long a check or a step took, or has run until now. */
	readonly took = ({ group, startedAt, duration }: Pick<PrCheck, 'group' | 'startedAt' | 'duration'>) => {
		const start = Date.parse(startedAt);
		if (group !== 'running' || Number.isNaN(start)) return duration;
		const s = Math.max(0, Math.round((this.#clock - start) / 1000));
		const [h, m] = [Math.floor(s / 3600), Math.floor((s % 3600) / 60)];
		return h ? `${h}h ${m}m` : m ? `${m}m ${s % 60}s` : `${s}s`;
	};
}

/** A check's workflow, run and state, in one line. */
export const about = (c: PrCheck) =>
	[c.workflow, ...(c.runTitle ? [c.runTitle, `run #${c.runNumber}`] : []), c.label, ...(c.attempt > 1 ? [`attempt ${c.attempt}`] : [])].join(' · ');
