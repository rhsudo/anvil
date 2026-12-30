// One goal's page on a phone, in WebKit, the engine an iPhone uses. The desktop's is goals.spec.ts; both layouts share their
// behaviour (packages/web/src/lib/goal-page/).
import { devices, type Page } from '@playwright/test';
import { expect, test } from './anvil.ts';
import { api, groupPlan, PLAN, repo, say, screen } from './goal.ts';
import { agents, back, fits, ok, onComputer, start, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

// An error in the page fails its test, but for WebKit's three ways to say that leaving the page cut a load short.
const CUT = /Importing a module script failed|Load failed|due to access control checks/;
let errors: string[];
test.beforeEach(({ page }) => {
	errors = [];
	page.on('pageerror', (e) => errors.push(e.message));
});
test.afterEach(() => expect(errors.filter((e) => !CUT.test(e)), 'no error in the page').toEqual([]));

const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const region = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const sheet = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
const waits = (page: Page) => region(page, 'What it waits for');
const row = (page: Page, n: number) => page.getByTestId('group-row').nth(n - 1);
const open = (page: Page, goal: string) => page.goto(`/local/goal?id=${encodeURIComponent(goal)}`);
const get = (page: Page, goal: string) => ok(page, 'GoalService/GetGoal', { id: goal });

/** Types `line` to the session, on a computer; then waits for `answers` on its screen. */
const tell = (page: Page, id: string, line: string, ...answers: string[]) =>
	onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
		await expect(screen(page)).toHaveText(/\S/);
		if (line) await say(page, line);
		for (const answer of answers) await expect(screen(page)).toContainText(answer);
	});

/** A repository with the plan, its agents the fake CLI, and an issue in it. */
async function issueIn(page: Page) {
	const dir = repo(PLAN);
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Faster reviews', body: 'Reviews of big PRs are slow.' });
	return { dir, issue: issue.id as string };
}
const goalFor = async (page: Page, issue: string) => ((await ok(page, 'GoalService/ListGoals', {})).goals ?? []).find((g: { issueId: string }) => g.issueId === issue)?.id as string | undefined;

/** What waits for a decision, read and decided from the goal's page. */
async function decide(page: Page, goal: string, ...taps: string[]) {
	await open(page, goal);
	await waits(page).getByRole('link', { name: 'Read it' }).tap();
	const card = page.getByTestId('goal-card');
	for (const name of taps) await card.getByRole('button', { name, exact: true }).tap();
	await expect(card).toHaveCount(0);
	await expect(waits(page)).toBeVisible();
}

/** A goal in setup in its own session. */
async function inSetup(page: Page) {
	const { dir, issue } = await issueIn(page);
	const session = (await ok(page, 'GoalService/StartSetup', { issueId: issue, kind: 'claude' })).sessionId as string;
	return { dir, session, goal: (await goalFor(page, issue))! };
}
/** A goal ready to start. */
async function ready(page: Page) {
	const got = await inSetup(page);
	await tell(page, got.session, 'facts', 'proposed, waiting');
	await decide(page, got.goal, 'Accept all', 'Accept facts');
	await tell(page, got.session, 'plan plan.md', 'proposed, waiting');
	await decide(page, got.goal, 'Approve');
	return got;
}
const propose = (page: Page, session: string, steps: string[]) => tell(page, session, `tool propose_steps ${JSON.stringify({ markdown: groupPlan(1, ['1'], steps) })}`);
/** A goal whose group 1 builds these steps. */
async function building(page: Page, steps: string[]) {
	const got = await ready(page);
	// Refused while the plan's approval still sets the goal up.
	await expect.poll(async () => (await api(page, 'GoalService/StartGroup', { goalId: got.goal, n: 1, kind: 'claude' })).ok()).toBe(true);
	await propose(page, got.session, steps);
	await decide(page, got.goal, 'Approve');
	return got;
}

const FACTS = [1, 2].map((n) => ({ id: `${n}`, text: `Fact ${n} holds.`, automated: false, test: 'checked by hand' }));
/** A goal the repository's session sets up, its facts accepted and its plan waiting: no session of its own. */
async function setUpHere(page: Page) {
	const { dir, issue } = await issueIn(page);
	const session = await start(page, dir, { purpose: 'repo' });
	await tell(page, session, `tool goal_create ${JSON.stringify({ issue, set_up_here: true })}`);
	await expect.poll(() => goalFor(page, issue)).toBeTruthy();
	const goal = (await goalFor(page, issue))!;
	await tell(page, session, `tool propose_facts ${JSON.stringify({ goal, facts: FACTS })}`);
	await decide(page, goal, 'Accept all', 'Accept facts');
	await tell(page, session, `tool propose_plan ${JSON.stringify({ goal, markdown: PLAN })}`);
	return { dir, session, goal };
}

/** The page's next reads answer with `change` applied, until the next one: for what only a forge or a silent model brings. */
async function changed(page: Page, change: (got: { goal: Record<string, any>; groups: Record<string, any>[] } & Record<string, any>) => void) {
	await page.unroute('**/anvil.v1.GoalService/GetGoal');
	await page.route('**/anvil.v1.GoalService/GetGoal', async (route) => {
		try {
			const response = await route.fetch();
			const json = await response.json();
			change(json);
			await route.fulfill({ response, json });
		} catch {
			// The page left before its answer came.
		}
	});
	await page.reload();
}
async function end(page: Page, dir: string) {
	await page.unrouteAll({ behavior: 'ignoreErrors' });
	await api(page, 'TerminalService/StopAllTerminals', {});
	await api(page, 'LocalService/RemoveRepo', { path: dir });
}

test('what the goal waits for comes first with its button', async ({ page }) => {
	test.setTimeout(300_000);
	const { dir, session, goal } = await ready(page);
	const says = async (head: string | RegExp, words: string | RegExp, ...acts: string[]) => {
		await expect(waits(page)).toContainText(head);
		await expect(page.getByTestId('goal-waits')).toHaveText(words);
		const taps = waits(page).locator('a, button');
		await expect(taps).toHaveText(acts);
		// Before the phases, the groups and everything else.
		const top = async (what: ReturnType<Page['locator']>) => (await what.boundingBox())!.y;
		expect(await top(waits(page))).toBeLessThan(await top(page.getByTestId('phase-row')));
		expect(await top(waits(page))).toBeLessThan(await top(row(page, 1)));
	};

	// A group that can start: one tap starts it in the goal's live session.
	await says('Next · group 1 of 2', 'Virtual list', 'Queue', 'Queue next', 'Start goal with Claude Code');
	await expect(title(page)).toHaveText('Faster reviews');
	await fits(page, 'a goal ready to start');
	await button(page, 'Start goal with Claude Code').tap();
	await expect(page).toHaveURL(new RegExp(`/local/terminal\\?id=${session}`));
	await expect.poll(async () => (await get(page, goal)).groups[0].state).toBe('running');
	await open(page, goal);
	await says('Nothing waits on you', /\S/);

	// A proposal.
	await propose(page, session, ['- [ ] Look at the list — verify: evidence', '- [ ] Look again — verify: evidence']);
	await open(page, goal);
	await says('Waits on you', 'Draft: group 1', 'Read it');
	await decide(page, goal, 'Approve');

	// A step to check by hand, ticked in its sheet.
	await tell(page, session, 'tool complete_step {"id":"1.1","ask":"Open **a.txt** and read it."}', "reader's inbox");
	await open(page, goal);
	await says('Waits on you', 'Check step 1.1: Look at the list', 'Check it');
	await waits(page).getByRole('button').tap();
	const check = sheet(page, 'Step 1.1');
	await expect(check.getByTestId('step-ask').locator('strong')).toHaveText('a.txt');
	await fits(page, 'checking a step');
	await check.getByLabel('What you checked').fill('It reads well');
	await check.getByRole('button', { name: 'Tick', exact: true }).tap();
	await expect(check).toBeHidden();
	await says('Nothing waits on you', /\S/);
	expect(JSON.stringify(await get(page, goal))).toContain('It reads well');

	// A question in the inbox.
	const options = [{ id: 'a', label: '80' }, { id: 'b', label: '81' }];
	await tell(page, session, `tool inbox_send ${JSON.stringify({ subject: 'Which port?', body: 'Pick one.', questions: [{ id: 'q1', prompt: 'Which?', options }] })}`);
	await open(page, goal);
	await says('Waits on you', 'Which port?', 'Answer it');
	await waits(page).getByRole('link').tap();
	await expect(page).toHaveURL(/\/inbox\?thread=/);
	await expect(title(page)).toHaveText('Which port?');
	await ok(page, 'InboxService/CloseThread', { threadId: new URL(page.url()).searchParams.get('thread') });

	// What only a forge, a silent model or an end brings.
	const phase = (state: string, line: string, to = {}) => ({ kind: 'GOAL_PHASE_KIND_MERGE', state: `GOAL_PHASE_STATE_${state}`, name: 'Merge', line, current: true, ...to });
	await open(page, goal);
	await changed(page, (got) => (got.goal.phases = [phase('YOUR_TURN', 'Your turn: merge #7', { prUrl: `local:${dir}#7` })]));
	await says('Waits on you', 'Your turn: merge #7', 'Open the pull request');
	await expect(waits(page).getByRole('link')).toHaveAttribute('href', /^\/local\/pr\?.*n=7/);
	await changed(page, (got) => (got.groups[0].stallSinceMs = String(Date.now() - 600_000)));
	await says('Stalled', /since \d\d:\d\d/, 'Open its session');
	await changed(page, (got) => (got.goal.phases = [phase('STOPPED', 'Its session stopped.', { sessionId: session })]));
	await says('Waits on you', 'Its session stopped.', 'Open its session');
	await waits(page).getByRole('button').tap();
	await expect(page).toHaveURL(new RegExp(`/local/terminal\\?id=${session}`));
	await open(page, goal);
	await changed(page, (got) => (got.goal.phases = [phase('YOUR_TURN', 'Your turn: merge its branch, then mark its group done.')]));
	await says('Waits on you', 'Your turn: merge its branch, then mark its group done.');
	await changed(page, (got) => Object.assign(got.goal, { progress: 'done', state: 'done' }));
	await says('Done', 'Every group is in.', 'Continue as new goal');

	// Quiet and Pair modes say why there is nothing.
	for (const mode of ['Quiet', 'Pair']) {
		await ok(page, 'SettingsService/SetMode', { mode: `MODE_${mode.toUpperCase()}` });
		await expect(page.getByText(`Goals are hidden in ${mode} mode.`)).toBeVisible();
		await expect(waits(page)).toHaveCount(0);
	}
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	await end(page, dir);
});

test('an approved goal is queued from its own page', async ({ page }) => {
	test.setTimeout(150_000);
	const { dir, goal } = await ready(page);
	const { issueId } = (await get(page, goal)).goal;
	const other = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Waits already', body: 'x' })).issue.id as string;
	await ok(page, 'WorkService/AddWork', { issueId: other, oneShot: true });
	await ok(page, 'IssueService/SetIssueReady', { id: issueId, ready: false });
	await open(page, goal);
	const place = page.getByTestId('queued');

	// Not ready: why, and the way on.
	await expect(waits(page)).toContainText("It isn't marked ready for work, so it can't be queued.");
	await expect(button(page, 'Queue')).toHaveCount(0);
	await button(page, 'Mark ready for work').tap();
	await button(page, 'Queue').tap();
	await expect(place).toHaveText('Queued: number 2 in its repository');
	await expect(page.locator('[data-testid="phase"][aria-current="step"]')).toContainText('Queued: it starts in its turn.');
	await expect(button(page, 'Start goal with Claude Code')).toBeVisible();
	await fits(page, 'a queued goal');
	await place.tap();
	await expect(page).toHaveURL('/work');
	await expect(page.getByTestId('work-item').filter({ hasText: 'Faster reviews' })).toBeVisible();

	await open(page, goal);
	await button(page, 'Take out of the queue').tap();
	await expect(place).toHaveCount(0);
	await expect(page.locator('[data-testid="phase"][aria-current="step"]')).toContainText("it isn't queued");
	await button(page, 'Queue next').tap();
	await expect(place).toHaveText('Queued: next in its repository');
	// Its issue says the same, one tap away.
	await page.getByRole('link', { name: 'Its issue', exact: true }).tap();
	await expect(page).toHaveURL(`/local/issue?id=${issueId}`);
	await expect(place).toHaveText('Queued: next in its repository');
	for (const id of [issueId, other]) await ok(page, 'WorkService/RemoveWork', { issueId: id });
	await end(page, dir);
});

test("the issue's key at the top of its goal's page opens the issue", async ({ page }) => {
	const dir = repo(PLAN);
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const { project } = await ok(page, 'IssueService/CreateProject', { name: 'Taps', prefix: 'TAP' });
	await ok(page, 'IssueService/LinkProjectRepo', { projectId: project.id, path: dir });
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Faster reviews', body: 'x' });
	await ok(page, 'GoalService/StartSetup', { issueId: issue.id, kind: 'claude' });
	await open(page, (await goalFor(page, issue.id))!);
	const key = page.getByRole('link', { name: 'TAP-1', exact: true });
	await expect(key).toBeVisible();
	expect((await key.boundingBox())!.y).toBeLessThan((await waits(page).boundingBox())!.y);
	await fits(page, "a goal with its issue's key");
	await key.tap();
	await expect(page).toHaveURL(`/local/issue?id=${issue.id}`);
	await end(page, dir);
});

test('a waiting plan is approved on the goal page', async ({ page }) => {
	test.setTimeout(150_000);
	const { dir, session, goal } = await setUpHere(page);
	await open(page, goal);
	await expect(page.getByText('Its groups come with its plan.')).toBeVisible();
	await waits(page).getByRole('link', { name: 'Read it' }).tap();
	const card = page.getByTestId('goal-card');
	await expect(card).toContainText('Render only the visible rows');
	await expect(page.getByRole('link', { name: 'Open its session' })).toHaveAttribute('href', new RegExp(`id=${session}`));
	await fits(page, "a goal's plan");
	// Back leads to the goal, with the plan still waiting.
	await back(page).tap();
	await expect(waits(page).getByRole('link', { name: 'Read it' })).toBeVisible();
	await waits(page).getByRole('link', { name: 'Read it' }).tap();
	await card.getByRole('button', { name: 'Approve', exact: true }).tap();

	await expect(page.getByTestId('group-row')).toHaveCount(2);
	await expect(waits(page)).toContainText('Next · group 1 of 2');
	await expect(page.getByTestId('goal-state')).toHaveText('not started');
	expect((await get(page, goal)).goal.progress).toBe('ready');
	await end(page, dir);
});

test('a group shows its steps, plan and history, and its waiting step is ticked', async ({ page }) => {
	test.setTimeout(180_000);
	const { dir, session, goal } = await building(page, ['- [ ] Look at the list — verify: evidence', '- [ ] Print it — verify: `true`']);
	await tell(page, session, 'deviation The list holds one word', 'answer: recorded.');
	await open(page, goal);

	// The running group is open; a tap folds it, and one opens another.
	const group = region(page, 'Group 1');
	await expect(row(page, 1)).toContainText('running · 0 of 2 steps');
	await expect(group).toBeVisible();
	await row(page, 1).tap();
	await expect(group).toHaveCount(0);
	await row(page, 2).tap();
	await expect(region(page, 'Group 2')).toContainText('Show a progress bar');
	await row(page, 1).tap();
	await expect(region(page, 'Group 2')).toHaveCount(0);

	const steps = group.getByTestId('step');
	await expect(steps).toHaveCount(2);
	await expect(group.getByText('Deviation: The list holds one word')).toBeVisible();
	await group.getByText('Approved plan').tap();
	await expect(group.getByTestId('approved-draft')).toContainText('The repository as it is.');
	await expect(group.getByTestId('group-stages')).toContainText('plan: approved by you');
	await expect(group.getByTestId('group-stages').getByTestId('stats-total').first()).toHaveText(/^Plan /);
	await expect(page.getByTestId('setup-stages')).toContainText('facts: approved by you');
	await fits(page, 'a group');
	await steps.first().getByRole('button', { name: 'Tick', exact: true }).tap();
	await expect(steps.first().getByLabel('done')).toBeVisible();
	await expect(row(page, 1)).toContainText('1 of 2 steps');
	await expect(steps.nth(1).getByRole('button', { name: 'Tick with a reason…' })).toBeVisible();

	// Its history, notes, large pull request and a review that runs, which Stop ends.
	await changed(page, (got) => {
		got.history = [{ atMs: String(Date.now()), groupN: 1, text: 'CI failed: test' }, { atMs: String(Date.now()), groupN: 2, text: 'Another group' }];
		Object.assign(got.groups[0], { notes: 'Adds the list.', reviewActive: true, prUrl: `local:${dir}#7`, prOpen: true, largePr: 'This pull request is large.', patchPath: '/tmp/left.patch' });
	});
	await group.getByText('History', { exact: true }).tap();
	await expect(group.getByTestId('group-history').getByRole('listitem')).toHaveText([/CI failed: test/]);
	for (const words of ['Notes: Adds the list.', 'This pull request is large.', 'Unsaved work saved as /tmp/left.patch']) await expect(group).toContainText(words);
	await expect(group.getByRole('link', { name: 'Local PR #7' })).toHaveAttribute('href', /n=7/);
	await fits(page, 'a group with everything');
	const stopped = page.waitForRequest('**/anvil.v1.GoalService/StopFinish');
	await group.getByRole('button', { name: 'Stop', exact: true }).tap();
	expect((await stopped).postDataJSON()).toEqual({ goalId: goal });
	await end(page, dir);
});

test('a group starts with the chosen agent and is marked done', async ({ page }) => {
	test.setTimeout(180_000);
	const { dir, goal } = await setUpHere(page);
	await decide(page, goal, 'Approve');
	// Several groups: one pull request or one each.
	const prs = region(page, 'Properties').getByLabel('Pull requests');
	const before = await prs.inputValue();
	await prs.selectOption({ index: 1 - (await prs.evaluate((e: HTMLSelectElement) => e.selectedIndex)) });
	await expect.poll(async () => JSON.stringify((await get(page, goal)).goal.prs)).not.toBe(before);

	// No session of its own: Start asks which agent.
	await waits(page).getByRole('button', { name: 'Start goal', exact: true }).tap();
	const how = sheet(page, 'Start goal');
	const agent = how.getByLabel('Agent', { exact: true });
	await expect(agent.locator('option').nth(2)).toBeAttached();
	const model = (await agent.locator('option').nth(2).textContent())!.replace('pi · ', '');
	await agent.selectOption({ label: `pi · ${model}` });
	await fits(page, 'starting a goal');
	const started = page.waitForRequest('**/anvil.v1.GoalService/StartGroup');
	await how.getByRole('button', { name: 'Start', exact: true }).tap();
	expect((await started).postDataJSON()).toMatchObject({ goalId: goal, n: 1, kind: 'pi', model });
	await expect(page).toHaveURL(/\/local\/terminal\?id=/);
	const session = new URL(page.url()).searchParams.get('id');
	expect((await get(page, goal)).groups[0]).toMatchObject({ state: 'running', sessionId: session });

	await open(page, goal);
	await expect(region(page, 'Group 1').getByRole('button', { name: 'Open session' })).toBeVisible();
	await region(page, 'Group 1').getByRole('button', { name: 'Group done' }).tap();
	await expect(row(page, 1)).toContainText('done ·');
	expect((await get(page, goal)).groups[0].state).toBe('done');
	await end(page, dir);
});

// ANVIL-485, as on the computer (goals.spec.ts).
test('facts are accepted with feedback', async ({ page }) => {
	test.setTimeout(150_000);
	const { dir, session, goal } = await inSetup(page);
	await tell(page, session, 'facts', 'proposed, waiting');
	await open(page, goal);
	await waits(page).getByRole('link', { name: 'Read it' }).tap();
	await button(page, 'Change fact 2').tap();
	await sheet(page, 'Fact 2').getByLabel('Comment').fill('Keep the bar thin');
	await sheet(page, 'Fact 2').getByRole('button', { name: 'Done' }).tap();
	// A fact not decided yet: only back.
	await button(page, 'Accept fact 1').tap();
	await expect(page.getByTestId('accepted')).toHaveText('1/2 accepted');
	await expect(button(page, 'Send for revision')).toBeVisible();
	await expect(button(page, 'Accept with feedback')).toHaveCount(0);

	await button(page, 'Accept fact 2').tap();
	await expect(button(page, 'Send for revision')).toBeVisible();
	await expect(button(page, 'Accept with feedback')).toBeVisible();
	await fits(page, 'the facts with a remark');
	await button(page, 'Accept with feedback').tap();
	await expect(waits(page)).toBeVisible();
	await tell(page, session, '', 'answer: accepted', 'Keep the bar thin');

	// The facts are done: the plan is taken, and the remark stays with them.
	await tell(page, session, 'plan plan.md', 'proposed, waiting');
	await open(page, goal);
	await page.getByRole('navigation', { name: 'Goal sections' }).getByRole('link', { name: /^Decisions/ }).tap();
	const version = region(page, 'Facts').getByTestId('stage');
	await expect(version).toContainText(/approved with feedback by you/);
	await version.getByText('Version 1').tap();
	await expect(version.getByTestId('facts-feedback')).toContainText('Keep the bar thin');
	await fits(page, 'the facts with their feedback');
	await end(page, dir);
});

test('decisions show their versions, and a correction is added and accepted', async ({ page }) => {
	test.setTimeout(180_000);
	const { dir, session, goal } = await inSetup(page);
	await tell(page, session, 'facts', 'proposed, waiting');
	await open(page, goal);
	await waits(page).getByRole('link', { name: 'Read it' }).tap();
	await button(page, 'Change fact 2').tap();
	await sheet(page, 'Fact 2').getByLabel('Comment').fill('Say where it shows');
	await sheet(page, 'Fact 2').getByRole('button', { name: 'Done' }).tap();
	await button(page, 'Send for revision').tap();
	await expect(waits(page)).toBeVisible();
	await tell(page, session, 'facts', 'proposed, waiting');
	await decide(page, goal, 'Accept all', 'Accept facts');

	await page.getByRole('navigation', { name: 'Goal sections' }).getByRole('link', { name: /^Decisions/ }).tap();
	const versions = region(page, 'Facts').getByTestId('stage');
	await expect(versions).toHaveCount(2);
	await expect(versions.first()).toContainText(/Version 1\s*denied by you/);
	await expect(versions.nth(1)).toContainText(/Version 2\s*approved by you/);
	await expect(versions.nth(1).getByTestId('fact-card').first()).toBeHidden();
	await versions.nth(1).getByText('Version 2').tap();
	await expect(versions.nth(1).getByTestId('fact-card')).toHaveCount(2);
	await expect(versions.nth(1).getByTestId('fact-card').first()).toContainText('A 2,000 line diff scrolls smoothly.');
	await expect(versions.nth(1).getByRole('button', { name: /^From / })).toBeVisible();
	await fits(page, 'the decisions');
	await tell(page, session, 'plan plan.md', 'proposed, waiting');
	await decide(page, goal, 'Approve');
	await page.getByRole('navigation', { name: 'Goal sections' }).getByRole('link', { name: /^Decisions/ }).tap();
	const plan = region(page, 'Plan').getByTestId('stage');
	await expect(plan).toContainText(/approved.* by you/);
	await plan.getByText('Version 1').tap();
	await expect(plan).toContainText('Virtualise the diff.');

	// A sheet closed by a stray tap keeps what was typed.
	const corrections = region(page, 'Corrections');
	await corrections.getByRole('button', { name: 'Add a correction' }).tap();
	const form = sheet(page, 'Add a correction');
	await form.getByLabel('Correction', { exact: true }).fill('It scrolls at **60** frames.');
	await form.getByRole('button', { name: 'Close', exact: true }).tap();
	await corrections.getByRole('button', { name: 'Add a correction' }).tap();
	await expect(form.getByLabel('Correction', { exact: true })).toHaveValue('It scrolls at **60** frames.');
	await form.getByLabel("The plan's wording it replaces").fill('scrolls smoothly');
	await fits(page, 'adding a correction');
	await form.getByRole('button', { name: 'Add', exact: true }).tap();
	await expect(form).toBeHidden();
	const correction = corrections.getByTestId('correction');
	await expect(correction.locator('strong')).toHaveText('60');
	await expect(correction).toContainText('(replaces “scrolls smoothly”)');
	await correction.getByRole('button', { name: 'Accept' }).tap();
	await expect(correction).toContainText('Accepted: review sessions check this wording.');
	await end(page, dir);
});

test('a goal ends with a reason and says what stays', async ({ page }) => {
	test.setTimeout(180_000);
	const { dir, session, goal } = await setUpHere(page);
	// The other issues it closes, named while it is set up; a long title takes several lines.
	const other = `Scroll the notes ${'as long as they get '.repeat(5)}`.trim();
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: other, body: 'x' });
	await tell(page, session, `tool goal_covers ${JSON.stringify({ goal, issues: [issue.id] })}`, 'recorded 1 more');
	await decide(page, goal, 'Approve');
	const covered = page.getByTestId('covers').getByRole('link');
	await expect(covered).toHaveText([new RegExp(other)]);
	await expect(covered).toHaveAttribute('href', new RegExp(`id=${issue.id}`));
	await fits(page, 'a goal that closes another issue');
	// A follow-up opens its New issue session.
	await button(page, 'Goal actions').tap();
	await sheet(page, 'Goal').getByRole('button', { name: /^Follow-up/ }).tap();
	await expect(page).toHaveURL(/\/local\/terminal\?id=/);
	expect(page.url()).not.toContain(session);
	await open(page, goal);

	await changed(page, ({ groups }) => {
		Object.assign(groups[0], { state: 'done', doneBy: 'merge', prUrl: `local:${dir}#7` });
		Object.assign(groups[1], { state: 'closed', prUrl: `local:${dir}#8`, prOpen: true });
	});
	await button(page, 'Goal actions').tap();
	await expect(sheet(page, 'Goal').getByRole('button')).toHaveText(['', /Follow-up/, 'Copy as Markdown', 'End goal here…']);
	await fits(page, "a goal's actions");
	await page.evaluate(() => Object.defineProperty(navigator, 'clipboard', { value: { writeText: async (text: string) => Object.assign(window, { copied: text }) } }));
	await sheet(page, 'Goal').getByRole('button', { name: 'Copy as Markdown' }).tap();
	await expect(sheet(page, 'Goal').getByRole('button', { name: 'Copied' })).toBeVisible();
	expect(await page.evaluate(() => (window as unknown as { copied: string }).copied)).toContain('Virtual list');
	await sheet(page, 'Goal').getByRole('button', { name: 'End goal here…' }).tap();
	const ending = sheet(page, 'End goal here');
	const keeps = ending.getByTestId('end-keeps');
	await expect(keeps.getByRole('listitem')).toHaveText(['Group 1: Virtual list']);
	await expect(keeps.getByRole('link')).toHaveText(['Local PR #8']);
	const go = ending.getByRole('button', { name: 'End goal', exact: true });
	await expect(go).toBeDisabled();
	await ending.getByLabel('Why it ends here').fill('Fast enough now.');
	await fits(page, 'ending a goal');
	await page.unroute('**/anvil.v1.GoalService/GetGoal');
	await go.tap();
	await expect(ending).toBeHidden();
	await expect(waits(page)).toContainText('Ended here');
	await expect(page.getByTestId('goal-waits')).toHaveText('Fast enough now.');
	expect((await get(page, goal)).goal).toMatchObject({ progress: 'ended', endedReason: 'Fast enough now.' });

	// Ended, it can go on as a new goal.
	await waits(page).getByRole('button', { name: 'Continue as new goal' }).tap();
	const how = sheet(page, 'Continue as new goal');
	await how.getByLabel('Agent', { exact: true }).selectOption({ label: 'Claude Code' });
	await fits(page, 'continuing a goal');
	await how.getByRole('button', { name: 'Continue', exact: true }).tap();
	await expect(page).toHaveURL(/\/local\/terminal\?id=/);
	await open(page, goal);
	// What was typed for this goal never reaches the next one.
	const sections = page.getByRole('navigation', { name: 'Goal sections' });
	const adding = sheet(page, 'Add a correction');
	await sections.getByRole('link', { name: /^Decisions/ }).tap();
	await button(page, 'Add a correction').tap();
	await adding.getByLabel('Correction', { exact: true }).fill('Only for the ended goal.');
	await adding.getByRole('button', { name: 'Close', exact: true }).tap();
	await sections.getByRole('link', { name: /^Progress/ }).tap();
	await region(page, 'Properties').getByRole('link', { name: 'Continued by a new goal' }).tap();
	await expect(region(page, 'Properties').getByRole('link', { name: 'Continues an earlier goal' })).toBeVisible();
	await sections.getByRole('link', { name: /^Decisions/ }).tap();
	await button(page, 'Add a correction').tap();
	await expect(adding.getByLabel('Correction', { exact: true })).toHaveValue('');
	await end(page, dir);
});

test('a step that finishes shows without a reload', async ({ page, browser, baseURL }) => {
	test.setTimeout(180_000);
	const { dir, session, goal } = await building(page, ['- [ ] Make the file — verify: `test -f made.txt`', '- [ ] Look at it — verify: evidence']);
	await open(page, goal);
	const steps = region(page, 'Group 1').getByTestId('step');
	await expect(steps).toHaveCount(2);
	await expect(steps.first().getByLabel('open')).toBeVisible();
	await page.evaluate(() => Object.assign(window, { same: true }));

	const computer = await browser.newContext({ viewport: { width: 1280, height: 720 }, baseURL });
	const other = await computer.newPage();
	await other.goto(`/local/terminal?id=${encodeURIComponent(session)}`);
	await expect(screen(other)).toHaveText(/\S/);
	await say(other, 'make made.txt');
	await say(other, 'step 1.1');
	await expect(screen(other)).toContainText('answer: passed');

	await expect(steps.first().getByLabel('done')).toBeVisible({ timeout: 15_000 });
	await expect(row(page, 1)).toContainText('1 of 2 steps');
	expect(await page.evaluate(() => 'same' in window)).toBe(true);
	await computer.close();
	await end(page, dir);
});

test('goals are listed by tab and searched', async ({ page }) => {
	test.setTimeout(150_000);
	// One ended, one whose setup was cancelled, then two in setup.
	const ended = await ready(page);
	await expect.poll(async () => (await api(page, 'GoalService/EndGoal', { id: ended.goal, reason: 'Not needed.' })).ok(), { timeout: 30_000 }).toBe(true);
	// In a project, so the next issues have keys.
	const { project } = await ok(page, 'IssueService/CreateProject', { name: 'Notes', prefix: 'NOTE' });
	await ok(page, 'IssueService/LinkProjectRepo', { projectId: project.id, path: ended.dir });
	const setUp = async (title: string) => {
		const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: ended.dir, type: 'work', title, body: 'x' });
		const { sessionId } = await ok(page, 'GoalService/StartSetup', { issueId: issue.id, kind: 'claude' });
		return { key: issue.key as string, issue: issue.id as string, session: sessionId as string };
	};
	const cancelled = await setUp('Print the notes');
	await ok(page, 'TerminalService/CancelSession', { id: cancelled.session });
	await expect.poll(async () => (await get(page, (await goalFor(page, cancelled.issue))!)).goal.progress).toBe('setup_cancelled');
	const older = await setUp('Sort the notes');
	await setUp('Colour the notes');

	await page.goto('/goals');
	const tabs = page.getByRole('navigation', { name: 'Goals', exact: true });
	const tab = (name: string) => tabs.getByRole('button', { name: new RegExp(`^${name}`) });
	const rows = page.getByTestId('goal-row');
	// The counts are of every goal, the other tests' too.
	const counted = async (name: string, holds: string[]) => {
		const { goals } = await ok(page, 'GoalService/ListGoals', {});
		await expect(tab(name)).toHaveText(new RegExp(`${name}\\s*${goals.filter((g: { progress: string }) => holds.includes(g.progress)).length}$`));
	};
	await counted('Active', ['setup', 'ready']);
	await counted('Finished', ['done', 'ended']);
	await counted('Cancelled', ['setup_cancelled']);
	await expect(tab('Active')).toHaveAttribute('aria-current', 'page');
	// Newest first.
	await expect(rows.first()).toContainText('Colour the notes');
	await expect(rows.nth(1)).toContainText('Sort the notes');
	await fits(page, 'the goals');
	await tab('Cancelled').tap();
	await expect(rows).toHaveText([/Print the notes/]);
	await tab('Finished').tap();
	await expect(rows.first()).toContainText('ended');

	// A search by title, by issue key, and with no match; closed, it filters nothing.
	await tab('Active').tap();
	const all = await rows.count();
	await button(page, 'Search').tap();
	const search = page.getByRole('searchbox', { name: 'Search goals' });
	await expect(search).toBeFocused();
	await search.fill('colour');
	await expect(rows).toHaveText([/Colour the notes/]);
	await expect(tab('Active')).toHaveText(/Active\s*1$/);
	await search.fill(older.key.toLowerCase());
	await expect(rows).toHaveText([/Sort the notes/]);
	await search.fill('no such goal');
	await expect(rows).toHaveCount(0);
	await expect(page.getByText('No goal matches “no such goal”.')).toBeVisible();
	await fits(page, 'a search with no match');
	await button(page, 'Search').tap();
	await expect(search).toHaveCount(0);
	await expect(rows).toHaveCount(all);

	await rows.filter({ hasText: 'Sort the notes' }).tap();
	await expect(page).toHaveURL(/\/local\/goal\?id=/);
	await expect(title(page)).toHaveText('Sort the notes');
	// In setup with nothing to decide yet, its session is one tap away.
	await region(page, 'Properties').getByRole('button', { name: 'Open the setup session' }).tap();
	await expect(page).toHaveURL(`/local/terminal?id=${older.session}`);
	await back(page).tap();
	await back(page).tap();
	await expect(page).toHaveURL('/goals');
	await end(page, ended.dir);
});
