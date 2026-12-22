import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { basename } from 'node:path';
import { choose, combobox } from './combobox.ts';
import { api, fake, repo, setCommands, setUpGoal } from './goal.ts';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'e2e-overview-token-5c2e';

// A Forgejo with one PR for each lane: #1 asks the reader for review, #2 is theirs with a failing check, #3 is theirs
// and approved, #4 is theirs and waits on a requested reviewer and running checks.
let forgejo: Server;
let base = '';

const recent = () => new Date(Date.now() - 3_600_000).toISOString();
const pr = (n: number, author: string, extra: Record<string, unknown> = {}) => {
	const repository = { full_name: 'team/app', name: 'app', owner: { login: 'team' } };
	return {
		number: n,
		html_url: `${base}/team/app/pulls/${n}`,
		title: `Lane PR ${n}`,
		body: '',
		user: { login: author },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: recent(),
		updated_at: recent(),
		labels: [],
		requested_reviewers: [],
		comments: 0,
		review_comments: 0,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: `b${n}`, sha: `head${n}`, repo: repository },
		...extra
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? ''; // forgejo-api always appends '?'
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		const prs = [
			pr(1, 'ana', { requested_reviewers: [{ login: 'me' }] }),
			pr(2, 'me'),
			pr(3, 'me'),
			pr(4, 'me', { requested_reviewers: [{ login: 'cy' }] })
		];
		const hit = (p: ReturnType<typeof pr>) => ({ number: p.number, updated_at: p.updated_at, repository: { full_name: 'team/app' } });
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const hits = req.url?.includes('review_requested=true')
				? [hit(prs[0])]
				: req.url?.includes('created=true')
					? prs.slice(1).map(hit)
					: [];
			return json(hits, hits.length);
		}
		const one = /^\/api\/v1\/repos\/team\/app\/pulls\/(\d+)$/.exec(path);
		if (one) return json(prs.find((p) => p.number === Number(one[1])));
		if (path === '/api/v1/repos/team/app/pulls/3/reviews') {
			const approval = { id: 1, user: { login: 'ben' }, state: 'APPROVED', submitted_at: recent(), commit_id: 'head3', official: true, dismissed: false };
			return json([approval], 1);
		}
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) {
			const status = path.includes('/head2/') ? 'failure' : path.includes('/head4/') ? 'pending' : 'success';
			return json({ statuses: [{ status, context: 'ci' }] });
		}
		if (path.includes('/git/commits/')) return json({ author: { login: 'x' }, committer: { login: 'x' }, commit: {} });
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

const lane = (page: Page, id: string) => page.locator(`[data-testid="lane"][data-lane="${id}"]`);
const laneRow = (page: Page, id: string, n: number) => lane(page, id).locator(`[data-testid="overview-row"][data-url$="/pulls/${n}"]`);

test('the Overview puts each PR in its lane, opens a lane in the queue, and snoozes from a row', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Overview', exact: true }).click();
	await expect(laneRow(page, 'review', 1)).toBeVisible();
	await expect(laneRow(page, 'fix', 2)).toBeVisible();
	await expect(laneRow(page, 'merge', 3)).toBeVisible();
	await expect(lane(page, 'answer')).toContainText('Nothing');
	await expect(page.getByTestId('briefing')).not.toBeEmpty();
	// Merge is offered where the server says the row can merge: the ready Merge row, not a Review row.
	await expect(laneRow(page, 'merge', 3).getByRole('button', { name: 'Merge', exact: true })).toHaveCount(1);
	await expect(laneRow(page, 'review', 1).getByRole('button', { name: 'Merge', exact: true })).toHaveCount(0);
	// It opens the merge sheet (or, when Forgejo says no, why), over the page; Escape closes it.
	await laneRow(page, 'merge', 3).getByRole('button', { name: 'Merge', exact: true }).click();
	await expect(page.getByRole('dialog', { name: 'Merge #3' })).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(page.getByRole('dialog', { name: 'Merge #3' })).toBeHidden();

	// Waiting starts open, so your own PRs show; a collapse is kept across a reload.
	await expect(laneRow(page, 'waiting', 4)).toBeVisible();
	await lane(page, 'waiting').locator('button[aria-expanded]').click();
	await expect(laneRow(page, 'waiting', 4)).toHaveCount(0);
	await page.reload();
	await expect(laneRow(page, 'review', 1)).toBeVisible();
	await expect(laneRow(page, 'waiting', 4)).toHaveCount(0);
	await lane(page, 'waiting').locator('button[aria-expanded]').click();
	await expect(laneRow(page, 'waiting', 4)).toBeVisible();

	// A lane's count opens the queue filtered to that lane; clearing its chip lifts the filter.
	await lane(page, 'fix').getByRole('button', { name: /open all 1 in the queue/ }).click();
	await expect(page).toHaveURL(/\/queue$/);
	await expect(page.getByTestId('queue-row')).toHaveCount(1);
	await expect(page.locator('[data-testid="queue-row"][data-url$="/pulls/2"]')).toBeVisible();
	await page.getByRole('button', { name: 'Clear Overview: Fix' }).click();
	await expect(page.getByTestId('queue-row')).toHaveCount(4);

	// Snooze #1 from its Overview row: it leaves Review; unsnooze it from the queue to leave the account clean.
	await page.getByRole('link', { name: 'Overview', exact: true }).click();
	// The menu closes on a scroll: let the dashboard's numbers arrive (and the page settle) before opening it.
	await expect(page.getByRole('table', { name: /Issues created and closed/ }).getByRole('row').nth(1)).toBeVisible();
	await laneRow(page, 'review', 1).evaluate((row) => row.scrollIntoView({ block: 'center' }));
	await laneRow(page, 'review', 1).getByText('Snooze…').click();
	await laneRow(page, 'review', 1).getByRole('button', { name: /^Tomorrow morning/ }).click();
	await expect(laneRow(page, 'review', 1)).toHaveCount(0);
	await expect(lane(page, 'review')).toContainText('Nothing');
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await page.getByText(/^Snoozed \(1\)/).click();
	await page.getByTestId('snoozed').getByRole('button', { name: 'Unsnooze' }).click();
	await expect(page.getByTestId('queue-row')).toHaveCount(4);
});

// The dashboard (goal "Overview becomes a dashboard"): the sections in order, the tiles, Active work, and the
// repository filter. These run after the lanes test, signed in, on the same server: each seeds through the RPCs.

const section = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const tile = (page: Page, label: string) =>
	page.locator('[data-section="tiles"] a').filter({ has: page.getByText(label, { exact: true }) });

test('the dashboard keeps every element of the page, in order, and drops the Goals card', async ({ page }) => {
	await page.goto('/overview');
	await expect(page.locator('[data-section]')).toHaveCount(8);
	const order = await page.locator('[data-section]').evaluateAll((els) => els.map((e) => e.getAttribute('data-section')));
	expect(order).toEqual(['briefing', 'lanes', 'tiles', 'active', 'today', 'charts', 'recent', 'prs']);
	await expect(page.getByRole('navigation', { name: 'Lanes' })).toContainText('Merge');
	for (const name of ['Briefing box', 'Needs you', 'Sessions running', 'Starred repositories', 'Pull requests', 'Now', 'Next', 'Priorities', 'Recent issues', 'Activity'])
		await expect(section(page, name)).toBeVisible();
	await expect(lane(page, 'waiting')).toBeVisible();
	await expect(section(page, 'Goals')).toHaveCount(0);
});

// Two repositories, seeded once for the tests below: Alpha's two issues, Bravo's four; one queued in each.
type Seed = { alpha: string; bravo: string };
let seeded: Seed | undefined;
async function seed(page: Page): Promise<Seed> {
	if (seeded) return seeded;
	const [alpha, bravo] = [repo(), repo()];
	for (const path of [alpha, bravo]) expect((await api(page, 'LocalService/AddRepo', { path })).ok()).toBe(true);
	const issue = async (cwd: string, title: string) =>
		(await (await api(page, 'IssueService/CreateIssue', { cwd, type: 'work', title, body: 'x' })).json()).issue.id as string;
	const ok = async (method: string, body: object) => expect((await api(page, method, body)).ok()).toBe(true);
	const queue = async (id: string) => {
		await ok('IssueService/SetIssueReady', { id, ready: true });
		await ok('WorkService/AddWork', { issueId: id, oneShot: true });
	};
	await ok('IssueService/SetIssueLane', { id: await issue(alpha, 'Alpha high'), priority: 'high', laneId: 0 });
	await queue(await issue(alpha, 'Alpha queued'));
	await ok('IssueService/SetIssueState', { id: await issue(bravo, 'Bravo parked'), state: 'parked', reason: 'Later.' });
	await ok('IssueService/SetIssueLane', { id: await issue(bravo, 'Bravo high'), priority: 'high', laneId: 0 });
	await ok('IssueService/SetIssueLane', { id: await issue(bravo, 'Bravo urgent'), priority: 'urgent', laneId: 0 });
	const queued = await issue(bravo, 'Bravo queued');
	await ok('IssueService/SetIssueLane', { id: queued, priority: 'urgent', laneId: 0 });
	await queue(queued);
	return (seeded = { alpha, bravo });
}

test('each tile shows its number and links to the page that lists its items', async ({ page }) => {
	await seed(page);
	await page.goto('/overview');
	const expected: [string, string, string][] = [
		['Open', '5', '/issues'],
		['In progress', '0', '/issues'],
		['Queued', '2', '/work'],
		['Parked', '1', '/issues'],
		['Needs you', '0', '/inbox'],
		['PRs open', '4', '/queue'],
		['Sessions running', '0', '#sessions-running'],
		["Main's CI", 'No runs', '/inbox']
	];
	for (const [label, value, href] of expected) {
		await expect(tile(page, label)).toContainText(value);
		await expect(tile(page, label)).toHaveAttribute('href', href);
	}
	await expect(tile(page, 'PRs open')).toContainText('1 wait on your review');
});

test('Active work: Now has the running goal, Next the queue, Priorities the unqueued urgent then high', async ({ page }) => {
	test.setTimeout(150_000);
	const { alpha } = await seed(page);
	await setCommands(page, fake);
	await setUpGoal(page, alpha, []);
	await page.goto('/overview');
	const card = section(page, 'Now').getByTestId('now-card');
	await expect(card).toHaveCount(1);
	await expect(card).toContainText('Add the file');
	await expect(card).toContainText(/Group 1 of 2/);
	await expect(card.getByRole('progressbar')).toHaveAccessibleName(/^\d+ of \d+ steps$/);
	await expect(section(page, 'Next').getByTestId('next-repo').filter({ hasText: basename(alpha) })).toContainText('Alpha queued');
	// Urgent first, then high newest first; "Bravo queued" is urgent but queued, so not here.
	await expect(section(page, 'Priorities').getByTestId('priority')).toHaveText([/Bravo urgent/, /Bravo high/, /Alpha high/]);
});

test('choosing a repository narrows every section, and the choice survives a reload', async ({ page }) => {
	const { bravo } = await seed(page);
	await page.goto('/overview');
	await expect(laneRow(page, 'review', 1)).toBeVisible();
	await expect(section(page, 'Recent issues')).toContainText('Alpha high');
	await choose(page, 'Repository', basename(bravo));
	const narrowed = async () => {
		await expect(combobox(page, 'Repository')).toContainText(basename(bravo));
		await expect(tile(page, 'Open')).toContainText('3');
		await expect(tile(page, 'Queued')).toContainText('1');
		await expect(tile(page, 'PRs open')).toContainText('0');
		await expect(section(page, 'Now').getByTestId('now-card')).toHaveCount(0);
		await expect(section(page, 'Next').getByTestId('next-repo')).toHaveCount(1);
		await expect(section(page, 'Next').getByTestId('next-repo')).toContainText('Bravo queued');
		await expect(section(page, 'Priorities').getByTestId('priority')).toHaveText([/Bravo urgent/, /Bravo high/]);
		await expect(section(page, 'Recent issues').getByTestId('recent-issue')).toHaveCount(4);
		await expect(section(page, 'Recent issues')).not.toContainText('Alpha');
		await expect(section(page, 'Activity').getByTestId('activity').first()).toBeVisible();
		await expect(section(page, 'Activity')).not.toContainText('Alpha');
		await expect(section(page, 'Activity')).not.toContainText('Add the file');
		await expect(lane(page, 'review').getByTestId('overview-row')).toHaveCount(0);
		await expect(lane(page, 'waiting').getByTestId('overview-row')).toHaveCount(0);
	};
	await narrowed();
	await page.reload();
	await narrowed();
	await choose(page, 'Repository', 'All repositories');
	await expect(section(page, 'Recent issues')).toContainText('Alpha high');
	await expect(laneRow(page, 'review', 1)).toBeVisible();
});

test('Priorities shows five, and Show all the rest', async ({ page }) => {
	const { bravo } = await seed(page);
	for (const title of ['Bravo high 2', 'Bravo high 3', 'Bravo high 4']) {
		const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: bravo, type: 'work', title, body: 'x' })).json()).issue.id as string;
		expect((await api(page, 'IssueService/SetIssueLane', { id, priority: 'high', laneId: 0 })).ok()).toBe(true);
	}
	await page.goto('/overview');
	const rows = section(page, 'Priorities').getByTestId('priority');
	await expect(rows).toHaveCount(5);
	await section(page, 'Priorities').getByRole('button', { name: 'Show all 6' }).click();
	await expect(rows).toHaveCount(6);
	await section(page, 'Priorities').getByRole('button', { name: 'Show fewer' }).click();
	await expect(rows).toHaveCount(5);
});

test('Throughput shows the last 28 days by default, or 12 weeks, with an x axis and a hover box per column; Pulse and Breakdown fit their cards', async ({ page }) => {
	// Its own repository, so the earlier tests' issues don't move its numbers.
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	for (const title of ['Daily one', 'Daily two'])
		expect((await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'x' })).ok()).toBe(true);

	await page.goto('/overview');
	await choose(page, 'Repository', basename(dir));
	const rows = section(page, 'Throughput').locator('tbody tr');
	// Daily is the default view, its x axis naming about 7 days; today last: two created, none closed or merged.
	await expect(rows).toHaveCount(28);
	await expect(rows.last().locator('td')).toHaveText(['2', '0', '0']);
	await expect(section(page, 'Throughput').getByTestId('x-axis').locator('span')).toHaveCount(7);
	// Hovering today's column names its date and every count, the merged line's included, inside the card.
	await section(page, 'Throughput').getByTestId('bar-band').last().hover();
	const tip = section(page, 'Throughput').getByTestId('chart-tip');
	await expect(tip).toHaveText(/^\w{3} \d{1,2} · Created 2 · Closed 0 · Merged 0$/);
	const card = (await section(page, 'Throughput').boundingBox())!;
	const box = (await tip.boundingBox())!;
	expect(box.x + box.width).toBeLessThanOrEqual(card.x + card.width);
	await page.mouse.move(0, 0);
	await section(page, 'Throughput').getByRole('button', { name: 'Weekly', exact: true }).click();
	await expect(rows).toHaveCount(12);

	// Pulse: hovering a day names its count and date (the app's WebKit shows no native tooltip). Today is the
	// rightmost column: its box stays inside the card.
	await section(page, 'Pulse').getByTestId('heat-cell').last().hover();
	const heatTip = section(page, 'Pulse').getByTestId('chart-tip');
	await expect(heatTip).toHaveText(/^(\d+|No) events? on \w{3} \d{1,2}$/);
	const pulse = (await section(page, 'Pulse').boundingBox())!;
	const heatBox = (await heatTip.boundingBox())!;
	expect(heatBox.x + heatBox.width).toBeLessThanOrEqual(pulse.x + pulse.width);
	await page.mouse.move(0, 0);
	await expect(heatTip).toHaveCount(0);

	// Breakdown's donut fills its card: wider than half of it.
	const breakdown = (await section(page, 'Breakdown').boundingBox())!;
	const ring = (await section(page, 'Breakdown').locator('svg').boundingBox())!;
	expect(ring.width).toBeGreaterThan(160);
	expect(ring.x - breakdown.x).toBeGreaterThan(breakdown.width / 6);
	await choose(page, 'Repository', 'All repositories');
});

test('the Burnup shows scope and done per day for the chosen repository, over 2, 4 or 12 weeks', async ({ page }) => {
	// Its own repository, so the earlier tests' issues don't move its numbers.
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	const issue = async (title: string) =>
		(await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'x' })).json()).issue.id as string;
	await issue('Burnup open');
	const done = await issue('Burnup done');
	for (const body of [
		{ id: done, state: 'in_progress' },
		{ id: done, state: 'closed', evidenceKind: 'note', evidence: 'Done.' }
	])
		expect((await api(page, 'IssueService/SetIssueState', body)).ok()).toBe(true);

	await page.goto('/overview');
	await choose(page, 'Repository', basename(dir));
	const rows = section(page, 'Burnup').locator('tbody tr');
	await expect(rows).toHaveCount(28);
	await expect(rows.last().locator('td')).toHaveText(['2', '1']);
	await section(page, 'Burnup').getByRole('button', { name: '2 weeks', exact: true }).click();
	await expect(rows).toHaveCount(14);
	await section(page, 'Burnup').getByRole('button', { name: '12 weeks', exact: true }).click();
	await expect(rows).toHaveCount(84);
	// Its hidden table, far down the page, stays inside the app: the window itself never scrolls.
	expect(await page.evaluate(() => document.documentElement.scrollHeight - innerHeight)).toBeLessThanOrEqual(0);
	await choose(page, 'Repository', 'All repositories');
});
