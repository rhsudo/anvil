// The Checks tab, for both layouts: the head's jobs and commit statuses, attention first, superseded runs apart; the open
// check's steps and its log, stored by Anvil once the job completes; running a failed job again, asking an agent to fix it, and a Local PR's checks run,
// run again and stopped, with the repository's saved commands. The donor's Graph view, annotations and stacks are not ported (docs/parity.md).
import { ConnectError } from '@connectrpc/connect';
import { local, pr } from '#lib/api.ts';
import { assistant } from '#lib/mode.svelte.ts';
import type { PrRef } from '#lib/review.svelte.ts';
import { follow } from '#lib/stream.ts';
import { LocalChecksSource, LocalRunState, type CheckCommand, type GetChecksResponse, type GetJobLogResponse, type PrCheck } from '../../client/anvil/v1/pr_pb.ts';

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

/** What no workflow files and no saved commands means, on the tab and as Run checks' answer. */
const NO_CHECKS = 'No checks are set up';
/** `failed`'s id for a save of the commands. */
const COMMANDS = 'commands';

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
	/** Run, Run again and Stop close the tab's streams while they are on their way, and follow
	 * them afresh after. */
	acting = $state(false);
	/** Why the last of them failed, and the check it was for, or COMMANDS; none for a local run. */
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
		this.now?.source === LocalChecksSource.NOTHING
			? '' // `setup` says it.
			: this.folder && !this.now?.headSha
				? `No checks have run on these files yet. Run checks runs the repository's ${this.now?.source === LocalChecksSource.COMMANDS ? 'commands' : 'workflows'} on the working tree.`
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
		// What was typed is for one repository: it never follows the tab to another.
		$effect(() => {
			void this.#path;
			this.form = undefined;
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
	readonly #path = $derived.by(() => this.prRef.local?.path ?? '');
	readonly #at = $derived.by(() => ({ path: this.#path, number: this.prRef.index }));
	readonly run = () =>
		this.#act(async () => {
			const r = await local.runLocalChecks(this.#at);
			return r.ran ? undefined : `${NO_CHECKS}: there is nothing to run.`;
		});
	readonly stop = () =>
		this.#act(async () => {
			await local.stopLocalChecks(this.#at);
			return undefined;
		});

	// The repository's saved commands, which run where it has no workflow files. Each save sends the whole list.
	readonly commands = $derived.by(() => this.now?.commands ?? []);
	/** What the commands are for here, and what else there is to set up; none on a forge's pull request. */
	readonly setup = $derived.by(
		() =>
			(
				({
					[LocalChecksSource.WORKFLOWS]: {
						title: 'Commands',
						lines: ["Not used here: the repository's CI files (.forgejo/workflows or .github/workflows) run instead."]
					},
					[LocalChecksSource.COMMANDS]: { title: 'Commands', lines: ['They run in order in one container, and stop at the first that fails. Anvil keeps them, not the repository.'] },
					[LocalChecksSource.NOTHING]: {
						title: NO_CHECKS,
						lines: [
							'Recommended: add CI files in .forgejo/workflows or .github/workflows. They are committed with the code.',
							'Or add a command, like just test. Anvil keeps it and runs it in a container.',
							'Commands that need more than git, make, just, Node and Python: add a .forgejo/Dockerfile or .github/Dockerfile.'
						]
					}
				}) as Partial<Record<LocalChecksSource, { title: string; lines: string[] }>>
			)[this.now?.source ?? LocalChecksSource.UNSPECIFIED]
	);
	/** The command being added, or edited (`of`, its saved name), and the list it was opened on. */
	form = $state<{ of?: string; was?: CheckCommand[]; name: string; command: string }>();
	/** Why the last save of the commands was refused. */
	readonly refused = $derived.by(() => (this.failed?.id === COMMANDS ? this.failed.why : ''));
	/** The form is for a command that isn't in the list: a new one, or one removed somewhere else meanwhile. */
	readonly adding = $derived.by(() => !!this.form && !this.commands.some((c) => c.name === this.form?.of));

	readonly openForm = (c?: CheckCommand) => {
		if (this.refused) this.failed = undefined;
		this.form = { of: c?.name, was: this.commands, name: c?.name ?? '', command: c?.command ?? '' };
	};
	readonly closeForm = () => {
		if (this.refused) this.failed = undefined;
		this.form = undefined;
	};

	#save(was: CheckCommand[], commands: Pick<CheckCommand, 'name' | 'command'>[]) {
		return this.#act(async () => {
			await local.saveCheckCommands({ path: this.#path, was, commands });
			// Until the list is read again, so the next change starts from what was saved.
			if (this.now) this.now.commands = commands as CheckCommand[];
			// An open form goes on that list too: moving the command being edited doesn't refuse its save.
			if (this.form) this.form.was = undefined;
			return undefined;
		}, COMMANDS);
	}
	readonly saveForm = async () => {
		const form = this.form;
		if (!form) return;
		const { of, was = this.commands } = form;
		const typed = { name: form.name.trim(), command: form.command };
		await this.#save(was, was.some((c) => c.name === of) ? was.map((c) => (c.name === of ? typed : c)) : [...was, typed]);
		// Refused, it stays as typed, and the next save goes on the list that shows then.
		if (this.refused) form.was = undefined;
		else this.form = undefined;
	};
	readonly remove = async (c: CheckCommand) => {
		await this.#save(this.commands, this.commands.filter((o) => o.name !== c.name));
		if (!this.refused && this.form?.of === c.name) this.form = undefined;
	};
	/** Up (-1) or down (1) by one. */
	readonly move = (at: number, by: -1 | 1) => {
		const to = [...this.commands];
		to.splice(at + by, 0, ...to.splice(at, 1));
		return this.#save(this.commands, to);
	};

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
