import { expect, test } from './anvil.ts';
import { combobox } from './combobox.ts';
import type { Page } from '@playwright/test';
import { basename } from 'node:path';
import { api, fake, repo, setCommands, setUpGoal } from './goal.ts';

// Lanes on the Goals board (initiatives are first-class, group 1): the reader makes, renames, writes
// the goal of, reorders (by drag and by keyboard), archives and restores a repository's lanes, and each row shows its
// goal's first line, done of total, its age and its lead time.

const laneId = async (page: Page, cwd: string, name: string): Promise<string> =>
	((await (await api(page, 'IssueService/ListLanes', { cwd, archived: true })).json()).lanes as { id: string; name: string }[]).find((l) => l.name === name)!.id;

test('the reader manages lanes on the board and sees their progress', async ({ page }) => {
	const dir = repo();
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		const issue = async (title: string) =>
			(await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title, body: 'B.' })).json()).issue.id as string;
		const shipping = await issue('Ship the lanes');
		const tidy = await issue('Keep the board tidy');

		await page.goto('/issues');
		const swimlane = page.locator(`[id="${dir}"]`);
		const names = swimlane.getByTestId('lane-name');
		const row = (name: string) => swimlane.getByTestId('lane-row').filter({ has: page.getByTestId('lane-name').getByText(name, { exact: true }) });
		const newLane = async (name: string) => {
			await swimlane.getByTestId('new-lane').click();
			await swimlane.getByLabel('New lane name').fill(name);
			await swimlane.getByRole('button', { name: 'Save' }).click();
		};

		// Made at the end, before No lane; a taken name is refused with the reason.
		await newLane('Alpha');
		await expect(names).toHaveText(['Alpha', 'No lane']);
		await newLane('Beta');
		await expect(names).toHaveText(['Alpha', 'Beta', 'No lane']);
		await newLane('alpha');
		await expect(page.getByText('This repository has a lane "alpha" already.')).toBeVisible();
		await swimlane.getByRole('button', { name: 'Cancel' }).click();

		// Renamed and given a goal from the row's menu: the goal's first line shows on the row.
		await swimlane.getByRole('button', { name: 'Lane actions: Beta' }).click();
		await page.getByRole('menuitem', { name: 'Rename' }).click();
		await swimlane.getByLabel('Lane name', { exact: true }).fill('Second');
		await swimlane.getByRole('button', { name: 'Save' }).click();
		await expect(names).toHaveText(['Alpha', 'Second', 'No lane']);
		await swimlane.getByRole('button', { name: 'Lane actions: Alpha' }).click();
		await page.getByRole('menuitem', { name: 'Goal' }).click();
		await swimlane.getByLabel('Lane goal (markdown)').fill('# Ship lanes\n\nEvery lane managed on the board.');
		await swimlane.getByRole('button', { name: 'Save' }).click();
		await expect(row('Alpha').getByTestId('lane-goal')).toHaveText('Ship lanes');

		// Reordered by drag, then by keyboard; the order survives a reload.
		await row('Second').dragTo(row('Alpha'));
		await expect(names).toHaveText(['Second', 'Alpha', 'No lane']);
		await row('Second').focus();
		await page.keyboard.press('Alt+ArrowDown');
		await expect(names).toHaveText(['Alpha', 'Second', 'No lane']);
		await row('Second').focus();
		await page.keyboard.press('Alt+ArrowUp');
		await expect(names).toHaveText(['Second', 'Alpha', 'No lane']);
		await page.reload();
		await expect(names).toHaveText(['Second', 'Alpha', 'No lane']);

		// An archive waits for the lane's open issues, counted.
		expect((await api(page, 'IssueService/SetIssueLane', { id: shipping, laneId: await laneId(page, added.path, 'Alpha') })).ok()).toBe(true);
		await page.reload();
		await expect(row('Alpha').getByTestId('lane-progress')).toHaveText('0 of 1');
		await swimlane.getByRole('button', { name: 'Lane actions: Alpha' }).click();
		await page.getByRole('menuitem', { name: 'Archive' }).click();
		await expect(page.getByText('Alpha has 1 open issue: close or park it first.')).toBeVisible();
		await expect(names).toHaveText(['Second', 'Alpha', 'No lane']);

		// Done of total, age and lead time once its issue is closed.
		expect((await api(page, 'IssueService/SetIssueState', { id: shipping, state: 'closed', evidenceKind: 'note', evidence: 'Shipped.' })).ok()).toBe(true);
		await page.reload();
		await expect(row('Alpha').getByTestId('lane-progress')).toHaveText('1 of 1');
		await expect(row('Alpha').getByTestId('lane-age')).toHaveText(/^\d+[smhd] old$/);
		await expect(row('Alpha').getByTestId('lane-lead')).toHaveText(/^lead \d+[smhd]$/);

		// Archived: off the board and out of another issue's lane picker (its own issue still shows it as its lane),
		// listed in Archived lanes.
		await swimlane.getByRole('button', { name: 'Lane actions: Alpha' }).click();
		// The menu stays, and the choice spins in it, until it is done.
		let release!: () => void;
		const held = new Promise<void>((r) => (release = r));
		await page.route('**/anvil.v1.IssueService/ArchiveLane', async (route) => (await held, await route.continue()), { times: 1 });
		await page.getByRole('menuitem', { name: 'Archive' }).click();
		await expect(page.getByRole('menuitem', { name: 'Archive' })).toHaveAttribute('aria-busy', 'true');
		release();
		await expect(page.getByRole('menu')).toHaveCount(0);
		await expect(names).toHaveText(['Second', 'No lane']);
		const archived = swimlane.getByTestId('archived-lanes');
		await archived.locator('summary').click();
		await expect(archived.getByTestId('archived-lane')).toContainText(['Alpha']);
		await page.goto(`/local/issue?id=${tidy}`);
		await combobox(page, 'Lane').click();
		await expect(page.getByRole('option', { name: 'Second', exact: true })).toBeVisible();
		await expect(page.getByRole('option', { name: 'Alpha', exact: true })).toHaveCount(0);
		await page.keyboard.press('Escape');

		// Restored at the end.
		await page.goto('/issues');
		await archived.locator('summary').click();
		await archived.getByRole('button', { name: 'Restore' }).click();
		await expect(names).toHaveText(['Second', 'Alpha', 'No lane']);
		await expect(swimlane.getByTestId('archived-lanes')).toHaveCount(0);
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test("a folded lane's menu and form open and leave it folded", async ({ page }) => {
	const dir = repo();
	try {
		await api(page, 'LocalService/AddRepo', { path: dir });
		await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Something to do', body: 'B.' });
		await api(page, 'IssueService/CreateLane', { cwd: dir, name: 'In the list' });
		await page.goto('/issues');
		const swimlane = page.locator(`[id="${dir}"]`);
		const lane = (name: string) => swimlane.getByTestId('initiative').filter({ has: page.getByTestId('lane-name').getByText(name, { exact: true }) });

		for (const [view, from, to] of [['List', 'In the list', 'On the board'], ['Board', 'On the board', 'Done with']]) {
			await page.getByRole('button', { name: view, exact: true }).click();
			await lane(from).getByTestId('lane-progress').click();
			await expect(lane(from)).not.toHaveAttribute('open');
			await swimlane.getByRole('button', { name: `Lane actions: ${from}` }).click();
			await page.getByRole('menuitem', { name: 'Rename' }).click();
			const name = swimlane.getByLabel('Lane name', { exact: true });
			await expect(name).toBeVisible();
			await expect(lane(from)).not.toHaveAttribute('open');
			// A refused name leaves the fold as it was too.
			await name.fill(' ');
			await swimlane.getByRole('button', { name: 'Save' }).click();
			await expect(page.getByRole('alert')).toBeVisible();
			await expect(lane(from)).not.toHaveAttribute('open');
			await name.fill(` ${to} `);
			await swimlane.getByRole('button', { name: 'Save' }).click();
			await expect(lane(to)).toBeVisible();
			await expect(name).toHaveCount(0);
			await expect(lane(to)).not.toHaveAttribute('open');
		}
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('New lane on a folded repository opens it', async ({ page }) => {
	const dir = repo();
	try {
		await api(page, 'LocalService/AddRepo', { path: dir });
		await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Something to do', body: 'B.' });
		await page.goto('/issues');
		const swimlane = page.locator(`[id="${dir}"]`);
		await swimlane.getByText(dir, { exact: true }).click();
		await expect(swimlane).not.toHaveAttribute('open');
		await swimlane.getByTestId('new-lane').click();
		await swimlane.getByLabel('New lane name').fill('Made here');
		await swimlane.getByRole('button', { name: 'Save' }).click();
		await expect(swimlane.getByTestId('lane-name').getByText('Made here', { exact: true })).toBeVisible();
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('Issues › Ready for work: what to queue, what needs a goal, and what is queued, never one in progress', async ({ page }) => {
	const dir = repo();
	const queued: string[] = [];
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		const made = async (title: string, type: string) => {
			const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type, title, body: 'B.' })).json()).issue.id as string;
			expect((await api(page, 'IssueService/SetIssueReady', { id, ready: true })).ok()).toBe(true);
			return id;
		};
		const first = await made('Bug queued first', 'bug');
		const second = await made('Bug to queue', 'bug');
		await made('Work without a goal', 'work');
		const started = await made('Started already', 'work');
		expect((await api(page, 'IssueService/SetIssueState', { id: started, state: 'in_progress' })).ok()).toBe(true);
		queued.push(first);
		expect((await api(page, 'WorkService/AddWork', { issueId: first, oneShot: true })).ok()).toBe(true);

		await page.goto('/issues');
		const tab = page.getByRole('tab', { name: /^Ready for work/ });
		await tab.click();
		// Earlier tests' issues can be here too: a row names its repository.
		const group = (name: string) => page.getByRole('region', { name }).getByTestId('board-card');
		const mine = (name: string) => group(name).filter({ hasText: `${basename(dir)} · ` });
		const count = async () => Number((await tab.textContent())?.match(/\d+/)?.[0] ?? 0);
		await expect(mine('Ready to queue')).toHaveText([/Bug to queue/]);
		await expect(mine('Needs a goal first')).toHaveText([/Work without a goal/]);
		await expect(mine('Needs a goal first').getByRole('link', { name: 'Set up its goal' })).toBeVisible();
		await expect(mine('Already queued')).toHaveText([/Bug queued first/]);
		await expect(mine('Already queued')).toContainText('Next in the queue');
		await expect(mine('Already queued').getByTestId('queued-agent')).toHaveText("No agent picked: the pool's turn");
		await expect(page.getByTestId('board-card').filter({ hasText: 'Started already' })).toHaveCount(0);
		// The tab counts only what the reader can queue.
		await expect.poll(count).toBe(await group('Ready to queue').count());

		// Queued from its row: it takes its place behind the first, with no reload.
		queued.push(second);
		await mine('Ready to queue').getByRole('button', { name: 'Queue as one-shot' }).click();
		await expect(mine('Already queued')).toHaveText([/Bug queued first/, /Bug to queue/]);
		await expect(mine('Already queued').last()).toContainText('Number 2 in the queue');
		await expect(mine('Ready to queue')).toHaveCount(0);
		await expect.poll(count).toBe(await group('Ready to queue').count());
	} finally {
		for (const issueId of queued) await api(page, 'WorkService/RemoveWork', { issueId });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('Issues › Ready for work shows an approved goal before its issue is marked ready, then queues it', async ({ page }) => {
	test.setTimeout(150_000);
	await setCommands(page, fake);
	const dir = repo();
	const sessions: string[] = [];
	let issueId = '';
	try {
		await setUpGoal(page, dir, sessions);
		const id = new URL(page.url()).searchParams.get('id')!;
		issueId = (await (await api(page, 'GoalService/GetGoal', { id })).json()).goal.issueId;
		expect((await api(page, 'IssueService/SetIssueReady', { id: issueId, ready: false })).ok()).toBe(true);

		await page.goto('/issues');
		await page.getByRole('tab', { name: /^Ready for work/ }).click();
		const mine = (name: string) => page.getByRole('region', { name }).getByTestId('board-card').filter({ hasText: `${basename(dir)} · ` });
		await expect(mine('Ready to queue')).toHaveCount(1);
		await expect(mine('Ready to queue').getByRole('button', { name: 'Queue', exact: true })).toHaveCount(0);
		await mine('Ready to queue').getByRole('button', { name: 'Mark ready for work' }).click();
		await mine('Ready to queue').getByRole('button', { name: 'Queue', exact: true }).click();
		await expect(mine('Already queued').getByTestId('queued-agent')).toHaveText("Claude Code · its default model (its goal's)");
		await expect(mine('Ready to queue')).toHaveCount(0);
	} finally {
		if (issueId) await api(page, 'WorkService/RemoveWork', { issueId });
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test("Issues › Done reaches issues finished more than 14 days ago through their lane's Show all", async ({ page }) => {
	const dir = repo();
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title: 'Finished long ago', body: 'B.' })).json()).issue.id as string;
		expect((await api(page, 'IssueService/SetIssueState', { id, state: 'closed', evidenceKind: 'note', evidence: 'Done.' })).ok()).toBe(true);
		// Three weeks on, the page's clock says: the issue is past the Done tab's 14 days.
		await page.clock.install({ time: new Date(Date.now() + 21 * 86_400_000) });
		await page.goto('/issues');
		await page.getByRole('tab', { name: /^Done/ }).click();
		const swimlane = page.locator(`[id="${dir}"]`);
		const card = swimlane.getByTestId('board-card').filter({ hasText: 'Finished long ago' });
		await expect(card).toHaveCount(0);
		await swimlane.getByRole('button', { name: 'Show all (1 older)' }).click();
		await expect(card).toBeVisible();
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('Issues shows three cards a lane, then three more or all, in the list and on the board', async ({ page }) => {
	const dir = repo();
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		for (let n = 1; n <= 7; n++) await api(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title: `Piece ${n}`, body: 'B.' });
		const shelved = (await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'idea', title: 'Shelved piece', body: 'B.' })).json()).issue.id as string;
		expect((await api(page, 'IssueService/SetIssueState', { id: shelved, state: 'parked', reason: 'Later.' })).ok()).toBe(true);
		await page.goto('/issues');
		const swimlane = page.locator(`[id="${dir}"]`);
		const cards = swimlane.getByTestId('board-card');

		// The list, Open: three, then three more, then all.
		await expect(page.getByRole('tab', { name: /^Open/ })).toHaveAttribute('aria-selected', 'true');
		await expect(cards).toHaveCount(3);
		await swimlane.getByRole('button', { name: 'Show 3 more' }).click();
		await expect(cards).toHaveCount(6);
		await swimlane.getByRole('button', { name: 'Show all (7)' }).click();
		await expect(cards).toHaveCount(7);
		await expect(swimlane.getByRole('button', { name: /^Show/ })).toHaveCount(0);

		// Fold all folds this tab's lanes; another tab still shows what it filters.
		await page.getByRole('button', { name: 'Fold all', exact: true }).click();
		await expect(cards.filter({ hasText: 'Piece 1' })).toBeHidden();
		await page.getByRole('tab', { name: /^Parked/ }).click();
		await expect(cards.filter({ hasText: 'Shelved piece' })).toBeVisible();
		await page.getByRole('tab', { name: /^Open/ }).click();
		await expect(cards.filter({ hasText: 'Piece 1' })).toBeHidden();
		await page.getByRole('button', { name: 'Unfold all' }).click();
		await expect(cards.filter({ hasText: 'Piece 1' })).toBeVisible();

		// The board, picked and remembered: the Inbox column starts at three too.
		await page.getByRole('button', { name: 'Board', exact: true }).click();
		await page.reload();
		await expect(page.getByRole('button', { name: 'Board', exact: true })).toHaveAttribute('aria-pressed', 'true');
		await expect(cards).toHaveCount(3);
		await swimlane.getByRole('button', { name: 'Show all (7)' }).click();
		await expect(cards).toHaveCount(7);
		// Parked cards wait behind the lane's "1 parked", not in a row of their own.
		await expect(cards.filter({ hasText: 'Shelved piece' })).toHaveCount(0);
		await swimlane.getByRole('button', { name: '1 parked' }).click();
		await expect(cards.filter({ hasText: 'Shelved piece' })).toBeVisible();
		await swimlane.getByRole('button', { name: '1 parked' }).click();
		await expect(cards.filter({ hasText: 'Shelved piece' })).toHaveCount(0);
		await page.getByRole('button', { name: 'List', exact: true }).click();
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});
