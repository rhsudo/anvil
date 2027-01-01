// An approved issue's properties and its Save, for IssueActions.svelte and the phone: its type, its lane (one of its
// repository's, or a new one), its priority and its milestone.
import { ConnectError } from '@connectrpc/connect';
import { issue as issues } from '#lib/api.ts';
import { NO_MILESTONE, PRIORITIES } from '#lib/board.ts';
import type { Issue, Lane, Milestone } from '../../client/anvil/v1/issue_pb.ts';

const capital = (s: string) => ({ value: s, label: s[0].toUpperCase() + s.slice(1) });
export const TYPES = ['bug', 'idea', 'correction', 'work'].map(capital);
export const PRIORITY_CHOICES = [{ value: '', label: 'No priority' }, ...PRIORITIES.map(capital)];

/** Create it as its component starts, once there is an issue. */
export class IssueProperties {
	busy = $state('');
	/** Saved from here: said once in place of the button. */
	saved = $state(false);
	error = $state('');
	/** New lane…: named inline, made, then the issue put in it. */
	naming = $state(false);
	name = $state('');
	#lanes = $state<Lane[]>([]);
	#milestones = $state<Milestone[]>([]);
	readonly #issue: () => Issue;
	readonly #onchange: (issue: Issue) => void;

	/** The lanes to pick from: none, the issue's own when it is no longer listed (archived), then the repository's. */
	readonly lanes = $derived.by(() => {
		const { laneId, lane } = this.#issue();
		return [
			{ value: '0', label: 'No lane' },
			...(laneId && !this.#lanes.some((l) => l.id === laneId) ? [{ value: String(laneId), label: lane }] : []),
			...this.#lanes.map((l) => ({ value: String(l.id), label: l.name }))
		];
	});
	/** The issue's own first when the list lacks it (not come yet, or completed): the picker never shows it as none. */
	readonly milestones = $derived.by(() => {
		const { milestoneId, milestone } = this.#issue();
		return [
			{ value: '0', label: NO_MILESTONE },
			...(milestoneId && !this.#milestones.some((m) => m.id === milestoneId) ? [{ value: String(milestoneId), label: milestone }] : []),
			...this.#milestones.map((m) => ({ value: String(m.id), label: m.name }))
		];
	});

	/** `onchange` takes the issue each action returns: the page's copy waits for the push otherwise, and a second pick made
	 * before it lands would send the stale lane. */
	constructor(issue: () => Issue, onchange: (issue: Issue) => void) {
		this.#issue = issue;
		this.#onchange = onchange;
		// The repository's lanes, read once per folder.
		$effect(() => {
			void issues
				.listLanes({ cwd: issue().cwd })
				.then((r) => (this.#lanes = r.lanes))
				.catch(() => (this.#lanes = []));
		});
		void issues.listMilestones({}).then(
			(r) => (this.#milestones = r.milestones.filter((m) => !m.completedMs)),
			() => {}
		);
	}

	setType = (type: string) => this.#act('Typing', () => issues.setIssueType({ id: this.#issue().id, type }));
	setLane = (lane: string) => this.#act('Setting', () => issues.setIssueLane({ id: this.#issue().id, laneId: BigInt(lane), priority: this.#issue().priority }));
	setPriority = (priority: string) => this.#act('Setting', () => issues.setIssueLane({ id: this.#issue().id, laneId: this.#issue().laneId, priority }));
	setMilestone = (milestone: string) => this.#act('Setting', () => issues.setIssueMilestone({ id: this.#issue().id, milestoneId: BigInt(milestone) }));
	async addLane() {
		const name = this.name.trim();
		if (!name) return false;
		const { id, cwd, priority } = this.#issue();
		return this.#act('Setting', async () => {
			const { lane } = await issues.createLane({ cwd, name });
			this.#lanes = [...this.#lanes, ...(lane ? [lane] : [])];
			this.naming = false;
			this.name = '';
			return issues.setIssueLane({ id, laneId: lane?.id ?? 0n, priority });
		});
	}
	save = async () => {
		this.saved = await this.#act('Saving', () => issues.saveIssue({ id: this.#issue().id }));
	};

	/** Whether Anvil took it. */
	async #act(what: 'Saving' | 'Typing' | 'Setting', call: () => Promise<{ issue?: Issue }>) {
		const { id } = this.#issue();
		this.busy = what;
		this.error = '';
		try {
			const r = await call();
			if (r.issue) this.#onchange(r.issue);
			return true;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
			// What a refused action left: show what is stored now.
			const now = await issues.getIssue({ id }).catch(() => undefined);
			if (now?.issue) this.#onchange(now.issue);
			return false;
		} finally {
			this.busy = '';
		}
	}
}
