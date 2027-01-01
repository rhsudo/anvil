// Lanes and milestones on a phone, in WebKit, the engine an iPhone uses: each has a menu, and what it makes or changes is
// typed in a sheet. The desktop's are lanes.spec.ts and milestones.spec.ts; both layouts share their behaviour
// (packages/web/src/lib/issues-page/state.svelte.ts). Then the lane's own page; the desktop's is lane-page.spec.ts
// (packages/web/src/lib/lane-page/state.svelte.ts).
import { chromium, devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { api, PLAN, repo, say, screen } from './goal.ts';
import { agents, back, fits, ok, onComputer, title } from './phone.ts';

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

test('New lane on a folded repository opens it, and a folded lane stays folded when renamed', async ({ page }) => {
	const home = basename((await added(page)).dir);
	await page.goto('/issues');
	const section = page.getByRole('region', { name: home, exact: true });
	const repository = section.getByRole('button', { name: home, exact: true });
	await repository.tap();
	await expect(repository).toHaveAttribute('aria-expanded', 'false');
	await page.getByRole('button', { name: `Repository actions: ${home}` }).tap();
	await row(page, home, 'New lane').tap();
	await save(page, 'New lane', 'Name', 'Made here');
	await expect(section.getByTestId('lane-name')).toHaveText(['Made here', 'No lane']);

	await section.getByRole('button', { name: 'Made here, 0 open' }).tap();
	await page.getByRole('button', { name: 'Lane actions: Made here' }).tap();
	await row(page, 'Made here', 'Rename').tap();
	await save(page, 'Rename lane', 'Name', 'Renamed');
	await expect(section.getByRole('button', { name: 'Renamed, 0 open' })).toHaveAttribute('aria-expanded', 'false');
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

test('a milestone is completed, opened and reopened on the phone', async ({ page }) => {
	const { dir, issue } = await added(page);
	const { milestone } = await ok(page, 'IssueService/CreateMilestone', { name: 'Shipped' });
	await ok(page, 'IssueService/SetIssueMilestone', { id: issue, milestoneId: milestone.id });
	await page.goto('/issues');
	await groupBy(page, 'Milestones');
	const working = page.getByTestId('initiative').filter({ has: page.getByTestId('lane-name').getByText('Shipped', { exact: true }) });
	const button = page.getByRole('button', { name: 'Mark complete: Shipped' });
	const actions = () => page.getByRole('button', { name: 'Milestone actions: Shipped' }).tap();

	// Refused in its sheet while an issue is open.
	await expect(working).toBeVisible();
	await expect(button).toHaveCount(0);
	await actions();
	await row(page, 'Shipped', /^Mark complete/).tap();
	await expect(sheet(page, 'Shipped').getByRole('alert')).toHaveText('Shipped has 1 open issue: “Sort the notes”. Close or park it first.');
	await fits(page, 'a refused milestone');
	await shut(page, 'Shipped');

	// Finished, it opens to its issue, with the button on it; completed from its menu, its sheet closes with it.
	await ok(page, 'IssueService/SetIssueState', { id: issue, state: 'closed', evidenceKind: 'note', evidence: 'Done.' });
	await page.reload();
	await expect(working.getByTestId('board-card')).toContainText('Sort the notes');
	await expect(button).toBeVisible();
	await fits(page, 'a finished milestone');
	await actions();
	await row(page, 'Shipped', /^Mark complete/).tap();
	await expect(page.getByRole('dialog')).toHaveCount(0);
	await expect(working).toHaveCount(0);

	const section = page.getByRole('region', { name: 'Completed', exact: true });
	const done = section.getByRole('region', { name: 'Shipped', exact: true });
	await section.getByRole('button', { name: /^Completed \d/ }).tap();
	await expect(done.getByTestId('completed-on')).toHaveText(/^completed .*\d{4}$/);
	await expect(done.getByTestId('board-card')).toHaveCount(0);
	await done.getByRole('button', { name: /^Shipped/ }).tap();
	await expect(done.getByTestId('board-card')).toContainText('Sort the notes');
	await fits(page, 'an open completed milestone');
	await done.getByRole('button', { name: 'Reopen: Shipped' }).tap();
	await expect(section).toHaveCount(0);

	// The board has it under each column, finished or completed.
	const view = async (label: 'List' | 'Board') => {
		await page.getByRole('button', { name: 'View and filters' }).tap();
		await sheet(page, 'View and filters').getByLabel('Show as').selectOption({ label });
		await sheet(page, 'View and filters').getByRole('button', { name: 'Done' }).tap();
	};
	await view('Board');
	await expect(working.first().getByTestId('board-card')).toContainText('Sort the notes');
	await button.first().tap();
	await expect(working).toHaveCount(0);
	// The section is still open, as it was left; the milestone is folded again.
	await done.first().getByRole('button', { name: /^Shipped/ }).tap();
	await expect(done.first().getByTestId('board-card')).toContainText('Sort the notes');
	await fits(page, 'a completed milestone on the board');
	await done.first().getByRole('button', { name: 'Reopen: Shipped' }).tap();
	await expect(working.first()).toBeVisible();
	await view('List');
	await groupBy(page, 'Initiatives');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

const section = (page: Page, name: string) => page.getByRole('navigation', { name: 'Lane sections' }).getByRole('link', { name: new RegExp(`^${name}`) });
/** A lane of `dir` with these issues in it: its id and theirs. */
async function laneWith(page: Page, dir: string, name: string, titles: string[]) {
	const lane = (await ok(page, 'IssueService/CreateLane', { cwd: dir, name })).lane.id as string;
	const ids: string[] = [];
	for (const title of titles) {
		const id = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'B.' })).issue.id as string;
		await ok(page, 'IssueService/SetIssueLane', { id, laneId: lane });
		ids.push(id);
	}
	return { lane, ids };
}
/** One closed after it was in progress, one in progress, one open. */
async function worked(page: Page, ids: string[]) {
	for (const id of ids.slice(0, 2)) await ok(page, 'IssueService/SetIssueState', { id, state: 'in_progress' });
	await ok(page, 'IssueService/SetIssueState', { id: ids[0], state: 'closed', evidenceKind: 'note', evidence: 'Done.' });
}

test('the lane page has its four sections', async ({ page }) => {
	test.setTimeout(90_000);
	const { dir } = await added(page);
	const { lane, ids } = await laneWith(page, dir, 'Finding notes', ['Draw the burnup', 'Count the states', `A title ${'as long as they get '.repeat(5)}`]);
	await worked(page, ids);

	// Opened from the lane's menu on Issues.
	await page.goto('/issues');
	await page.getByRole('button', { name: 'Lane actions: Finding notes' }).tap();
	await sheet(page, 'Finding notes').getByRole('link', { name: 'Open lane' }).tap();
	await expect(page).toHaveURL(`/lane?id=${lane}`);
	await expect(title(page)).toHaveText('Finding notes');

	// What every section keeps at the top: the state, how much is done, and the age.
	const head = async () => {
		await expect(page.getByTestId('lane-state')).toHaveText('active');
		await expect(page.getByTestId('lane-progress')).toHaveText('1 of 3');
		await expect(page.getByTestId('lane-started')).toHaveText(/^Started /);
		await expect(page.getByTestId('lane-age')).toHaveText(/ old$/);
	};
	await head();

	// Overview: the goal, given up once, then edited; what is typed stays while another section is looked at.
	const goal = page.getByTestId('lane-goal');
	const text = page.getByLabel('Lane goal (markdown)');
	const press = (name: string) => page.getByRole('button', { name, exact: true }).tap();
	await expect(section(page, 'Overview')).toHaveAttribute('aria-current', 'page');
	await expect(goal).toHaveText('No goal statement yet.');
	await fits(page, "a lane's overview");
	await press('Edit');
	await text.fill('Not this');
	await press('Cancel');
	await expect(goal).toHaveText('No goal statement yet.');
	await press('Edit');
	await text.fill(`# Find any note\n\nIn one step.\n\n| Size | A long heading | Another long heading | And one more |\n| --- | --- | --- | --- |\n| Big | Slow | Slow | Slow |\n\n\`a/path/${'without-a-break'.repeat(8)}\``);
	await fits(page, "editing a lane's goal");
	await section(page, 'Activity').tap();
	await section(page, 'Overview').tap();
	await press('Save');
	await expect(goal.getByRole('heading', { name: 'Find any note' })).toBeVisible();
	await page.reload();
	await expect(goal.getByRole('heading', { name: 'Find any note' })).toBeVisible();
	await fits(page, "a lane's goal text");

	// Issues, and Back to it from one of them.
	await section(page, 'Issues').tap();
	await expect(page.getByTestId('lane-issue')).toHaveCount(3);
	await head();
	await fits(page, "a lane's issues");
	await page.getByRole('link', { name: 'Draw the burnup' }).tap();
	await expect(page).toHaveURL(`/local/issue?id=${ids[0]}`);
	await back(page).tap();
	await expect(page.getByTestId('lane-issue')).toHaveCount(3);

	// Activity: the lane's own changes and its issues'.
	await section(page, 'Activity').tap();
	await expect(page.getByTestId('lane-event').filter({ hasText: 'Lane' }).filter({ hasText: 'goal' })).toHaveCount(1);
	await expect(page.getByTestId('lane-event').filter({ hasText: 'Draw the burnup' }).first()).toContainText('You');
	await head();
	await fits(page, "a lane's activity");

	// Progress: the desktop's numbers.
	await section(page, 'Progress').tap();
	await expect(page.getByTestId('lane-done')).toHaveText('1 of 3 done');
	await expect(page.getByTestId('lane-pace')).toHaveText(/ per week$/);
	await expect(page.getByTestId('lane-finish')).toHaveText(/^Finish .+ at this pace$/);
	for (const words of ['1 open', '1 in progress', '1 closed', '3 in all']) await expect(page.getByTestId('lane-states')).toContainText(words);
	await expect(page.getByTestId('lane-cycle')).toHaveText(/^Cycle time \S+/);
	await expect(page.getByTestId('lane-person')).toContainText('You');
	await head();
	await fits(page, "a lane's progress");
	await page.getByRole('link', { name: 'Board' }).tap();
	await expect(page).toHaveURL('/issues');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('the lane page moves and adds issues, sets up a goal and queues', async ({ page }) => {
	test.setTimeout(180_000);
	await agents(page);
	const { dir, issue: loose } = await added(page);
	const { lane, ids } = await laneWith(page, dir, 'Alpha', ['Write the page', 'Link it']);
	const { lane: beta } = await laneWith(page, dir, 'Beta', []);
	const laneOf = async (id: string) => (await ok(page, 'IssueService/GetIssue', { id })).issue.laneId as string | undefined;
	const rows = page.getByTestId('lane-issue');
	const move = async (name: string, to: string) => {
		await page.getByRole('button', { name: `Move ${name}` }).tap();
		await row(page, 'Move to', to).tap();
		await expect(sheet(page, 'Move to')).toBeHidden();
	};
	await page.goto(`/lane?id=${lane}`);
	await section(page, 'Issues').tap();
	await expect(rows).toHaveCount(2);

	// One with no lane is found and added; then one goes to another lane, and one to none.
	await page.getByRole('button', { name: 'Add an issue' }).tap();
	const adding = sheet(page, 'Add an issue');
	await adding.getByLabel('Search issues in no lane').fill('nothing like it');
	await expect(adding).toContainText('No issue matches “nothing like it”.');
	await adding.getByLabel('Search issues in no lane').fill('sort');
	await fits(page, 'adding an issue');
	await adding.getByRole('button', { name: /^Sort the notes/ }).tap();
	await expect(adding).toBeHidden();
	await expect(rows).toHaveCount(3);
	await expect(page.getByTestId('lane-progress')).toHaveText('0 of 3');
	await page.getByRole('button', { name: 'Move Write the page' }).tap();
	await fits(page, 'moving an issue');
	await shut(page, 'Move to');
	await move('Link it', 'Beta');
	await expect(rows).toHaveCount(2);
	await move('Sort the notes', 'No lane');
	await expect(rows).toHaveCount(1);
	expect([await laneOf(ids[1]), await laneOf(loose)]).toEqual([beta, undefined]);

	// A refusal shows in the sheet, and the issue stays.
	await page.route('**/*IssueService/SetIssueLane', (route) => route.fulfill({ status: 400, json: { code: 'failed_precondition', message: 'Not to this lane.' } }), { times: 1 });
	await page.getByRole('button', { name: 'Move Write the page' }).tap();
	await row(page, 'Move to', 'Beta').tap();
	await expect(sheet(page, 'Move to').getByRole('alert')).toHaveText('Not to this lane.');
	await shut(page, 'Move to');
	expect(await laneOf(ids[0])).toBe(lane);

	// Its goal, with either agent: what is picked is what starts. The plan is committed first: its session has its own worktree.
	writeFileSync(join(dir, 'plan.md'), PLAN.replace('Facts: 1', `Facts: 1\nIssues: ${ids[0]}`));
	execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', 'commit', '-qam', 'plan'], { cwd: dir });
	const started: { kind: string }[] = [];
	page.on('request', (r) => void (r.url().endsWith('/StartLaneSetup') && started.push(r.postDataJSON() as { kind: string })));
	await section(page, 'Overview').tap();
	await expect(page.getByRole('button', { name: 'Add to queue' })).toHaveCount(0);
	const goals: string[] = [];
	for (const [agent, kind] of [['pi · its default model', 'pi'], ['Claude Code', 'claude']]) {
		await page.goto(`/lane?id=${lane}`);
		await page.getByRole('button', { name: 'Set up goal', exact: true }).tap();
		await sheet(page, 'Set up goal').getByLabel('Agent').selectOption({ label: agent });
		await fits(page, 'setting up a goal');
		await sheet(page, 'Set up goal').getByRole('button', { name: 'Start' }).tap();
		// It opens the session's own page.
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		expect(started.at(-1)?.kind).toBe(kind);
		goals.push(new URL(page.url()).searchParams.get('id')!);
		// While it is set up, no second one is offered.
		await page.goto(`/lane?id=${lane}`);
		await expect(page.getByTestId('lane-goal')).toBeVisible();
		await expect(page.getByRole('button', { name: 'Set up goal', exact: true })).toHaveCount(0);
		if (kind === 'pi') await ok(page, 'TerminalService/CancelSession', { id: goals[0] });
	}

	// Its plan approved, the lane shows its goal and goes to the queue.
	await onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(goals[1])}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		await facts.getByRole('button', { name: 'Accept all' }).click();
		await facts.getByRole('button', { name: 'Accept facts' }).click();
		await expect(screen(page)).toContainText('answer: accepted');
		await say(page, 'plan plan.md');
		await page.getByRole('region', { name: 'Proposed plan' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('the goal is ready');
	});
	await page.goto(`/lane?id=${lane}`);
	await expect(page.getByTestId('lane-goal-group')).toHaveCount(2);
	await fits(page, "a lane's own goal");
	await section(page, 'Issues').tap();
	await expect(page.getByTestId('lane-mark')).toHaveText('Covered · group 1');
	await section(page, 'Overview').tap();
	const queue = async () => {
		const answer = page.waitForResponse((r) => r.url().endsWith('/AddWork'));
		await page.getByRole('button', { name: 'Add to queue' }).tap();
		return (await answer).ok();
	};
	expect(await queue()).toBe(true);
	await expect(page.getByRole('alert')).toHaveCount(0);
	// A second time is refused, in Anvil's words.
	expect(await queue()).toBe(false);
	await expect(page.getByRole('alert')).toBeVisible();
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('a tap on the burnup shows that day', async ({ page, baseURL, storageState }) => {
	const { dir } = await added(page);
	const { lane, ids } = await laneWith(page, dir, 'Gamma', ['One', 'Two', 'Three']);
	await worked(page, ids);
	// Ten days of it, as Anvil would give them: an e2e database is only as old as its test.
	const today = Math.floor(Date.now() / 86_400_000) * 86_400_000;
	const burnup = Array.from({ length: 10 }, (_, n) => ({ dayMs: String(today - (9 - n) * 86_400_000), scope: n + 3, done: n }));
	const days = async (of: Page) =>
		of.route('**/*IssueService/GetLane', async (route) => {
			const response = await route.fetch();
			const json = (await response.json()) as { progress: object };
			await route.fulfill({ response, json: { ...json, progress: { ...json.progress, burnup, finishMs: '0' } } });
		});
	const says = (n: number) => new RegExp(`: scope ${n + 3}, done ${n}$`);

	await days(page);
	await page.goto(`/lane?id=${lane}`);
	await section(page, 'Progress').tap();
	const chart = page.getByRole('slider', { name: 'Burnup' });
	const value = page.getByTestId('burnup-value');
	await expect(value).toHaveText('Tap a day for its numbers.');
	// As wide as the screen, but for the page's margins, at any size.
	for (const size of [{ width: 375, height: 667 }, { width: 430, height: 932 }]) {
		await page.setViewportSize(size);
		await expect.poll(async () => (await chart.boundingBox())!.width).toBe(size.width - 32);
	}
	const box = (await chart.boundingBox())!;
	// A day's own place, and a little beside it: the nearest one shows.
	const place = (n: number) => 8 + ((Number(burnup[n].dayMs) - Number(burnup[0].dayMs)) / (Date.now() - Number(burnup[0].dayMs))) * (box.width - 16);
	for (const [n, beside] of [[0, 0], [4, 0], [7, 9], [2, -9]]) {
		await chart.tap({ position: { x: place(n) + beside, y: 100 } });
		await expect(value).toHaveText(says(n));
	}
	await chart.press('ArrowRight');
	await expect(value).toHaveText(says(3));
	await fits(page, 'a day of the burnup');

	// A slide along it goes from day to day: real touch events, which only Chromium lets a test send.
	const browser = await chromium.launch();
	try {
		const context = await browser.newContext({ baseURL, storageState, viewport: { width: 430, height: 932 }, hasTouch: true, isMobile: true });
		const other = await context.newPage();
		await days(other);
		await other.goto(`/lane?id=${lane}`);
		await section(other, 'Progress').tap();
		const line = other.getByRole('slider', { name: 'Burnup' });
		await line.scrollIntoViewIfNeeded();
		const b = (await line.boundingBox())!;
		const cdp = await context.newCDPSession(other);
		const touch = (type: string, n?: number) => cdp.send('Input.dispatchTouchEvent', { type: type as 'touchStart', touchPoints: n === undefined ? [] : [{ x: b.x + place(n), y: b.y + 100 }] });
		await touch('touchStart', 1);
		await expect(other.getByTestId('burnup-value')).toHaveText(says(1));
		for (const n of [2, 3, 4, 5, 6]) await touch('touchMove', n);
		await expect(other.getByTestId('burnup-value')).toHaveText(says(6));
		await touch('touchEnd');
		await expect(other.getByTestId('burnup-value')).toHaveText(says(6));
	} finally {
		await browser.close();
	}
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test("a lane's Set up goal opens on the default agent, and starts another when it is picked", async ({ page }) => {
	const { dir, issue } = await added(page);
	const { lane } = await ok(page, 'IssueService/CreateLane', { cwd: dir, name: 'Alpha' });
	await ok(page, 'IssueService/SetIssueLane', { id: issue, laneId: lane.id });
	await ok(page, 'SettingsService/ChangeSetting', { repoAgent: { cwd: dir, agent: { kind: 'AGENT_KIND_CLAUDE', model: 'opus' } } });
	const starts = async (what: object) => {
		const sent = new Promise((got) =>
			page.route('**/anvil.v1.GoalService/StartLaneSetup', (route) => (got(route.request().postDataJSON()), route.fulfill({ status: 400, json: { code: 'failed_precondition', message: 'Not in this test.' } })), { times: 1 })
		);
		await sheet(page, 'Set up goal').getByRole('button', { name: 'Start' }).tap();
		expect(await sent).toMatchObject(what);
	};
	await page.goto(`/lane?id=${lane.id}`);
	await page.getByRole('button', { name: 'Set up goal', exact: true }).tap();
	const agent = sheet(page, 'Set up goal').getByLabel('Agent');
	await expect(agent.locator('option:checked')).toHaveText('Claude Code · opus');
	await starts({ kind: 'claude', model: 'opus' });
	await agent.selectOption({ label: 'pi · local/fast' });
	await starts({ kind: 'pi', model: 'local/fast' });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});
