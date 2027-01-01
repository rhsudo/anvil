import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { basename, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { choose, combobox } from './combobox.ts';
import { api, repo } from './goal.ts';

// Milestones (ANVIL-429): Anvil's own, no repository's. Set on an issue's page; the Issues page's second tab draws the
// same list and board with the milestones as the lanes.

const call = async (page: Page, method: string, data: object) => {
	const r = await api(page, method, data);
	expect(r.ok(), `${method}: ${await r.text()}`).toBe(true);
	return r.json();
};
const milestone = async (page: Page, name: string): Promise<string> => (await call(page, 'IssueService/CreateMilestone', { name })).milestone.id;
const update = (page: Page, id: string, change: object) => call(page, 'IssueService/UpdateMilestone', { id, ...change });
const issue = async (page: Page, cwd: string, title: string, milestoneId = '0', type = 'work'): Promise<string> => {
	const { id } = (await call(page, 'IssueService/CreateIssue', { cwd, type, title, body: 'B.' })).issue;
	await call(page, 'IssueService/SetIssueMilestone', { id, milestoneId });
	return id;
};
const close = (page: Page, id: string) => call(page, 'IssueService/SetIssueState', { id, state: 'closed', evidenceKind: 'note', evidence: 'Done.' });
/** As if the issue last changed a month ago: past the 14 days the Done tab shows. */
function aged(id: string) {
	const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
	try {
		db.prepare('UPDATE issues SET updated_ms = ? WHERE id = ?').run(Date.now() - 30 * 86_400_000, id);
	} finally {
		db.close();
	}
}
const added = async (page: Page) => {
	const dir = repo();
	await call(page, 'LocalService/AddRepo', { path: dir });
	return dir;
};
/** Archives what earlier tests left: the Milestones tab shows every repository's issues. */
const clear = async (page: Page) => {
	for (const i of (await call(page, 'IssueService/ListIssues', {})).issues ?? []) await call(page, 'IssueService/ArchiveIssue', { id: i.id });
};

const tab = (page: Page, name: string) => page.getByRole('tab', { name, exact: true });
const group = (page: Page, name: string) => page.getByTestId('initiative').filter({ has: page.getByTestId('lane-name').getByText(name, { exact: true }) });
const names = (page: Page) => page.getByTestId('lane-name');
const cards = (page: Page) => page.getByTestId('board-card');
async function milestonesTab(page: Page) {
	await page.goto('/issues');
	await tab(page, 'Milestones').click();
}
/** An action in a milestone's menu. */
async function menu(page: Page, name: string, action: string) {
	await page.getByRole('button', { name: `Milestone actions: ${name}` }).click();
	await page.getByRole('menuitem', { name: action, exact: true }).click();
}

test('the issue page sets and clears its milestone and its history says so', async ({ page }) => {
	const dir = await added(page);
	await milestone(page, 'Picked');
	await milestone(page, 'Other');
	const id = await issue(page, dir, 'Pick me one');
	await call(page, 'IssueService/SetIssueReady', { id, ready: false });
	await page.goto(`/local/issue?id=${id}`);
	await expect(combobox(page, 'Milestone')).toHaveText(/No milestone/);
	await combobox(page, 'Milestone').click();
	await expect(page.getByRole('option')).toHaveText([/No milestone/, /Picked/, /Other/]);
	await page.getByRole('option', { name: 'Picked', exact: true }).click();
	await expect(page.getByText('milestone none → Picked')).toBeVisible();
	await page.reload();
	await expect(combobox(page, 'Milestone')).toHaveText(/Picked/);
	await choose(page, 'Milestone', 'No milestone');
	await expect(page.getByText('milestone Picked → none')).toBeVisible();
	expect((await call(page, 'IssueService/GetIssue', { id })).issue.ready ?? false).toBe(false);
});

test('the Issues page switches between Initiatives and Milestones and remembers the pick', async ({ page }) => {
	await clear(page);
	const dir = await added(page);
	await call(page, 'IssueService/CreateLane', { cwd: dir, name: 'A lane' });
	await issue(page, dir, 'In both');
	await page.goto('/issues');
	await expect(tab(page, 'Initiatives')).toHaveAttribute('aria-selected', 'true');
	const swimlane = page.locator(`[id="${dir}"]`);
	await expect(swimlane.getByTestId('lane-name')).toHaveText(['A lane', 'No lane']);
	await expect(swimlane.getByTestId('issue-place')).toHaveCount(0);

	await tab(page, 'Milestones').click();
	await expect(names(page).filter({ hasText: 'A lane' })).toHaveCount(0);
	await expect(names(page).last()).toHaveText('No milestone');
	await page.reload();
	await expect(tab(page, 'Milestones')).toHaveAttribute('aria-selected', 'true');
	await expect(names(page).last()).toHaveText('No milestone');

	// Each tab keeps its own folds.
	await page.getByRole('button', { name: 'Fold all', exact: true }).click();
	await expect(cards(page)).toBeHidden();
	await tab(page, 'Initiatives').click();
	await expect(cards(page)).toBeVisible();
	await page.getByRole('button', { name: 'Unfold all' }).click();
	await tab(page, 'Milestones').click();
	await expect(cards(page)).toBeHidden();
	await page.getByRole('button', { name: 'Unfold all' }).click();
	await expect(cards(page)).toBeVisible();

	// Initiatives still makes and archives lanes.
	await tab(page, 'Initiatives').click();
	await swimlane.getByRole('button', { name: 'Lane actions: A lane' }).click();
	await page.getByRole('menuitem', { name: 'Archive' }).click();
	await expect(swimlane.getByTestId('lane-name')).toHaveText(['No lane']);
});

test('the Milestones tab groups issues of two repositories by milestone, in the list and on the board', async ({ page }) => {
	await clear(page);
	const [here, there] = [await added(page), await added(page)];
	const [late, soon] = [await milestone(page, 'Late'), await milestone(page, 'Soon')];
	await update(page, soon, { position: 0 });
	await update(page, late, { position: 1 });
	const lane = (await call(page, 'IssueService/CreateLane', { cwd: here, name: 'Shelf' })).lane.id;
	const a = await issue(page, here, 'Here soon', soon, 'bug');
	await call(page, 'IssueService/SetIssueLane', { id: a, laneId: lane });
	await issue(page, there, 'Far soon', soon);
	await issue(page, there, 'Far late', late);
	await issue(page, here, 'Nowhere');
	const old = await issue(page, here, 'Shelved with its lane', soon);
	const gone = (await call(page, 'IssueService/CreateLane', { cwd: here, name: 'Gone' })).lane.id;
	await call(page, 'IssueService/SetIssueLane', { id: old, laneId: gone });
	await close(page, old);
	await call(page, 'IssueService/ArchiveLane', { id: gone });

	await milestonesTab(page);
	const grouped = async () => {
		await expect(names(page).nth(0)).toHaveText('Soon');
		await expect(names(page).nth(1)).toHaveText('Late');
		await expect(names(page).last()).toHaveText('No milestone');
		await expect(group(page, 'Soon').getByTestId('board-card')).toHaveCount(2);
		await expect(group(page, 'Soon').getByTestId('board-card').filter({ hasText: 'Here soon' }).getByTestId('issue-place')).toHaveText(`${basename(here)} · Shelf`);
		await expect(group(page, 'Soon').getByTestId('board-card').filter({ hasText: 'Far soon' }).getByTestId('issue-place')).toHaveText(`${basename(there)} · No lane`);
		await expect(group(page, 'Late').getByTestId('board-card')).toContainText(['Far late']);
		await expect(group(page, 'No milestone').getByTestId('board-card')).toContainText(['Nowhere']);
	};
	await grouped();
	await page.getByRole('button', { name: 'Board', exact: true }).click();
	await grouped();

	// The type filter and the search, on the board, then the list.
	const types = page.getByRole('group', { name: 'Type', exact: true });
	for (const view of ['Board', 'List']) {
		await page.getByRole('button', { name: view, exact: true }).click();
		await types.getByRole('button', { name: 'Bugs' }).click();
		await expect(cards(page)).toHaveText([/Here soon/]);
		await expect(names(page)).toHaveText(['Soon']);
		await types.getByRole('button', { name: 'Bugs' }).click();
		await page.getByLabel('Search issues').fill('far ');
		await expect(cards(page)).toHaveCount(2);
		await expect(names(page)).toHaveText(['Soon', 'Late']);
		await page.getByLabel('Search issues').fill('');
	}

	// The Done tab holds the issue of an archived lane here; Initiatives hides it with its lane.
	await page.getByRole('tab', { name: /^Done/ }).click();
	await expect(cards(page)).toHaveText([/Shelved with its lane/]);
	await tab(page, 'Initiatives').click();
	await expect(cards(page)).toHaveCount(0);
});

test('the reader makes and edits milestones on the Milestones tab', async ({ page }) => {
	await clear(page);
	await issue(page, await added(page), 'Something to do');
	await milestonesTab(page);
	const make = async (name: string) => {
		await page.getByRole('button', { name: 'New milestone' }).click();
		await page.getByLabel('New milestone name').fill(name);
		await page.getByRole('button', { name: 'Save', exact: true }).click();
	};
	const mine = names(page).filter({ hasText: /^M-/ });
	await make('M-first');
	await make('M-second');
	await expect(mine).toHaveText(['M-first', 'M-second']);
	await make('m-FIRST');
	await expect(page.getByText('There is a milestone "m-FIRST" already.')).toBeVisible();
	await page.getByRole('button', { name: 'Cancel', exact: true }).click();

	await menu(page, 'M-second', 'Rename');
	await page.getByLabel('Milestone name', { exact: true }).fill('M-renamed');
	await page.getByRole('button', { name: 'Save', exact: true }).click();
	await expect(mine).toHaveText(['M-first', 'M-renamed']);
	await menu(page, 'M-first', 'Goal');
	await page.getByLabel('Milestone goal (markdown)').fill('# Ship it\n\nMore.');
	await page.getByRole('button', { name: 'Save', exact: true }).click();
	await expect(group(page, 'M-first').getByTestId('lane-goal')).toHaveText('Ship it');

	const due = group(page, 'M-first').getByTestId('milestone-due');
	await expect(due).toHaveCount(0);
	await menu(page, 'M-first', 'Due date');
	// An empty date never saves: the menu clears it.
	await page.getByRole('button', { name: 'Save', exact: true }).click();
	await expect(page.getByLabel('Due date')).toBeVisible();
	await page.getByLabel('Due date').fill('2099-01-15');
	await page.getByRole('button', { name: 'Save', exact: true }).click();
	await expect(due).toHaveText(/due .*2099/);
	await menu(page, 'M-first', 'Clear due date');
	await expect(due).toHaveCount(0);

	// By drag, then by keyboard; kept over a reload.
	const row = (name: string) => group(page, name).getByTestId('lane-row');
	await row('M-renamed').dragTo(row('M-first'));
	await expect(mine).toHaveText(['M-renamed', 'M-first']);
	await row('M-renamed').focus();
	await page.keyboard.press('Alt+ArrowDown');
	await expect(mine).toHaveText(['M-first', 'M-renamed']);
	await row('M-renamed').focus();
	await page.keyboard.press('Alt+ArrowUp');
	await expect(mine).toHaveText(['M-renamed', 'M-first']);
	await page.reload();
	await expect(mine).toHaveText(['M-renamed', 'M-first']);
});

test("a folded milestone's menu and form open and leave it folded", async ({ page }) => {
	await clear(page);
	await milestone(page, 'F-list');
	await milestonesTab(page);
	for (const [view, from, to] of [['List', 'F-list', 'F-board'], ['Board', 'F-board', 'F-done']]) {
		await page.getByRole('button', { name: view, exact: true }).click();
		const folded = (name: string) => expect(group(page, name)).not.toHaveAttribute('open');
		const save = () => page.getByRole('button', { name: 'Save', exact: true }).click();
		await group(page, from).getByTestId('lane-progress').click();
		await folded(from);
		await menu(page, from, 'Rename');
		await page.getByLabel('Milestone name', { exact: true }).fill(to);
		await folded(from);
		await save();
		await expect(group(page, to)).toBeVisible();
		await folded(to);
		await menu(page, to, 'Goal');
		await page.getByLabel('Milestone goal (markdown)').fill(`Ship ${view}`);
		await save();
		await expect(group(page, to).getByTestId('lane-goal')).toHaveText(`Ship ${view}`);
		await menu(page, to, 'Due date');
		await page.getByLabel('Due date').fill(view === 'List' ? '2099-01-15' : '2098-01-15');
		await save();
		await expect(group(page, to).getByTestId('milestone-due')).toHaveText(view === 'List' ? /2099/ : /2098/);
		await folded(to);
	}
});

test('a milestone header shows done of total, its due date and when it is overdue', async ({ page }) => {
	await clear(page);
	const dir = await added(page);
	const id = await milestone(page, 'Dated');
	await update(page, id, { goal: '## The outcome\n\nMore.' });
	await update(page, id, { due: '2099-01-15' });
	const left = await issue(page, dir, 'Left to do', id);
	await close(page, await issue(page, dir, 'Finished', id));
	await call(page, 'IssueService/SetIssueState', { id: await issue(page, dir, 'Not now', id), state: 'parked', reason: 'Later.' });
	const header = group(page, 'Dated').getByTestId('lane-row');
	const due = header.getByTestId('milestone-due');
	await milestonesTab(page);
	await expect(header.getByTestId('lane-goal')).toHaveText('The outcome');
	await expect(header.getByTestId('lane-progress')).toHaveText('1 of 2');
	await expect(due).toHaveText(/^due .*15.*2099$/);

	// Its due day is over: overdue while an issue is open, and not once all are done.
	await page.clock.install({ time: new Date(2099, 0, 15, 12) });
	await page.reload();
	await expect(due).toHaveText(/^due /);
	await page.clock.setFixedTime(new Date(2099, 0, 16, 0, 1));
	await page.reload();
	await expect(due).toHaveText(/^overdue, due /);
	await close(page, left);
	await page.reload();
	await expect(header.getByTestId('lane-progress')).toHaveText('2 of 2');
	await expect(due).toHaveText(/^due /);
});

test('a finished milestone opens to its finished issues', async ({ page }) => {
	await clear(page);
	const dir = await added(page);
	const id = await milestone(page, 'Finished one');
	await issue(page, dir, 'Still open');
	const old = await issue(page, dir, 'Done long ago', id);
	await close(page, old);
	aged(old);
	for (const n of [1, 2, 3]) await close(page, await issue(page, dir, `All done ${n}`, id));
	await milestonesTab(page);
	const mine = group(page, 'Finished one');
	const own = mine.getByTestId('board-card');
	// The list's Open tab, then the board: three at first, the oldest last.
	for (const view of ['List', 'Board']) {
		await page.getByRole('button', { name: view, exact: true }).click();
		await expect(mine.getByTestId('lane-progress')).toHaveText('4 of 4');
		await expect(own).toHaveText([/All done 3/, /All done 2/, /All done 1/]);
		await mine.getByRole('button', { name: 'Show all (4)' }).click();
		await expect(own).toHaveCount(4);
		await expect(own.last()).toContainText('Done long ago');
		await expect(mine.getByRole('button', { name: 'Mark complete: Finished one' })).toBeVisible();
	}
	// Only a finished one has the button; an empty one doesn't.
	await milestone(page, 'Nothing yet');
	await page.reload();
	await expect(group(page, 'Nothing yet')).toBeVisible();
	await expect(page.getByRole('button', { name: /^Mark complete/ })).toHaveCount(1);
	await page.getByRole('button', { name: 'List', exact: true }).click();
	await page.getByRole('tab', { name: /^Done/ }).click();
	await expect(own).toHaveCount(3);
});

test('the reader completes a milestone, opens it and reopens it', async ({ page }) => {
	await clear(page);
	const dir = await added(page);
	const [first, second] = [await milestone(page, 'Ship one'), await milestone(page, 'Ship two')];
	const left = await issue(page, dir, 'Left to do', first);
	const old = await issue(page, dir, 'Done long ago', first);
	await close(page, old);
	aged(old);
	const later = await issue(page, dir, 'Not now', first);
	await call(page, 'IssueService/SetIssueState', { id: later, state: 'parked', reason: 'Later.' });
	await close(page, await issue(page, dir, 'In the second', second));
	const loose = await issue(page, dir, 'In none');
	await milestonesTab(page);

	// Refused while one is open, naming it; nothing moves.
	await menu(page, 'Ship one', 'Mark complete 1 open');
	await expect(page.getByRole('alert')).toHaveText('Ship one has 1 open issue: “Left to do”. Close or park it first.');
	const section = page.getByTestId('completed-milestones');
	await expect(section).toHaveCount(0);
	await close(page, left);
	await page.reload();
	// Every issue is closed, and it is still the reader's to complete.
	await expect(group(page, 'Ship one').getByTestId('lane-progress')).toHaveText('2 of 2');
	await expect(section).toHaveCount(0);
	await menu(page, 'Ship one', 'Mark complete');
	await expect(group(page, 'Ship one')).toHaveCount(0);
	await page.getByRole('button', { name: 'Mark complete: Ship two' }).click();
	await expect(group(page, 'Ship two')).toHaveCount(0);

	const done = (name: string) => page.getByTestId('completed-milestone').filter({ has: page.getByText(name, { exact: true }) });
	const today = new Date().toLocaleDateString('en-US', { year: 'numeric', month: 'short', day: 'numeric' });
	const sectionName = section.locator('summary').first();
	for (const view of ['List', 'Board']) {
		await page.getByRole('button', { name: view, exact: true }).click();
		await page.reload();
		if (view === 'Board') await expect(page.getByRole('heading', { name: /^Building/ })).toBeVisible();
		await expect(sectionName).toHaveText('Completed 2');
		// Folded, and so is each milestone in it.
		await expect(page.getByTestId('completed-milestone')).toHaveCount(0);
		await sectionName.click();
		await expect(page.getByTestId('completed-name')).toHaveText(['Ship two', 'Ship one']);
		await expect(done('Ship one').getByTestId('completed-on')).toHaveText(`completed ${today}`);
		await expect(done('Ship one').getByTestId('board-card')).toHaveCount(0);
		await done('Ship one').getByTestId('completed-name').click();
		// The closed ones, the latest first, the old one too, then the parked one.
		await expect(done('Ship one').getByTestId('board-card')).toHaveText([/Left to do/, /Done long ago/, /Not now/]);
		await expect(names(page).filter({ hasText: /^Ship/ })).toHaveCount(0);
	}
	expect((await call(page, 'IssueService/GetIssue', { id: later })).issue).toMatchObject({ state: 'parked', milestone: 'Ship one' });

	// In no tab a second time; a search opens the section and the milestone.
	await page.getByRole('button', { name: 'List', exact: true }).click();
	await page.getByRole('tab', { name: /^Done/ }).click();
	await page.reload();
	await page.getByRole('tab', { name: /^Done/ }).click();
	await expect(sectionName).toBeVisible();
	await expect(cards(page)).toHaveCount(0);
	await page.getByLabel('Search issues').fill('long ago');
	await expect(page.getByTestId('completed-name')).toHaveText(['Ship one']);
	await expect(cards(page)).toHaveText([/Done long ago/]);
	await page.getByLabel('Search issues').fill('');
	await expect(cards(page)).toHaveCount(0);

	// A link to it opens the section at it.
	await page.goto('/overview');
	await page.goto(`/issues#milestone-${first}`);
	await expect(done('Ship one').getByTestId('board-card')).toHaveCount(3);
	await expect(done('Ship one').getByTestId('completed-name')).toBeInViewport();

	// Not offered for another issue; its own still shows it.
	await page.goto(`/local/issue?id=${loose}`);
	await combobox(page, 'Milestone').click();
	await expect(page.getByRole('option', { name: 'No milestone' })).toBeVisible();
	await expect(page.getByRole('option', { name: /^Ship/ })).toHaveCount(0);
	await page.goto(`/local/issue?id=${left}`);
	await expect(combobox(page, 'Milestone')).toHaveText(/Ship one/);

	// Reopened, at the end of the working list.
	await page.goto(`/issues#milestone-${first}`);
	await done('Ship one').getByRole('button', { name: 'Reopen: Ship one' }).click();
	await expect(names(page).nth(-2)).toHaveText('Ship one');
	await expect(names(page).last()).toHaveText('No milestone');
	await expect(page.getByTestId('completed-name')).toHaveText(['Ship two']);
	await done('Ship two').getByRole('button', { name: 'Reopen: Ship two' }).click();
	await expect(section).toHaveCount(0);
	await expect(names(page).nth(-2)).toHaveText('Ship two');
});

test('a link opens the Issues page at its milestone', async ({ page }) => {
	await clear(page);
	const dir = await added(page);
	const id = await milestone(page, 'Linked');
	await issue(page, dir, 'Behind the link', id);
	// Initiatives picked, every milestone folded, and a type filter that would hide it.
	await milestonesTab(page);
	await page.getByRole('button', { name: 'Fold all', exact: true }).click();
	await tab(page, 'Initiatives').click();
	await page.getByRole('group', { name: 'Type', exact: true }).getByRole('button', { name: 'Bugs' }).click();
	await page.goto('/overview');
	await page.goto(`/issues#milestone-${id}`);
	await expect(tab(page, 'Milestones')).toHaveAttribute('aria-selected', 'true');
	await expect(group(page, 'Linked').getByTestId('board-card')).toBeVisible();
	await expect(group(page, 'Linked').getByTestId('lane-row')).toBeInViewport();
});

test('a link to a repository opens Initiatives at it, whatever tab and type were picked', async ({ page }) => {
	await clear(page);
	const dir = await added(page);
	await issue(page, dir, 'In this repository');
	await milestonesTab(page);
	await page.getByRole('group', { name: 'Type', exact: true }).getByRole('button', { name: 'Bugs' }).click();
	await page.goto('/local');
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('link', { name: '1 open issue' }).click();
	await expect(tab(page, 'Initiatives')).toHaveAttribute('aria-selected', 'true');
	await expect(page.locator(`[id="${dir}"]`).getByTestId('board-card')).toHaveText([/In this repository/]);
	await expect(page.locator(`[id="${dir}"]`)).toBeInViewport();
});

test('with no issue at all, a link still opens its empty milestone and the first ones are made on the tab', async ({ page }) => {
	await clear(page);
	const id = await milestone(page, 'Empty one');
	await page.goto(`/issues#milestone-${id}`);
	await expect(tab(page, 'Milestones')).toHaveAttribute('aria-selected', 'true');
	await expect(group(page, 'Empty one').getByTestId('lane-row')).toBeInViewport();
	await page.getByRole('button', { name: 'New milestone' }).click();
	await page.getByLabel('New milestone name').fill('Made with no issue');
	await page.getByRole('button', { name: 'Save', exact: true }).click();
	await expect(group(page, 'Made with no issue')).toBeVisible();
	// A search still says it found nothing.
	await page.getByLabel('Search issues').fill('nowhere to be found');
	await expect(page.getByText('No issue matches “nowhere to be found”.')).toBeVisible();
});
