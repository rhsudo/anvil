// The Overview on a phone, in WebKit: its three parts, what Today has beside the computer's, the briefing with the fake
// pi, a merge and snoozes against a Forgejo that applies what it is sent, and each chart's numbers. The tests run in order
// on one database: the first seeds it.
import { devices, type Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename } from 'node:path';
import { expect, test } from './anvil.ts';
import { fake, repo, setCommands, setUpGoal } from './goal.ts';
import { above, back, fits, ok, onComputer, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const TOKEN = 'e2e-phone-overview-token-7a1c';
let forgejo: Server;
let base = '';
/** What Forgejo was asked to merge, and why it refuses the next one. */
let merges: Record<string, unknown>[] = [];
let refuse = '';
let merged = false;

const recent = () => new Date(Date.now() - 3_600_000).toISOString();
const app = '/api/v1/repos/team/app';
/** #1 asks the reader for review, #2 is theirs with a failing check, #3 is theirs and approved, #4 is theirs and waits. */
const pr = (n: number, author: string, reviewers: string[] = []) => {
	const repository = { full_name: 'team/app', name: 'app', owner: { login: 'team' } };
	const done = n === 3 && merged;
	return {
		number: n,
		html_url: `${base}/team/app/pulls/${n}`,
		title: `Lane PR ${n}`,
		body: '',
		user: { login: author },
		state: done ? 'closed' : 'open',
		merged: done,
		draft: false,
		mergeable: true,
		created_at: recent(),
		updated_at: recent(),
		labels: [],
		assignees: [],
		requested_reviewers: reviewers.map((login) => ({ login })),
		comments: 0,
		review_comments: 0,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: `b${n}`, sha: `head${n}`, repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer(async (req, res) => {
		const [path, query = ''] = (req.url ?? '').split('?');
		const json = (body: unknown, status = 200) => {
			res.statusCode = status;
			res.setHeader('content-type', 'application/json');
			if (Array.isArray(body)) res.setHeader('x-total-count', String(body.length));
			res.end(JSON.stringify(body));
		};
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (req.headers.authorization !== `token ${TOKEN}`) return json({ message: 'user does not exist' }, 401);
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (req.method !== 'GET') {
			let raw = '';
			for await (const c of req) raw += c;
			if (path === `${app}/pulls/3/merge`) {
				if (refuse) return json({ message: refuse }, 405);
				merges.push(JSON.parse(raw) as Record<string, unknown>);
				merged = true;
				return json({});
			}
			if (path === `${app}/branches/b3`) return json({}, 200);
			return json({ message: 'not found' }, 404);
		}
		const prs = [pr(1, 'ana', ['me']), pr(2, 'me'), pr(3, 'me'), pr(4, 'me', ['cy'])];
		if (path === '/api/v1/repos/issues/search') {
			const hits = query.includes('review_requested=true') ? [prs[0]] : query.includes('created=true') ? prs.slice(1).filter((p) => p.state === 'open') : [];
			return json(hits.map((p) => ({ number: p.number, updated_at: p.updated_at, repository: { full_name: 'team/app' } })));
		}
		if (path === app) return json({ full_name: 'team/app', default_branch: 'main', permissions: { push: true }, allow_merge_commits: true, allow_squash_merge: true, default_merge_style: 'squash' });
		const one = /\/pulls\/(\d+)$/.exec(path);
		if (one) return json(prs[Number(one[1]) - 1]);
		if (path === `${app}/pulls/3/reviews`) return json([{ id: 1, user: { login: 'ben' }, state: 'APPROVED', submitted_at: recent(), commit_id: 'head3', official: true, dismissed: false }]);
		const head = /\/(?:commits\/head(?=\d\/)|statuses\/head)(\d)(?:\/status)?$/.exec(path);
		if (head) {
			const status = { 2: 'failure', 4: 'pending' }[Number(head[1])] ?? 'success';
			const statuses = [{ id: 1, context: 'ci', status, created_at: recent(), updated_at: recent() }];
			return json(path.endsWith('/status') ? { sha: `head${head[1]}`, state: status, statuses } : statuses);
		}
		const branch = /\/branches\/(b\d)$/.exec(path);
		if (branch) return json({ name: branch[1], commit: { id: `head${branch[1].slice(1)}` } });
		if (path === `${app}/actions/runs`) return json({ total_count: 0, workflow_runs: [] });
		if (path.includes('/git/commits/')) return json({ author: { login: 'x' }, committer: { login: 'x' }, commit: {} });
		if (path.endsWith('.diff')) return res.end('');
		if (/\/(reviews|comments|commits|timeline)$/.test(path)) return json([]);
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

const section = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const parts = (page: Page) => page.getByRole('navigation', { name: 'Overview' });
const part = (page: Page, name: string) => parts(page).getByRole('link', { name, exact: true });
const count = (page: Page, label: string) => page.getByTestId('count').filter({ has: page.getByText(label, { exact: true }) });
const row = (page: Page, n: number) => page.locator(`[data-testid="overview-row"][data-url$="/pulls/${n}"]`);
const sheet = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
async function choose(page: Page, name: string) {
	await page.getByRole('button', { name: /^Repository: / }).tap();
	await sheet(page, 'Repository').getByRole('button', { name }).tap();
	await expect(page.locator('header')).toContainText(name);
}
/** The words in a chart's table, row by row, its table opened. */
async function table(page: Page, chart: string) {
	const card = section(page, chart);
	const fold = card.getByText(/^(Show|Hide) the numbers$/);
	if ((await fold.textContent()) === 'Show the numbers') await fold.tap();
	await expect(card.getByRole('table')).toBeVisible();
	return card.getByRole('table').locator('tbody tr').evaluateAll((rows) => rows.map((r) => [...r.children].map((c) => c.textContent)));
}

const day = (days: number) => new Date(Date.now() + days * 86_400_000).toISOString().slice(0, 10);
let seeded: { alpha: string; bravo: string } | undefined;
/** Alpha has two issues, one queued and one in a milestone; Bravo has three, one closed. Bravo is starred. */
async function seed(page: Page) {
	if (seeded) return seeded;
	const [alpha, bravo] = [repo(), repo()];
	for (const path of [alpha, bravo]) await ok(page, 'LocalService/AddRepo', { path });
	const issue = async (cwd: string, title: string, priority = '') => {
		const id = (await ok(page, 'IssueService/CreateIssue', { cwd, type: 'bug', title, body: 'x' })).issue.id as string;
		if (priority) await ok(page, 'IssueService/SetIssueLane', { id, priority, laneId: 0 });
		return id;
	};
	const milestone = (await ok(page, 'IssueService/CreateMilestone', { name: 'First release' })).milestone.id as string;
	await ok(page, 'IssueService/UpdateMilestone', { id: milestone, due: day(30) });
	const queued = await issue(alpha, 'Alpha queued');
	await ok(page, 'IssueService/SetIssueReady', { id: queued, ready: true });
	await ok(page, 'WorkService/AddWork', { issueId: queued, oneShot: true });
	await ok(page, 'IssueService/SetIssueMilestone', { id: await issue(alpha, 'Alpha high', 'high'), milestoneId: milestone });
	await issue(bravo, 'Bravo urgent', 'urgent');
	await issue(bravo, 'Bravo plain');
	const closed = await issue(bravo, 'Bravo closed');
	await ok(page, 'IssueService/SetIssueMilestone', { id: closed, milestoneId: milestone });
	await ok(page, 'IssueService/SetIssueState', { id: closed, state: 'closed', evidenceKind: 'note', evidence: 'Done.' });
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
	return (seeded = { alpha, bravo });
}

test('Overview has three parts and remembers the last', async ({ page }) => {
	test.setTimeout(120_000);
	const { bravo } = await seed(page);
	const refreshed: string[] = [];
	page.on('request', (r) => r.url().endsWith('QueueService/Refresh') && refreshed.push(r.url()));

	await page.goto('/overview');
	await expect(title(page)).toHaveText('Overview');
	await expect(back(page)).toHaveAttribute('href', '/more');
	await expect(parts(page).getByRole('link')).toHaveText(['Today', 'Charts', 'Activity']);
	await expect(part(page, 'Today')).toHaveAttribute('aria-current', 'page');

	// Each opens again as the last one used, from More too.
	for (const name of ['Charts', 'Activity', 'Today']) {
		await part(page, name).tap();
		await expect(part(page, name)).toHaveAttribute('aria-current', 'page');
		await page.goto('/more');
		await page.getByRole('link', { name: /^Overview/ }).tap();
		await expect(part(page, name)).toHaveAttribute('aria-current', 'page');
	}

	// The repository narrows all three, and Refresh asks Anvil from each.
	const open = async () => {
		await part(page, 'Charts').tap();
		return (await table(page, 'Breakdown')).find(([name]) => name === 'open')?.[1];
	};
	await expect(count(page, 'Open')).toContainText('4');
	expect(await open()).toBe('4');
	await part(page, 'Activity').tap();
	await expect(section(page, 'Recent issues')).toContainText('Alpha high');
	await choose(page, basename(bravo));
	await expect(section(page, 'Recent issues').getByTestId('recent-issue')).toHaveCount(3);
	await expect(section(page, 'Recent issues')).not.toContainText('Alpha');
	await expect(section(page, 'Activity').getByTestId('activity').first()).toBeVisible();
	await expect(section(page, 'Activity')).not.toContainText('Alpha');
	expect(await open()).toBe('2');
	await part(page, 'Today').tap();
	await expect(count(page, 'Open')).toContainText('2');
	await expect(section(page, 'Priorities').getByTestId('priority')).toHaveText([/Bravo urgent/]);
	for (const [i, name] of ['Today', 'Charts', 'Activity'].entries()) {
		await part(page, name).tap();
		await page.getByRole('button', { name: 'Refresh', exact: true }).tap();
		await expect.poll(() => refreshed.length).toBe(i + 1);
		await fits(page, name);
	}
	await page.getByRole('button', { name: /^Repository: / }).tap();
	await fits(page, 'the repositories');
	await sheet(page, 'Repository').getByRole('button', { name: 'All repositories' }).tap();
	await expect(section(page, 'Recent issues')).toContainText('Alpha high');
});

test('Today shows what the desktop shows, in order', async ({ page }) => {
	test.setTimeout(240_000);
	const { alpha, bravo } = await seed(page);
	const shell = (await ok(page, 'TerminalService/StartTerminal', { kind: 'shell', cwd: bravo, prompt: '', purpose: '' })).session.id as string;
	const names = ['Needs you', 'Now', 'Next', 'Priorities', 'Milestones', 'Pull requests', 'Sessions running', 'Starred repositories'];
	/** Where each section's links lead: the same places in both layouts. The computer has a starred repository's in a menu. */
	const links = async () => {
		await expect(row(page, 1)).toBeVisible();
		await expect(section(page, 'Now').getByTestId('now-card')).toHaveCount(1);
		return Promise.all(names.slice(0, -1).map((n) => section(page, n).locator('a[href]').evaluateAll((all) => [...new Set(all.map((a) => a.getAttribute('href')))].sort())));
	};
	const computer = await onComputer(page, async () => {
		await setCommands(page, fake);
		await setUpGoal(page, alpha, []);
		await page.goto('/local');
		await page.getByRole('button', { name: `Star ${basename(bravo)}: show it on the Overview` }).click();
		await page.goto('/overview');
		await expect(section(page, 'Starred repositories')).toContainText(basename(bravo));
		await expect(section(page, 'Sessions running')).not.toContainText('No session');
		const tiles = page.locator('[data-section="tiles"] a');
		return { links: await links(), tiles: await tiles.evaluateAll((all) => all.map((a) => [a.getAttribute('href'), ...[...a.children].map((c) => c.textContent)])) };
	});

	await page.goto('/overview?part=today');
	expect(await links()).toEqual(computer.links);
	// The eight counts, first: the same words, each a link to the same page.
	const counts = page.getByRole('navigation', { name: 'Counts' }).getByRole('link');
	await expect(counts).toHaveCount(8);
	for (const [i, [href, ...words]] of computer.tiles.entries()) {
		await expect(counts.nth(i)).toHaveAttribute('href', href!);
		for (const word of words) await expect(counts.nth(i)).toContainText(word!);
	}
	const order = await page.getByTestId('overview-today').locator(':scope > nav, :scope > section').evaluateAll((all) => all.map((e) => e.getAttribute('aria-label')));
	expect(order).toEqual(['Counts', 'Briefing', ...names]);

	// What the computer shows under a pointer or in a column is written out.
	await expect(section(page, 'Now')).toContainText(/Add the file.*Group 1 of 2.*\d+ of \d+ steps/s);
	await expect(section(page, 'Next')).toContainText(/open PRs.*Alpha queued/s);
	await expect(section(page, 'Priorities').getByTestId('priority')).toHaveText([/Bravo urgent.*Urgent/s, /Alpha high.*High/s]);
	await expect(section(page, 'Milestones').getByTestId('milestone-row')).toHaveText(/First release.*1 of 2 done · 0 in progress · due .* · On track/s);
	await expect(row(page, 1)).toContainText(/Lane PR 1.*#1 · team\/app.*Waiting .*\d{4}/s);
	for (const name of ['Now', 'Milestones']) await expect(section(page, name).getByRole('progressbar')).toBeVisible();
	for (const lane of ['review', 'fix', 'merge', 'waiting']) await expect(page.locator(`[data-testid="lane"][data-lane="${lane}"]`).getByTestId('overview-row')).toHaveCount(1);

	// A starred repository opens to its branches; a session opens its page; a lane's count opens the Review tab on it.
	await section(page, 'Starred repositories').getByText(basename(bravo)).first().tap();
	await expect(section(page, 'Starred repositories').getByRole('link', { name: /main/ })).toHaveAttribute('href', /^\/local\/review\?/);
	await fits(page, 'Today, full');
	await section(page, 'Sessions running').getByRole('button').filter({ hasText: basename(bravo) }).first().tap();
	await expect(page).toHaveURL(new RegExp(`/local/terminal\\?id=${shell}`));
	await page.goto('/overview');
	await page.getByRole('button', { name: /open all 1 in the queue/ }).first().tap();
	await expect(page).toHaveURL(/\/queue$/);
	await expect(page.getByTestId('queue-row')).toHaveCount(1);
	await page.getByRole('button', { name: 'Clear all' }).tap();
	await expect(page.getByTestId('queue-row').filter({ hasText: 'Lane PR' })).toHaveCount(4);
	await ok(page, 'TerminalService/StopAllTerminals', {});
});

test('a briefing is written, followed and stopped', async ({ page }) => {
	test.setTimeout(150_000);
	const RUN = { timeout: 30_000 };
	const { bravo } = await seed(page);
	const box = section(page, 'Briefing');
	// No model set up: it says so, and leads to where one is.
	const models = '**/anvil.v1.AgentService/ListModels';
	await page.route(models, (route) => route.fulfill({ json: { unavailable: 'No models in models.json' } }));
	await page.goto('/overview?part=today');
	await expect(box.getByRole('link', { name: /no model is set up/ })).toHaveAttribute('href', '/settings?section=ai');
	await expect(box.getByRole('button')).toHaveCount(0);
	await page.unroute(models);
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base, briefings: { model: 'local/fast', thinking: 'off' } } });
	// Its title is in the report, so the fake pi writes slowly enough to follow and to stop.
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: bravo, type: 'bug', title: 'Fix the parser slow-reply:1500', body: 'x' });
	await ok(page, 'IssueService/SetIssueLane', { id: issue.id, priority: 'urgent', laneId: 0 });
	await page.reload();

	const log = box.getByTestId('pi-log');
	const button = (name: string) => box.getByRole('button', { name, exact: true });
	await button('Write a briefing').tap();
	await expect(log).toContainText("Sent Anvil's report to pi", RUN);
	await fits(page, 'a briefing being written');
	await expect(box.getByTestId('briefing-body')).toContainText('What happened', RUN);
	await expect(box.getByTestId('briefing-age')).toHaveText(/^24 hours · generated /);
	await expect(box).toContainText('Written by');
	await fits(page, 'a briefing');

	// Another time to cover, written again.
	await box.getByRole('combobox', { name: 'Time it covers' }).selectOption({ label: 'Last 3 days' });
	await button('Write again').tap();
	await expect(log).toBeVisible(RUN);
	await expect(box.getByTestId('briefing-age')).toHaveText(/^3 days · generated /, RUN);
	await expect(button('Write again')).toBeVisible(RUN);

	// Stopped: it says so, and the one before stays.
	const before = await box.getByTestId('briefing-body').innerHTML();
	await button('Write again').tap();
	await expect(log).toBeVisible(RUN);
	await button('Stop').tap();
	await expect(box.getByRole('alert')).toHaveText('Stopped.');
	expect(await box.getByTestId('briefing-body').innerHTML()).toBe(before);

	// Folded, it stays so.
	await box.getByRole('button', { name: /generated/ }).tap();
	await expect(box.getByTestId('briefing-body')).toHaveCount(0);
	await page.reload();
	await expect(box.getByTestId('briefing-age')).toBeVisible();
	await expect(box.getByTestId('briefing-body')).toHaveCount(0);

	for (const mode of ['MODE_PAIR', 'MODE_QUIET']) {
		await ok(page, 'SettingsService/SetMode', { mode });
		await page.goto('/overview?part=today');
		await expect(count(page, 'Open')).toBeVisible();
		// As long as it takes to come.
		await page.waitForTimeout(1000);
		await expect(box, mode).toHaveCount(0);
	}
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
});

test('a pull request is merged and another snoozed from Today', async ({ page }) => {
	test.setTimeout(120_000);
	await seed(page);
	/** The PRs that offer it, by what is offered. */
	const offers = async (name: RegExp) => {
		const out: number[] = [];
		for (const n of [1, 2, 3, 4]) if (await row(page, n).locator('button, summary').filter({ hasText: name }).count()) out.push(n);
		return out;
	};
	const both = async () => {
		await page.goto('/overview?part=today');
		for (const n of [1, 2, 3, 4]) await expect(row(page, n)).toBeVisible({ timeout: 30_000 });
		return { merge: await offers(/^Merge…?$/), snooze: await offers(/^Snooze…$/) };
	};
	const computer = await onComputer(page, both);
	expect(computer).toEqual({ merge: [3], snooze: [1, 2, 3, 4] });
	expect(await both()).toEqual(computer);

	await row(page, 3).getByRole('link', { name: /Lane PR 3/ }).tap();
	await expect(title(page)).toHaveText('Lane PR 3 · #3');
	await back(page).tap();

	// Forgejo refuses: the sheet stays and says why.
	const merge = sheet(page, 'Merge #3?');
	refuse = 'Not all required status checks have passed';
	await page.getByRole('button', { name: 'Merge #3…' }).tap();
	await expect(merge.getByRole('combobox', { name: 'Merge style' })).toHaveValue('squash');
	await fits(page, 'the merge sheet');
	await above(page, 'the merge', merge.getByLabel('Commit message'), merge.getByRole('button', { name: 'Confirm merge' }));
	await merge.getByRole('button', { name: 'Confirm merge' }).tap();
	await expect(merge.getByRole('alert')).toContainText('Forgejo would not merge it now');
	expect(merges).toEqual([]);

	// Merged: its style, its message and what happens to the branch are the reader's.
	refuse = '';
	await merge.getByRole('combobox', { name: 'Merge style' }).selectOption('merge');
	await merge.getByLabel('Commit title').fill('Ship it');
	await merge.getByLabel('Commit message').fill('From the Overview.');
	await merge.getByRole('switch', { name: 'Delete the branch after' }).tap();
	await merge.getByRole('button', { name: 'Confirm merge' }).tap();
	await expect(merge).toHaveCount(0);
	expect(merges).toEqual([expect.objectContaining({ Do: 'merge', MergeTitleField: 'Ship it', MergeMessageField: 'From the Overview.', delete_branch_after_merge: true, head_commit_id: 'head3' })]);
	await page.getByRole('button', { name: 'Refresh', exact: true }).tap();
	await expect(row(page, 3)).toHaveCount(0);

	// Snoozed until a preset, and until a date.
	await page.getByRole('button', { name: 'Snooze #1…' }).tap();
	await expect(sheet(page, 'Snooze #1').getByRole('button', { name: /^Tomorrow morning/ })).toBeVisible();
	await fits(page, 'the snooze sheet');
	await sheet(page, 'Snooze #1').getByRole('button', { name: /^Tomorrow morning/ }).tap();
	await expect(row(page, 1)).toHaveCount(0);
	await page.getByRole('button', { name: 'Snooze #2…' }).tap();
	const until = sheet(page, 'Snooze #2').getByRole('button', { name: 'Snooze', exact: true });
	await expect(until).toBeDisabled();
	await sheet(page, 'Snooze #2').getByLabel('Until').fill(`${day(3)}T09:00`);
	// The row goes at once, before the snooze is saved: leaving the page then would cancel it.
	const saved = page.waitForResponse(/QueueService\/Snooze$/);
	await until.tap();
	await saved;
	await expect(row(page, 2)).toHaveCount(0);
	await page.goto('/queue');
	await expect(page.getByText('Snoozed (2)')).toBeVisible();
});

/** The numbers Anvil answers now, and its days in the browser's words. */
const answered = (page: Page) =>
	page.evaluate(async () => {
		// As Connect frames a stream: a flag, the length, the message. The first message is all of it.
		const body = new TextEncoder().encode(JSON.stringify({ repo: '', utcOffsetMinutes: -new Date().getTimezoneOffset() }));
		const sent = new Uint8Array(5 + body.length);
		new DataView(sent.buffer).setUint32(1, body.length);
		sent.set(body, 5);
		const stop = new AbortController();
		const r = await fetch('/api/anvil.v1.OverviewService/WatchStats', { method: 'POST', headers: { 'content-type': 'application/connect+json', 'connect-protocol-version': '1' }, body: sent, signal: stop.signal });
		const reader = r.body!.getReader();
		let got = new Uint8Array();
		while (got.length < 5 || got.length < 5 + new DataView(got.buffer).getUint32(1)) {
			const { value, done } = await reader.read();
			if (done) throw new Error('the stream ended');
			const next = new Uint8Array(got.length + value.length);
			next.set(got);
			next.set(value, got.length);
			got = next;
		}
		const d = JSON.parse(new TextDecoder().decode(got.slice(5, 5 + new DataView(got.buffer).getUint32(1))));
		stop.abort();
		const day = (ms: number) => new Date(ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
		const n = (v: unknown) => String(v ?? 0);
		type Counted = Record<string, string | number>;
		const threw = (from: Counted[], at: string) => from.map((x) => [day(Number(x[at])), n(x.created), n(x.closed), n(x.merged)]);
		const burn = (from: Counted[]) => from.map((x) => [day(Number(x.dayMs)), n(x.scope), n(x.done)]);
		const slices = (from: Counted[], none: string) => from.map((x) => [(x.label as string) || none, n(x.count)]);
		const first = Number(d.pulse.firstDayMs);
		return {
			day: threw(d.throughputDays, 'dayStartMs'),
			week: threw(d.throughput, 'weekStartMs'),
			state: slices(d.breakdownState, ''),
			lane: slices(d.breakdownLane, 'Inbox'),
			milestone: slices(d.breakdownMilestone, 'No milestone'),
			burnup: burn(d.burnup),
			first: burn(d.milestones[0].burnup),
			pulse: (d.pulse.days as number[]).map((v, i) => [day(first + i * 86_400_000), n(v)]),
			speed: ['issue', 'pr', 'goal'].map((k) => (d.speed[k]?.points ?? []).map(Number) as number[])
		};
	});

test('a tap on each chart shows its numbers, and its table holds them all', async ({ page }) => {
	test.setTimeout(150_000);
	await seed(page);
	await page.goto('/overview?part=charts');
	await expect(page.getByRole('slider').first()).toBeVisible();
	const d = await answered(page);

	/** Taps the chart: the point's numbers show under it, as its row in the table has them. */
	const tapped = async (chart: string) => {
		const card = section(page, chart);
		const plot = card.getByRole('slider');
		await expect(card.getByTestId('chart-words')).toHaveText('Tap the chart for its numbers.');
		await plot.tap();
		await expect(card.getByTestId('chart-words')).not.toHaveText('Tap the chart for its numbers.');
		const said = await card.getByTestId('chart-words').textContent();
		await expect(plot).toHaveAttribute('aria-valuetext', said!);
		const cells = (await table(page, chart))[Number(await plot.getAttribute('aria-valuenow'))];
		for (const cell of cells) if (cell) expect(said!.replace(/^No events/, '0 events'), chart).toContain(cell);
	};
	const pick = (chart: string, label: string, option: string) => section(page, chart).getByRole('combobox', { name: label }).selectOption({ label: option });

	expect(await table(page, 'Throughput')).toEqual(d.day);
	await tapped('Throughput');
	await pick('Throughput', 'Throughput per', 'Weekly');
	expect(await table(page, 'Throughput')).toEqual(d.week);
	await tapped('Throughput');

	for (const [option, rows] of [['State', d.state], ['Lane', d.lane], ['Milestone', d.milestone]] as const) {
		await pick('Breakdown', 'Breakdown by', option);
		expect(await table(page, 'Breakdown')).toEqual(rows);
	}
	await tapped('Breakdown');

	// The milestone's days run on to its due day, which is marked.
	await expect(section(page, 'Milestone burnup').getByRole('combobox', { name: 'Milestone' })).toHaveValue(/\d+/);
	const ahead = await table(page, 'Milestone burnup');
	expect(ahead.slice(0, d.first.length)).toEqual(d.first);
	expect(ahead.length).toBeGreaterThan(d.first.length);
	expect(ahead.at(-1)![0]).toMatch(/\(Due .*\)$/);
	await tapped('Milestone burnup');

	expect(d.pulse.length).toBeGreaterThan(360);
	expect(await table(page, 'Pulse')).toEqual(d.pulse);
	await tapped('Pulse');

	for (const [i, chart] of ['Issue: opened to closed', 'PR: opened to merged', 'Goal: setup to its PR'].entries()) {
		const rows = await table(page, chart);
		expect(rows.map(([at]) => at)).toEqual(d.pulse.slice(-30).map(([at]) => at));
		expect(rows.map(([, took]) => took !== 'none')).toEqual(d.speed[i].map((ms) => ms > 0));
		await tapped(chart);
	}

	for (const weeks of [2, 12, 4]) {
		await pick('Burnup', 'Burnup range', `${weeks} weeks`);
		expect(await table(page, 'Burnup')).toEqual(d.burnup.slice(-7 * weeks));
	}
	await tapped('Burnup');
	// The keys go from a point to the next.
	await section(page, 'Burnup').getByRole('slider').press('End');
	await expect(section(page, 'Burnup').getByTestId('chart-words')).toHaveText(`${d.burnup.at(-1)![0]} · Scope ${d.burnup.at(-1)![1]} · Done ${d.burnup.at(-1)![2]}`);
	await fits(page, 'the charts, every table open');

	// Activity: a tap opens the issue, or what the event is about.
	await part(page, 'Activity').tap();
	const issue = section(page, 'Recent issues').getByRole('link', { name: /Alpha high/ });
	await issue.tap();
	await expect(title(page)).toHaveText('Alpha high');
	await back(page).tap();
	await expect(part(page, 'Activity')).toHaveAttribute('aria-current', 'page');
	const event = section(page, 'Activity').getByTestId('activity').first();
	await expect(event).toContainText(/ (issue|goal|PR of) · \d+[smh] ago/);
	const about = (await event.getByRole('link').getAttribute('href'))!;
	expect(about).toMatch(/^\/local\/(issue|goal)\?id=/);
	await event.getByRole('link').tap();
	await expect(page).toHaveURL(about);
	await expect(title(page)).not.toHaveText('Overview');
});
