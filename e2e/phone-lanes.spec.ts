// Lanes and milestones on a phone, in WebKit, the engine an iPhone uses: each has a menu, and what it makes or changes is
// typed in a sheet. The desktop's are lanes.spec.ts and milestones.spec.ts; both layouts share their behaviour
// (packages/web/src/lib/issues-page/state.svelte.ts).
import { devices, type Page } from '@playwright/test';
import { basename } from 'node:path';
import { expect, test } from './anvil.ts';
import { api, repo } from './goal.ts';
import { fits, ok } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const sheet = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
const row = (page: Page, menu: string, name: string | RegExp) => sheet(page, menu).getByRole('button', { name, exact: true });
const shut = (page: Page, name: string) => sheet(page, name).getByRole('button', { name: 'Close', exact: true }).tap();

async function added(page: Page) {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Sort the notes', body: 'B.' });
	return { dir, issue: issue.id as string };
}

/** Types `value` in the open sheet's field and saves. */
async function save(page: Page, title: string, label: string, value: string) {
	await sheet(page, title).getByLabel(label, { exact: true }).fill(value);
	await sheet(page, title).getByRole('button', { name: 'Save', exact: true }).tap();
}
async function groupBy(page: Page, label: 'Initiatives' | 'Milestones') {
	await page.getByRole('button', { name: 'View and filters' }).tap();
	await sheet(page, 'View and filters').getByLabel('Group by').selectOption({ label });
	await sheet(page, 'View and filters').getByRole('button', { name: 'Done' }).tap();
}
async function newMilestone(page: Page, name: string) {
	await page.getByRole('button', { name: 'View and filters' }).tap();
	await sheet(page, 'View and filters').getByRole('button', { name: 'New milestone' }).tap();
	await save(page, 'New milestone', 'Name', name);
}

test('Move up and Move down reorder a lane and a milestone', async ({ page }) => {
	const { dir } = await added(page);
	for (const name of ['Alpha', 'Beta', 'Gamma']) {
		await ok(page, 'IssueService/CreateLane', { cwd: dir, name });
		await ok(page, 'IssueService/CreateMilestone', { name: `M ${name}` });
	}
	await page.goto('/issues');
	const lanes = page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('lane-name');
	const names = page.getByTestId('lane-name');
	const cases = [
		{ by: 'Initiatives', noun: 'Lane', list: lanes, prefix: '', last: 'No lane' },
		{ by: 'Milestones', noun: 'Milestone', list: names, prefix: 'M ', last: 'No milestone' }
	] as const;
	for (const { by, noun, list, prefix, last } of cases) {
		await groupBy(page, by);
		const order = (...of: string[]) => expect(list).toHaveText([...of.map((n) => prefix + n), last]);
		await order('Alpha', 'Beta', 'Gamma');
		const gamma = `${prefix}Gamma`;
		await page.getByRole('button', { name: `${noun} actions: ${gamma}` }).tap();
		// The last one can't go down, nor the first one up.
		await expect(row(page, gamma, 'Move down')).toHaveCount(0);
		await fits(page, `${noun}'s menu`);
		await row(page, gamma, 'Move up').tap();
		await expect(sheet(page, gamma).getByTestId('lane-place')).toContainText('2 of 3');
		await row(page, gamma, 'Move up').tap();
		await expect(sheet(page, gamma).getByTestId('lane-place')).toContainText('1 of 3');
		await expect(row(page, gamma, 'Move up')).toHaveCount(0);
		await order('Gamma', 'Alpha', 'Beta');
		await row(page, gamma, 'Move down').tap();
		await order('Alpha', 'Gamma', 'Beta');
		await shut(page, gamma);
		await page.reload();
		await order('Alpha', 'Gamma', 'Beta');
		// Nothing on the page can be dragged.
		await expect(page.locator('[draggable=true]')).toHaveCount(0);
	}
	await groupBy(page, 'Initiatives');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('a lane and a milestone from made to restored', async ({ page }) => {
	const { dir, issue } = await added(page);
	const home = basename(dir);
	await page.goto('/issues');
	const lanes = page.getByRole('region', { name: home, exact: true }).getByTestId('lane-name');
	const group = (name: string) => page.getByTestId('initiative').filter({ has: page.getByTestId('lane-name').getByText(name, { exact: true }) });
	const repository = () => page.getByRole('button', { name: `Repository actions: ${home}` }).tap();
	const newLane = async (name: string) => {
		await repository();
		await row(page, home, 'New lane').tap();
		await save(page, 'New lane', 'Name', name);
	};

	// Made; a taken name is refused in Anvil's words, with what was typed still there.
	await newLane('Finding things');
	await expect(sheet(page, 'New lane')).toBeHidden();
	await expect(lanes).toHaveText(['Finding things', 'No lane']);
	await newLane('finding things');
	await expect(sheet(page, 'New lane').getByRole('alert')).toHaveText('This repository has a lane "finding things" already.');
	await expect(sheet(page, 'New lane').getByLabel('Name', { exact: true })).toHaveValue('finding things');
	await fits(page, 'a refused lane');
	await save(page, 'New lane', 'Name', 'Export');
	await expect(lanes).toHaveText(['Finding things', 'Export', 'No lane']);
	await expect(page.getByRole('alert')).toHaveCount(0);

	// Renamed, and given a goal.
	const actions = (name: string, noun = 'Lane') => page.getByRole('button', { name: `${noun} actions: ${name}` }).tap();
	await actions('Export');
	await row(page, 'Export', 'Rename').tap();
	await expect(sheet(page, 'Rename lane').getByLabel('Name', { exact: true })).toHaveValue('Export');
	await save(page, 'Rename lane', 'Name', 'Taking notes out');
	await expect(lanes).toHaveText(['Finding things', 'Taking notes out', 'No lane']);
	await actions('Taking notes out');
	await row(page, 'Taking notes out', 'Goal').tap();
	await fits(page, "a lane's goal");
	await save(page, 'Lane goal', 'Goal', '# Notes leave whole\n\nEvery format.');
	await expect(group('Taking notes out').getByTestId('lane-goal')).toHaveText('Notes leave whole');

	// With an open issue it isn't archived, and Anvil says why; once closed it is, and it comes back from the archived ones.
	const { lanes: made } = await ok(page, 'IssueService/ListLanes', { cwd: dir });
	await ok(page, 'IssueService/SetIssueLane', { id: issue, laneId: made.find((l: { name: string }) => l.name === 'Taking notes out').id });
	await page.reload();
	await actions('Taking notes out');
	await row(page, 'Taking notes out', /^Archive/).tap();
	await expect(sheet(page, 'Taking notes out').getByRole('alert')).toHaveText('Taking notes out has 1 open issue: close or park it first.');
	await shut(page, 'Taking notes out');
	await ok(page, 'IssueService/SetIssueState', { id: issue, state: 'closed', evidenceKind: 'note', evidence: 'Done.' });
	await page.reload();
	await expect(group('Taking notes out').getByTestId('lane-progress')).toHaveText('1 of 1');
	await actions('Taking notes out');
	await row(page, 'Taking notes out', /^Archive/).tap();
	await expect(lanes).toHaveText(['Finding things']);
	await expect(page.getByRole('dialog')).toHaveCount(0);
	await repository();
	const archived = sheet(page, home).getByRole('region', { name: 'Archived lanes' });
	await expect(archived).toContainText('Taking notes out');
	await fits(page, 'the archived lanes');
	await archived.getByRole('button', { name: 'Restore Taking notes out' }).tap();
	await expect(archived).toHaveCount(0);
	await shut(page, home);
	await expect(lanes).toHaveText(['Finding things', 'Taking notes out']);

	// A milestone: made, refused, renamed, given a goal and a due date, which is then cleared.
	await groupBy(page, 'Milestones');
	await newMilestone(page, 'First release');
	await expect(group('First release')).toBeVisible();
	await newMilestone(page, 'first release');
	await expect(sheet(page, 'New milestone').getByRole('alert')).toHaveText('There is a milestone "first release" already.');
	await shut(page, 'New milestone');
	await expect(page.getByRole('alert')).toHaveCount(0);
	await actions('First release', 'Milestone');
	await row(page, 'First release', 'Rename').tap();
	await save(page, 'Rename milestone', 'Name', 'Version one');
	await actions('Version one', 'Milestone');
	await row(page, 'Version one', 'Goal').tap();
	await save(page, 'Milestone goal', 'Goal', 'People can use it.');
	await expect(group('Version one').getByTestId('lane-goal')).toHaveText('People can use it.');
	await actions('Version one', 'Milestone');
	await expect(row(page, 'Version one', 'Clear due date')).toHaveCount(0);
	await row(page, 'Version one', 'Due date').tap();
	await fits(page, 'a due date');
	await save(page, 'Due date', 'Due', '2031-05-04');
	await expect(group('Version one').getByTestId('milestone-due')).toHaveText(/^due .*2031/);
	await actions('Version one', 'Milestone');
	await row(page, 'Version one', 'Clear due date').tap();
	await expect(row(page, 'Version one', 'Clear due date')).toHaveCount(0);
	await shut(page, 'Version one');
	await expect(group('Version one').getByTestId('milestone-due')).toHaveCount(0);
	await groupBy(page, 'Initiatives');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});
