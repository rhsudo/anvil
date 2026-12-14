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
