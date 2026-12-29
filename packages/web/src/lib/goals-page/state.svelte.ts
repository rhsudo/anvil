// The Goals page: every goal under Active (being set up or built, until its PR merges), Finished (done or ended) and
// Cancelled (its setup cancelled), each with its count, a search over titles and issue keys, newest first. Both layouts draw it.
import { ConnectError } from '@connectrpc/connect';
import { goal as goals, issue as issues } from '#lib/api.ts';
import type { Goal } from '../../client/anvil/v1/goal_pb.ts';

const TABS = [
	{ id: 'active', label: 'Active', holds: ['setup', 'ready'], none: 'No goal under way' },
	{ id: 'finished', label: 'Finished', holds: ['done', 'ended'], none: 'None finished yet' },
	{ id: 'cancelled', label: 'Cancelled', holds: ['setup_cancelled'], none: 'None cancelled' }
];

export class GoalsPage {
	#list = $state<Goal[]>([]);
	/** Each issue's Anvil key, by id. */
	keys = $state<Record<string, string>>({});
	loaded = $state(false);
	error = $state('');
	query = $state('');
	tab = $state('active');
	readonly now = Date.now();

	readonly tabs = $derived(TABS.map((t) => ({ ...t, count: this.#in(t.id).length })));
	readonly shown = $derived(this.#in(this.tab));
	/** Why the list is empty. */
	readonly empty = $derived(
		this.query
			? { title: 'No match', text: `No goal matches “${this.query}”.` }
			: { title: TABS.find((t) => t.id === this.tab)?.none ?? '', text: 'A goal is set up from an issue: open one from Issues and choose Set up goal.' }
	);

	constructor() {
		$effect(() => {
			Promise.all([goals.listGoals({}), issues.listIssues({})])
				.then(([g, i]) => {
					this.#list = g.goals;
					this.keys = Object.fromEntries(i.issues.map((x) => [x.id, x.key]));
					this.loaded = true;
				})
				.catch((e: unknown) => (this.error = ConnectError.from(e).rawMessage));
		});
	}

	#in(tab: string) {
		const holds = TABS.find((t) => t.id === tab)?.holds ?? [];
		const q = this.query.trim().toLowerCase();
		const matches = (g: Goal) => !q || [g.title, g.issueTitle, this.keys[g.issueId] ?? ''].some((t) => t.toLowerCase().includes(q));
		return this.#list.filter((g) => holds.includes(g.progress) && matches(g)).sort((a, b) => Number(b.updatedMs - a.updatedMs));
	}
}
