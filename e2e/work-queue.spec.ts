// The work queue (goal "A work queue…", group 2): an issue's page queues it (Queue at the end, Queue next at the
// front); the Work queue page shows each repository's queue in order, live, and moves and removes items.
import { expect, test } from './anvil.ts';
import { toSessionPage } from './dock.ts';
import { api, fake, repo, say, screen, setCommands, setUpGoal } from './goal.ts';
import { basename } from 'node:path';

test('Queue and Queue next on the issue page; the Work queue page keeps the order, moves and removes', async ({ page }) => {
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	const dir = repo();
	const issue = async (title: string) => (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'x' })).json()).issue.id as string;
	const [first, second, urgent] = [await issue('Write the readme'), await issue('Add a licence'), await issue('Fix the build')];

	for (const [id, button] of [
		[first, 'Queue'],
		[second, 'Queue'],
		[urgent, 'Queue next']
	] as const) {
		await page.goto(`/local/issue?id=${id}`);
		await page.getByRole('button', { name: button, exact: true }).click();
	}
	// The urgent one went to the front: the issue page says where it is.
	await expect(page.getByTestId('queued')).toHaveText('Queued: next in its repository');

	await page.getByRole('link', { name: 'Work queue' }).click();
	const items = page.getByTestId('work-item');
	await expect(items).toHaveText([/Fix the build/, /Write the readme/, /Add a licence/]);
	await page.getByRole('button', { name: 'Move Add a licence up' }).click();
	await expect(items).toHaveText([/Fix the build/, /Add a licence/, /Write the readme/]);
	await page.getByRole('button', { name: 'Remove Fix the build from the queue' }).click();
	await expect(items).toHaveText([/Add a licence/, /Write the readme/]);
	await expect(page.getByRole('button', { name: 'Move Add a licence up' })).toBeDisabled();

	// A queued issue can't be queued again; a removed one can.
	await page.goto(`/local/issue?id=${first}`);
	await expect(page.getByTestId('queued')).toHaveText('Queued: number 2 in its repository');
	await page.goto(`/local/issue?id=${urgent}`);
	await expect(page.getByRole('button', { name: 'Queue next' })).toBeVisible();
	expect(errors).toEqual([]);
});

test('a dropped queue stream shows its error only until it reconnects', async ({ page }) => {
	let dropped = false;
	await page.route('**/anvil.v1.WorkService/WatchWork', (route) => {
		if (dropped) return route.fallback();
		dropped = true;
		return route.abort();
	});
	await page.goto('/work');
	// The first test left two issues queued: they arrive once the stream reconnects.
	await expect(page.getByTestId('work-item')).toHaveCount(2);
	await expect(page.getByRole('alert')).toHaveCount(0);
});

test('Follow-up on a goal page: its saved issue goes to the head of the repository\'s queue', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	await setUpGoal(page, dir, []);
	// Something already waits in this repository's queue.
	const waiting = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Waiting already', body: 'x' })).json()).issue.id as string;
	await api(page, 'WorkService/AddWork', { issueId: waiting });

	await page.getByRole('button', { name: 'Follow-up' }).click();
	await toSessionPage(page);
	await expect(screen(page)).toContainText('ready');
	await say(page, 'propose Tidy the follow-up');
	await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
	const approved = page.getByRole('complementary', { name: 'Approved issue' });
	await approved.getByRole('button', { name: 'Save' }).click();
	await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil, not filed.');

	await page.goto('/work');
	const queue = page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('work-item');
	await expect(queue).toHaveText([/Tidy the follow-up/, /Waiting already/]);
});

test('Queue as one-shot on the issue page: the queue says so', async ({ page }) => {
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Fix a typo', body: 'x' })).json()).issue.id as string;
	await page.goto(`/local/issue?id=${id}`);
	await page.getByRole('button', { name: 'Queue as one-shot' }).click();
	await expect(page.getByTestId('queued')).toHaveText('Queued: next in its repository, as a one-shot');
	await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test('Orchestrate on the Goals page: refused with no point of contact, then on and off for its repository', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Tidy the board', body: 'x' });
	await page.goto('/goals');
	const lane = page.getByTestId('swimlane').filter({ hasText: basename(dir) });
	await lane.getByRole('button', { name: 'Orchestrate', exact: true }).click();
	await expect(page.getByRole('alert')).toContainText('point of contact');

	// Through the Settings page, which keeps the fake CLI commands (no real CLI starts).
	await page.goto('/?section=terminals');
	await page.getByRole('combobox', { name: 'Point of contact' }).click();
	await page.getByRole('option', { name: 'Claude Code' }).click();
	await page.getByRole('switch', { name: 'Point of contact answers everything' }).check();
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	await page.goto('/goals');
	await lane.getByRole('button', { name: 'Orchestrate', exact: true }).click();
	await expect(lane.getByTestId('orchestrating')).toHaveText('Orchestrating · 0 of 6 queued');
	await lane.getByRole('button', { name: 'Stop orchestrating' }).click();
	await expect(lane.getByRole('button', { name: 'Orchestrate', exact: true })).toBeVisible();
	await expect(lane.getByTestId('orchestrating')).toHaveCount(0);
});

test('"merges PRs" in Settings, and the queue\'s "I merge this one" mark when adding and on the queued item', async ({ page }) => {
	await setCommands(page, fake);
	await page.goto('/?section=terminals');
	await page.getByRole('combobox', { name: 'Point of contact' }).click();
	await page.getByRole('option', { name: 'Claude Code' }).click();
	const merges = page.getByRole('switch', { name: 'Point of contact merges PRs' });
	await page.getByRole('switch', { name: 'Point of contact answers everything' }).uncheck();
	await expect(merges).toBeDisabled();
	await page.getByRole('switch', { name: 'Point of contact answers everything' }).check();
	await merges.check();
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	await page.reload();
	await expect(page.getByRole('switch', { name: 'Point of contact merges PRs' })).toBeChecked();

	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Mine to merge', body: 'x' })).json()).issue.id as string;
	await page.goto(`/local/issue?id=${id}`);
	await page.getByRole('checkbox', { name: 'I merge this one' }).check();
	await page.getByRole('button', { name: 'Queue', exact: true }).click();
	await expect(page.getByTestId('queued')).toBeVisible();
	const mark = page.getByRole('checkbox', { name: 'I merge this one' });
	await page.reload();
	await expect(mark).toBeChecked();
	// Edited on the queued item: kept by the server, as a reload shows.
	for (const on of [false, true]) {
		const saved = page.waitForResponse('**/anvil.v1.WorkService/SetWorkMerge');
		await mark.setChecked(on);
		expect((await saved).ok()).toBe(true);
		await page.reload();
		await expect(mark).toBeChecked({ checked: on });
	}
	await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test('"Since you left" on the Work page: an item that runs, then the same item done, with no PR yet', async ({ page }) => {
	test.setTimeout(60_000);
	await setCommands(page, fake);
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Overnight item', body: 'x' })).json()).issue.id as string;
	// A goal set up already: the queue adopts it, with no agent of its own.
	const setup = await (await api(page, 'GoalService/StartSetup', { issueId: id, kind: 'claude' })).json();
	await api(page, 'WorkService/AddWork', { issueId: id });

	await page.goto('/work');
	const since = page.getByRole('region', { name: 'Since you left' });
	const item = since.getByTestId('since-item').filter({ hasText: 'Overnight item' });
	await expect(item).toContainText('running');
	await expect(item).toContainText('no PR');

	// Its goal stops: the item leaves the queue, and the report says why in plain words, live.
	await api(page, 'TerminalService/CancelSession', { id: setup.sessionId });
	await expect(item).toContainText('setup cancelled', { timeout: 15_000 });
	await expect(page.getByTestId('work-item').filter({ hasText: 'Overnight item' })).toHaveCount(0);
});

// Last in its file: it sets two agents, which would start the earlier tests' queued items.
test('an ahead setup: its session is in the dock, its facts accepted show on the Work queue, and at its turn a new session writes the plan', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const agent = { kind: 'AGENT_KIND_CLAUDE', model: '' };
	const agents = async (list: object[]) => {
		const r = await api(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: list } } });
		expect(r.ok()).toBe(true);
	};
	// The earlier tests' queued items leave first: with agents set, they would take them.
	await page.goto('/work');
	await expect(page.getByTestId('work-repository').or(page.getByText('Nothing queued')).first()).toBeVisible();
	const remove = page.getByRole('button', { name: /^Remove .* from the queue$/ });
	for (let n = await remove.count(); n > 0; n--) {
		await remove.first().click();
		await expect(remove).toHaveCount(n - 1);
	}
	await agents([agent, agent]);
	try {
		const dir = repo();
		const issue = async (title: string) => (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'x' })).json()).issue.id as string;
		const [first, second] = [await issue('Runs now'), await issue('Set up ahead')];
		await api(page, 'WorkService/AddWork', { issueId: first });
		await api(page, 'WorkService/AddWork', { issueId: second });

		await page.goto('/work');
		const ahead = page.getByTestId('work-item').filter({ hasText: 'Set up ahead' });
		await expect(ahead).toContainText('setting up', { timeout: 15_000 });
		await ahead.getByRole('link', { name: 'Goal' }).click();
		await page.getByRole('button', { name: 'Open the setup session' }).click();
		// Beside the running goal's setup, in the dock's running sessions.
		const tabs = page.getByRole('tablist', { name: 'Running sessions' });
		await expect(tabs.locator('[title*="goal setup"]')).toHaveCount(2);

		const aheadSession = await toSessionPage(page);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		await facts.getByRole('button', { name: 'Accept all' }).click();
		await facts.getByRole('button', { name: 'Accept facts' }).click();
		await expect(screen(page)).toContainText('answer: accepted');
		// Accepted, the ahead session ends itself.
		await expect(page.getByRole('status').filter({ hasText: /^Closed/ })).toBeVisible();

		await page.goto('/work');
		await expect(ahead).toContainText('facts accepted');
		await ahead.getByRole('link', { name: 'Goal' }).click();
		await expect(page.getByTestId('goal-state')).toHaveText('facts accepted');

		// Its turn: the running goal stops, and a new setup session writes the plan from the accepted facts.
		const goals = (await (await api(page, 'GoalService/ListGoals', {})).json()).goals as { issueId: string; sessionId: string }[];
		await api(page, 'TerminalService/CancelSession', { id: goals.find((g) => g.issueId === first)!.sessionId });
		await page.goto('/work');
		await expect(ahead).toContainText('running', { timeout: 15_000 });
		await ahead.getByRole('link', { name: 'Goal' }).click();
		await page.getByRole('button', { name: 'Open the setup session' }).click();
		expect(await toSessionPage(page)).not.toBe(aheadSession);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'plan plan.md');
		await page.getByRole('region', { name: 'Proposed plan' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: /^Closed/ })).toBeVisible();
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(page.getByTestId('goal-state')).toHaveText('ready');
	} finally {
		await agents([]);
	}
});
