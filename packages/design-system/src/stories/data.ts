// Sample data for the gallery. It mirrors the prototype's screens: Anvil's real recent pull requests in states that
// exercise every lane. The gallery owns this state; the components only render what they are given.
import type {
	FilterChipData,
	LaneData,
	OverviewRowData,
	PaletteResultData,
	PullRequestData,
	ShortcutData,
	Tone
} from '../types.ts';

const checks = (passed: number, total: number, failed = 0, running = false) => ({ passed, total, failed, running });

export const prs: PullRequestData[] = [
	{
		number: 66,
		title: 'Tauri 3: the app',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'authored',
		state: 'open',
		checks: checks(0, 1, 0, true),
		review: { label: 'Not reviewed', tone: 'muted' },
		add: 3602,
		del: 511,
		files: 52,
		commits: 1,
		age: '1 m',
		ageMinutes: 1,
		unread: 'new commits since you read this',
		lane: 'waiting',
		head: '5570257',
		base: 'main',
		briefing: { status: 'none' }
	},
	{
		number: 60,
		title: 'Group sessions 3a: groups run in their own worktree',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'authored',
		state: 'open',
		checks: checks(6, 6),
		review: { label: 'Approved', tone: 'ok' },
		add: 1184,
		del: 209,
		files: 21,
		commits: 4,
		age: '27 m',
		ageMinutes: 27,
		starred: true,
		labels: ['area:goals'],
		lane: 'merge',
		head: '6641257',
		base: 'main',
		briefing: {
			status: 'ready',
			summary: 'Worktrees are created per group and removed when the group merges. Check the cleanup on a failed group.',
			systems: ['git worktree', 'actors'],
			priorities: ['Verify the worktree is removed when a group is stopped']
		}
	},
	{
		number: 65,
		title: 'Tauri 2: the IPC dispatch',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'review requested',
		state: 'open',
		checks: checks(5, 6, 1),
		review: { label: 'Review pending', tone: 'warn' },
		add: 902,
		del: 61,
		files: 14,
		commits: 3,
		age: '2 d',
		ageMinutes: 2880,
		unread: 'new commits since you read this',
		labels: ['area:app'],
		lane: 'review',
		head: '5570257',
		base: 'main',
		briefing: {
			status: 'stale',
			stale: true,
			summary: 'Channel frames replace fetch inside the window. Aborts forward to Ipc.',
			systems: ['tauri ipc'],
			priorities: ['Read rpc_cancel for the abort path']
		}
	},
	{
		number: 64,
		title: 'Tauri 1: one startup, one Anvil per database',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'needs my response',
		state: 'open',
		checks: checks(6, 6),
		review: { label: 'Changes requested', tone: 'danger' },
		add: 388,
		del: 44,
		files: 9,
		commits: 2,
		age: '3 d',
		ageMinutes: 4320,
		lane: 'answer',
		head: 'abe20d8',
		base: 'main',
		briefing: {
			status: 'ready',
			summary: 'The database lock refuses a second Anvil. The refusal shows in a dialog, then the app quits.',
			systems: ['sqlite'],
			priorities: ['Answer the review on the lock message']
		}
	},
	{
		number: 63,
		title: 'Structure: core and server in folders by area, rpc/ per service',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'authored',
		state: 'open',
		checks: checks(4, 6, 2),
		review: { label: 'Not reviewed', tone: 'muted' },
		add: 2140,
		del: 1980,
		files: 96,
		commits: 1,
		age: '4 h',
		ageMinutes: 240,
		lane: 'fix',
		head: '38c3973',
		base: 'main',
		briefing: { status: 'failed', error: 'pi stopped: model unavailable' }
	},
	{
		number: 61,
		title: 'Group sessions 3b: Close opens the PR, its merge finishes the group, Stop hooks',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'review requested',
		state: 'draft',
		draft: true,
		checks: checks(2, 6, 0, true),
		review: { label: 'Draft', tone: 'muted' },
		add: 640,
		del: 88,
		files: 17,
		commits: 2,
		age: '1 d',
		ageMinutes: 1440,
		labels: ['area:goals'],
		lane: 'review',
		head: '0e8b02f',
		base: 'main',
		briefing: { status: 'none' }
	},
	{
		number: 59,
		title: 'OTP actors 5b: guides, AI reviews and briefings under runs_sup',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'review requested',
		state: 'open',
		checks: checks(6, 6),
		review: { label: 'Out of date', tone: 'warn' },
		add: 1425,
		del: 610,
		files: 33,
		commits: 6,
		age: '5 d',
		ageMinutes: 7200,
		lane: 'review',
		head: '6e4048d',
		base: 'main',
		briefing: { status: 'ready', summary: 'Each run is a child of runs_sup, so a restart leaves nothing orphaned.', systems: ['actors'] }
	},
	{
		number: 57,
		title: 'OTP actors 4: board, issues and goals as gen_servers',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'authored',
		state: 'open',
		checks: checks(6, 6),
		review: { label: 'Approved', tone: 'ok' },
		add: 990,
		del: 402,
		files: 28,
		commits: 3,
		age: '6 h',
		ageMinutes: 360,
		labels: ['area:server'],
		lane: 'merge',
		head: 'c635237',
		base: 'main',
		briefing: { status: 'none' }
	},
	{
		number: 48,
		title: 'New issue C: Save, File on Forgejo, the conversation, the issue list',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'needs my response',
		state: 'open',
		checks: checks(5, 6, 0, true),
		review: { label: 'Commented', tone: 'muted' },
		add: 1730,
		del: 120,
		files: 24,
		commits: 5,
		age: '1 d',
		ageMinutes: 1380,
		unread: 'new reply since you read this',
		labels: ['area:issues'],
		lane: 'answer',
		head: '9e2fe4a',
		base: 'main',
		briefing: { status: 'none' }
	},
	{
		number: 45,
		title: 'Agent terminals B: the anvil pty helper keeps sessions across restarts',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'authored',
		state: 'open',
		checks: checks(3, 6, 3),
		review: { label: 'Not reviewed', tone: 'muted' },
		add: 812,
		del: 55,
		files: 12,
		commits: 2,
		age: '9 d',
		ageMinutes: 12960,
		conflict: true,
		lane: 'fix',
		head: '20b7dbb',
		base: 'main',
		briefing: { status: 'none' }
	},
	{
		number: 43,
		title: 'CI: cache Rust toolchain, crates, target, npm and Playwright; banned check scans tracked files only',
		repo: 'platform-infrastructure/anvil-review-workbench',
		author: 'rh',
		role: 'authored',
		state: 'open',
		review: { label: 'Not reviewed', tone: 'muted' },
		add: 96,
		del: 12,
		files: 4,
		commits: 1,
		age: '12 d',
		ageMinutes: 17280,
		lane: 'waiting',
		head: '29ab43e',
		base: 'main',
		briefing: { status: 'none' }
	},
	{
		number: 41,
		title: 'G16b: browser flows',
		repo: 'rh/anvil',
		author: 'rh',
		role: 'authored',
		state: 'open',
		checks: checks(6, 6),
		review: { label: 'Not reviewed', tone: 'muted' },
		add: 430,
		del: 61,
		files: 8,
		commits: 2,
		age: '15 d',
		ageMinutes: 21600,
		snoozed: true,
		lane: 'waiting',
		head: '5b7bd97',
		base: 'main',
		briefing: { status: 'none' }
	}
];

// The words the server sends with each Overview row (`OverviewRow`); the components only render them.
const laneWords: Record<string, { label: string; tone: Tone }> = {
	merge: { label: 'Ready to merge', tone: 'ok' },
	answer: { label: 'Changes requested', tone: 'warn' },
	review: { label: 'Review requested', tone: 'review' },
	fix: { label: 'Checks failed', tone: 'danger' },
	waiting: { label: 'Review pending', tone: 'info' }
};
const overviewRow = (pr: PullRequestData): OverviewRowData => {
	const lane = pr.lane ?? 'waiting';
	return {
		key: `${lane}|${pr.repo}#${pr.number}`,
		url: `https://forgejo.example/${pr.repo}/pulls/${pr.number}`,
		href: `#pr-${pr.number}`,
		title: pr.title,
		number: pr.number,
		repo: pr.repo,
		person: lane === 'waiting' ? undefined : pr.author,
		reasons: [pr.conflict ? { label: 'Conflicts', tone: 'danger' } : laneWords[lane]],
		notes: lane === 'merge' ? ['approved'] : undefined,
		waiting: pr.age,
		waitingTitle: `Waiting since ${pr.age} ago`,
		stale: lane !== 'waiting' && (pr.ageMinutes ?? 0) > 2880 ? { label: 'Stale', title: 'Waiting longer than the lane allows' } : undefined
	};
};
const laneRows = (id: string) => prs.filter((p) => (p.lane ?? 'waiting') === id).map(overviewRow);

/** A ready Merge row offers Merge (the server's `canMerge`). */
export type StoryRow = OverviewRowData & { canMerge?: boolean };
export const lanes: LaneData<StoryRow>[] = [
	{ id: 'merge', label: 'Merge', short: 'Merge', empty: 'Nothing to merge', rows: laneRows('merge').map((r) => ({ ...r, canMerge: true })) },
	{ id: 'answer', label: 'Answer', short: 'Answer', empty: 'Nothing to answer', rows: laneRows('answer') },
	{ id: 'review', label: 'Review', short: 'Review', empty: 'Nothing to review', rows: laneRows('review') },
	{ id: 'fix', label: 'Fix', short: 'Fix', empty: 'Nothing to fix', summary: '2 checks failed', rows: laneRows('fix') }
];

export const waiting: LaneData<StoryRow> = {
	id: 'waiting',
	label: 'Waiting on others',
	short: 'Waiting',
	empty: 'Nothing waiting on others',
	rows: laneRows('waiting')
};

export const visiblePrs = prs.filter((p) => !p.muted && !p.snoozed);

export const filterChips: FilterChipData[] = [
	{ key: 'involvement', label: 'Show', value: 'Review requested' },
	{ key: 'updated', label: 'Updated within', value: '7 days' },
	{ key: 'starred', label: 'Starred only', value: 'yes' }
];

export const paletteResults: PaletteResultData[] = [
	{ id: 'pr-66', label: '#66 Tauri 3: the app', group: 'Pull request', icon: 'branch' },
	{ id: 'pr-65', label: '#65 Tauri 2: the IPC dispatch', group: 'Pull request', icon: 'branch' },
	{ id: 'pr-60', label: '#60 Group sessions 3a: groups run in their own worktree', group: 'Pull request', icon: 'branch' },
	{ id: 'overview', label: 'Overview', group: 'Screen', icon: 'overview' },
	{ id: 'queue', label: 'Queue', group: 'Screen', icon: 'queue' },
	{ id: 'local', label: 'Local', group: 'Screen', icon: 'folder' },
	{ id: 'goals', label: 'Goals', group: 'Screen', icon: 'target' },
	{ id: 'chat', label: 'Chat', group: 'Screen', icon: 'chat' },
	{ id: 'settings', label: 'Settings', group: 'Screen', icon: 'settings' },
	{ id: 'refresh', label: 'Refresh the queue', group: 'Action', icon: 'refresh' },
	{ id: 'palette', label: 'Keyboard shortcuts', group: 'Action', icon: 'command' }
];

export const shortcuts: ShortcutData[] = [
	{ keys: '⌘1…9', label: 'Switch to an open PR' },
	{ keys: '⌘K', label: 'Command palette' },
	{ keys: '⌘W', label: 'Close the active tab' },
	{ keys: '⌘B', label: 'Collapse or expand the sidebar' },
	{ keys: '⌘,', label: 'Settings' },
	{ keys: '⌘R', label: 'Refresh the current screen' },
	{ keys: '?', label: 'Keyboard shortcuts' }
];
