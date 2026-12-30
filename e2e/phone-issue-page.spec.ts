// One issue's page on a phone, in WebKit, the engine an iPhone uses. The desktop's is issues.spec.ts, work-queue.spec.ts and
// goals.spec.ts; both layouts share their behaviour (packages/web/src/lib/issue-page/).
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { basename } from 'node:path';
import { expect, PASSWORD, test } from './anvil.ts';
import { api, repo, say, screen } from './goal.ts';
import { agents, fits, ok, onComputer, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const sheet = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
const region = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const shut = (page: Page, name: string) => sheet(page, name).getByRole('button', { name: 'Close', exact: true }).tap();
const state = (page: Page) => page.getByTestId('issue-state');
const entries = (page: Page) => page.getByTestId('timeline-entry');
const box = (page: Page) => page.getByRole('textbox', { name: 'Write a comment' });
/** The menu's row; one whose words end in "…" opens a sheet of its own. */
async function act(page: Page, name: string) {
	await button(page, 'Issue actions').tap();
	await sheet(page, 'Issue').getByRole('button', { name, exact: true }).tap();
}
async function saved(page: Page, issue: object = {}) {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const made = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Sort the notes', body: 'By **date**.', ...issue });
	return { dir, id: made.issue.id as string };
}
const get = async (page: Page, id: string) => (await ok(page, 'IssueService/GetIssue', { id })).issue as Record<string, any>;
/** A call answered with a refusal, once. */
const refuse = (page: Page, method: string, message: string) =>
	page.route(`**/*IssueService/${method}`, (route) => route.fulfill({ status: 400, json: { code: 'failed_precondition', message } }), { times: 1 });

test('an issue reads top to bottom', async ({ page }) => {
	const body = `By **date**.\n\n| Size | A long heading | Another long heading | And one more |\n| --- | --- | --- | --- |\n| Big | Slow | Slow | Slow |\n\n\`a/path/${'without-a-break'.repeat(8)}\``;
	const name = `Sort the notes ${'as long as they get '.repeat(5)}`.trim();
	const { dir, id } = await saved(page, { title: name, body });
	await ok(page, 'IssueService/AddIssueComment', { id, body: `Look at a/path/${'without-a-break'.repeat(8)}` });
	await page.goto(`/local/issue?id=${id}`);

	await expect(title(page)).toHaveText(name);
	await expect(page.getByRole('region')).toHaveCount(8);
	expect(await page.getByRole('region').evaluateAll((all) => all.map((e) => e.getAttribute('aria-label')))).toEqual(['Issue', 'Properties', 'Goal', 'Pull requests', 'Queue', 'Stats', 'Details', 'Activity']);
	const issue = region(page, 'Issue');
	await expect(issue.getByRole('heading', { name, exact: true })).toBeVisible();
	await expect(state(page)).toHaveText('open');
	await expect(page.getByTestId('issue-body').locator('strong')).toHaveText('date');
	for (const [property, value] of [['Type', 'Work'], ['Lane', 'No lane'], ['Priority', 'No priority'], ['Milestone', 'No milestone']]) await expect(region(page, 'Properties').getByRole('button', { name: new RegExp(`^${property}\\b`) })).toContainText(value);
	await expect(button(page, 'Set up goal')).toBeVisible();
	await expect(button(page, 'Link a pull request')).toBeVisible();
	await expect(page.getByTestId('issue-groomed')).toHaveText('Ready for work: you created it');
	await expect(page.getByTestId('queue-needs-goal')).toBeVisible();
	await expect(region(page, 'Stats').getByTestId('stats')).toBeVisible();
	await expect(region(page, 'Details')).toContainText(basename(dir));
	await expect(entries(page).filter({ hasText: 'You commented' })).toHaveCount(1);
	await fits(page, 'an issue');

	// It follows the issue: a change made elsewhere shows with no reload.
	await ok(page, 'IssueService/SetIssueState', { id, state: 'in_progress' });
	await expect(state(page)).toHaveText('in progress');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('an issue is edited, parked, reopened, closed and archived', async ({ page }) => {
	test.setTimeout(120_000);
	await page.addInitScript(() => Object.defineProperty(navigator, 'clipboard', { value: { writeText: (text: string) => Promise.resolve(void ((globalThis as { copied?: string }).copied = text)) } }));
	const copied = () => page.evaluate(() => (globalThis as { copied?: string }).copied);
	const { dir, id } = await saved(page);
	const milestone = `Spring ${basename(dir)}`;
	await ok(page, 'IssueService/CreateMilestone', { name: milestone });
	await ok(page, 'IssueService/CreateLane', { cwd: dir, name: 'Notes' });
	await page.goto(`/local/issue?id=${id}`);

	// The title and text: closed by a stray tap, what was typed is there again; a refusal keeps it too.
	const edit = sheet(page, 'Edit issue');
	await act(page, 'Edit title and text');
	await edit.getByLabel('Title').fill('Sort every note');
	await edit.getByLabel('Text').fill('By name.');
	await fits(page, 'editing an issue');
	await shut(page, 'Edit issue');
	await act(page, 'Edit title and text');
	await expect(edit.getByLabel('Text')).toHaveValue('By name.');
	await refuse(page, 'EditIssue', 'Not now.');
	await edit.getByRole('button', { name: 'Save' }).tap();
	await expect(edit.getByRole('alert')).toHaveText('Not now.');
	await expect(edit.getByLabel('Title')).toHaveValue('Sort every note');
	await edit.getByRole('button', { name: 'Save' }).tap();
	await expect(edit).toBeHidden();
	await expect(title(page)).toHaveText('Sort every note');
	await expect(page.getByTestId('issue-body')).toHaveText('By name.');
	// Cancel keeps nothing.
	await act(page, 'Edit title and text');
	await edit.getByLabel('Title').fill('Never saved');
	await edit.getByRole('button', { name: 'Cancel' }).tap();
	await act(page, 'Edit title and text');
	await expect(edit.getByLabel('Title')).toHaveValue('Sort every note');
	await shut(page, 'Edit issue');

	// Its properties, each in a sheet.
	const property = (name: string) => region(page, 'Properties').getByRole('button', { name: new RegExp(`^${name}\\b`) });
	for (const [name, choice] of [['Type', 'Bug'], ['Lane', 'Notes'], ['Priority', 'High'], ['Milestone', milestone]]) {
		await property(name).tap();
		if (name === 'Lane') await fits(page, 'the lanes');
		await sheet(page, name).getByRole('radio', { name: choice, exact: true }).tap();
		await expect(sheet(page, name)).toBeHidden();
		await expect(property(name)).toContainText(choice);
	}
	// A new lane has the issue at once; a taken name is refused in the sheet.
	await property('Lane').tap();
	await sheet(page, 'Lane').getByLabel('New lane').fill('notes');
	await button(page, 'Add lane').tap();
	await expect(sheet(page, 'Lane').getByRole('alert')).toContainText('has a lane "notes" already');
	await sheet(page, 'Lane').getByLabel('New lane').fill('Export');
	await button(page, 'Add lane').tap();
	await expect(property('Lane')).toContainText('Export');
	expect(await get(page, id)).toMatchObject({ type: 'bug', lane: 'Export', priority: 'high', milestone });

	// The whole record, copied.
	await act(page, 'Copy as Markdown');
	await expect(button(page, 'Copied')).toBeVisible();
	expect(await copied()).toContain('Sort every note');
	await fits(page, "the issue's actions");
	await shut(page, 'Issue');

	// Parked with a reason, and reopened.
	await act(page, 'Mark in progress');
	await expect(state(page)).toHaveText('in progress');
	await act(page, 'Park…');
	await expect(button(page, 'Park')).toBeDisabled();
	await sheet(page, 'Park issue').getByLabel('Reason').fill('Later.');
	await button(page, 'Park').tap();
	await expect(state(page)).toHaveText('parked');
	await expect(region(page, 'Queue')).toHaveCount(0);
	await expect(entries(page).filter({ hasText: 'Reason: Later.' })).toHaveCount(1);
	await act(page, 'Reopen');
	await expect(state(page)).toHaveText('open');

	// Closed with evidence: a refusal shows in the sheet, with the evidence still there.
	await act(page, 'Close…');
	const close = sheet(page, 'Close issue');
	await close.getByLabel('Evidence').fill('Sorted by hand.');
	await refuse(page, 'SetIssueState', 'Its goal still runs.');
	const go = close.getByRole('button', { name: 'Close', exact: true }).last();
	await go.tap();
	await expect(close.getByRole('alert')).toHaveText('Its goal still runs.');
	await expect(close.getByLabel('Evidence')).toHaveValue('Sorted by hand.');
	await fits(page, 'a refused close');
	await go.tap();
	await expect(close).toBeHidden();
	await expect(state(page)).toHaveText('closed');
	await expect(entries(page).filter({ hasText: 'Evidence (note): Sorted by hand.' })).toHaveCount(1);
	// A text of the history is copied by itself.
	await entries(page).filter({ hasText: 'Sorted by hand.' }).getByRole('button', { name: 'Copy the text' }).tap();
	expect(await copied()).toBe('Evidence (note): Sorted by hand.');

	await act(page, 'Archive');
	await expect(region(page, 'Issue')).toContainText('Archived');
	await button(page, 'Issue actions').tap();
	await expect(sheet(page, 'Issue').getByRole('button', { name: 'Unarchive', exact: true })).toBeVisible();
	await expect(sheet(page, 'Issue').getByRole('button', { name: 'Archive', exact: true })).toHaveCount(0);

	// Off the list, it waits in its repository's fold, closed at first; unarchived, it is back under Done.
	await page.goto('/issues');
	const group = region(page, basename(dir));
	const fold = group.getByTestId('archived-issues');
	await expect(fold.locator('summary')).toHaveText(/^\s*Archived issues\s+1\s*$/);
	await expect(fold.getByRole('link')).toBeHidden();
	await fold.locator('summary').tap();
	await fits(page, 'the archived issues');
	await fold.getByRole('link').tap();
	await expect(state(page)).toHaveText('closed');
	await act(page, 'Unarchive');
	await expect(region(page, 'Issue')).not.toContainText('Archived');
	await page.goto('/issues');
	await page.getByRole('navigation', { name: 'Issue states' }).getByRole('button', { name: /^Done/ }).tap();
	await expect(group.getByTestId('board-card')).toHaveCount(1);
	await expect(fold).toHaveCount(0);
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('a comment is kept until it is sent', async ({ page, context }) => {
	test.setTimeout(120_000);
	const { dir, id } = await saved(page);
	const other = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Print the notes', body: 'B.' })).issue.id as string;
	await page.goto(`/local/issue?id=${id}`);
	await box(page).fill('Half a tho');
	await fits(page, 'a comment');

	// The phone dropped the page while it was in the background: it loads again.
	await page.reload();
	await expect(box(page)).toHaveValue('Half a tho');
	// It is this issue's: another one has its own.
	await page.goto(`/local/issue?id=${other}`);
	await expect(title(page)).toHaveText('Print the notes');
	await expect(box(page)).toHaveValue('');
	await page.goto(`/local/issue?id=${id}`);
	await expect(box(page)).toHaveValue('Half a tho');

	// No connection: it says so, and the text stays, after a reload too.
	await context.setOffline(true);
	await button(page, 'Send').tap();
	await expect(page.getByRole('alert')).toBeVisible();
	await expect(box(page)).toHaveValue('Half a tho');
	await context.setOffline(false);
	await page.reload();
	await expect(box(page)).toHaveValue('Half a tho');

	// The sign-in ended meanwhile.
	await ok(page, 'AccessService/SignOutEverywhere', {});
	await expect(page).toHaveURL(/\/sign-in\?to=/, { timeout: 30_000 });
	await page.getByLabel('Password').fill(PASSWORD);
	await button(page, 'Sign in').tap();
	await expect(box(page)).toHaveValue('Half a tho');

	// On its way the text is still there; once Anvil has it, it goes from the box and from the browser.
	await box(page).fill('A **whole** thought.');
	let answer!: () => void;
	const answered = new Promise<void>((r) => (answer = r));
	await page.route('**/*IssueService/AddIssueComment', async (route) => {
		await answered;
		await route.continue();
	});
	const asked = page.waitForRequest((r) => r.url().endsWith('/AddIssueComment'));
	await button(page, 'Send').tap();
	await asked;
	await expect(button(page, 'Send')).toBeDisabled();
	await expect(box(page)).toHaveValue('A **whole** thought.');
	answer();
	await expect(box(page)).toHaveValue('');
	await expect(entries(page).filter({ hasText: 'You commented' }).locator('strong')).toHaveText('whole');
	await expect(entries(page).filter({ hasText: 'You commented' })).toBeInViewport();
	expect(await page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith('anvil.unsent.')))).toEqual([]);
	await page.reload();
	await expect(entries(page).first()).toBeVisible();
	await expect(box(page)).toHaveValue('');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('activity is filtered, grouped and turned round', async ({ page }) => {
	const { dir, id } = await saved(page);
	await ok(page, 'IssueService/AddIssueComment', { id, body: 'The first word.' });
	await ok(page, 'IssueService/SetIssueState', { id, state: 'in_progress' });
	await ok(page, 'IssueService/AddIssueComment', { id, body: 'The last word.' });
	await page.goto(`/local/issue?id=${id}`);
	const groups = page.getByTestId('activity-state').getByRole('heading');
	const comments = entries(page).filter({ hasText: 'You commented' });

	// As on the desktop: everything, under the state it happened in, newest first.
	await expect(groups).toHaveText(['In progress', 'Open']);
	await expect(comments).toHaveText([/The last word\./, /The first word\./]);
	const all = await entries(page).count();
	expect(all).toBeGreaterThan(2);
	await expect(button(page, `All ${all}`)).toHaveAttribute('aria-pressed', 'true');

	await button(page, 'Comments 2').tap();
	await expect(entries(page)).toHaveCount(2);
	await expect(entries(page)).toHaveText([/The last word\./, /The first word\./]);
	await button(page, `History ${all - 2}`).tap();
	await expect(entries(page)).toHaveCount(all - 2);
	await expect(comments).toHaveCount(0);
	await button(page, /^All/).tap();

	await button(page, 'Newest first').tap();
	await expect(button(page, 'Oldest first')).toBeVisible();
	await expect(groups).toHaveText(['Open', 'In progress']);
	await expect(comments).toHaveText([/The first word\./, /The last word\./]);
	await button(page, 'By state').tap();
	await expect(button(page, 'By state')).toHaveAttribute('aria-pressed', 'false');
	await expect(groups).toHaveCount(0);
	await expect(entries(page)).toHaveCount(all);
	await fits(page, 'activity');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('an issue is marked ready, given an agent and queued', async ({ page }) => {
	test.setTimeout(180_000);
	await agents(page);
	await ok(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: [{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' }, { kind: 'AGENT_KIND_PI', model: 'qwen' }] } } });
	const { dir, id } = await saved(page, { type: 'bug' });
	await ok(page, 'IssueService/SetIssueReady', { id, ready: false });
	const queued = page.getByTestId('queued');
	const agent = region(page, 'Queue').getByLabel('Agent', { exact: true });
	const mine = page.getByRole('switch', { name: 'I merge this one' });
	/** The queued item, as Anvil has it. */
	const put = async (method: string, act: () => Promise<unknown>) => {
		const answer = page.waitForResponse((r) => r.url().endsWith(`/${method}`));
		await act();
		expect((await answer).ok()).toBe(true);
	};
	await page.goto(`/local/issue?id=${id}`);

	// Not ready, it can only be marked; ready, a bug queues as a one-shot, with what was picked before.
	await expect(button(page, 'Queue as one-shot')).toHaveCount(0);
	await expect(mine).toHaveCount(0);
	await button(page, 'Mark ready for work').tap();
	await expect(page.getByTestId('issue-groomed')).toHaveText('Ready for work: you marked it ready');
	await expect(button(page, 'Queue')).toHaveCount(0);
	await agent.selectOption({ label: 'pi · qwen' });
	await mine.tap();
	await expect(mine).toBeChecked();
	await fits(page, 'the queue');
	await button(page, 'Queue as one-shot').tap();
	await expect(queued).toHaveText('Queued: next in its repository, as a one-shot');
	await page.reload();
	await expect(mine).toBeChecked();
	await expect(agent.locator('option:checked')).toHaveText('pi · qwen');

	// Changed on the queued item, and kept there.
	await put('SetWorkAgent', () => agent.selectOption({ label: 'Claude Code · opus' }));
	await put('SetWorkMerge', () => mine.tap());
	await page.reload();
	await expect(queued).toBeVisible();
	await expect(mine).not.toBeChecked();
	await expect(agent.locator('option:checked')).toHaveText('Claude Code · opus');
	// Not ready takes it out of the queue.
	await button(page, 'Not ready').tap();
	await expect(button(page, 'Mark ready for work')).toBeVisible();
	await expect(queued).toHaveCount(0);

	// With an approved goal: Queue, and Queue next before what waits already.
	const goals: string[] = [];
	for (const name of ['Print the notes', 'Bind the notes']) {
		const issue = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: name, body: 'B.' })).issue.id as string;
		const { sessionId } = await ok(page, 'GoalService/StartSetup', { issueId: issue, kind: 'claude', model: '' });
		goals.push(issue);
		await onComputer(page, async () => {
			await page.goto(`/local/terminal?id=${encodeURIComponent(sessionId)}`);
			await expect(screen(page)).toContainText('ready');
			await say(page, 'facts');
			const facts = region(page, 'Facts');
			await facts.getByRole('button', { name: 'Accept all' }).click();
			await facts.getByRole('button', { name: 'Accept facts' }).click();
			await expect(screen(page)).toContainText('answer: accepted');
			await say(page, 'plan plan.md');
			await region(page, 'Proposed plan').getByRole('button', { name: 'Approve', exact: true }).click();
			await expect(screen(page)).toContainText('the goal is ready');
		});
	}
	await page.goto(`/local/issue?id=${goals[0]}`);
	await button(page, 'Queue').tap();
	await expect(queued).toHaveText('Queued: next in its repository');
	await page.goto(`/local/issue?id=${goals[1]}`);
	await button(page, 'Queue next').tap();
	await expect(queued).toHaveText('Queued: next in its repository');
	await page.goto(`/local/issue?id=${goals[0]}`);
	await expect(queued).toHaveText('Queued: number 2 in its repository');
	await button(page, 'Take out of the queue').tap();
	await expect(queued).toHaveCount(0);
	await expect(button(page, 'Queue')).toBeVisible();
	await ok(page, 'WorkService/RemoveWork', { issueId: goals[1] });
	await api(page, 'TerminalService/StopAllTerminals', {});
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('a goal is set up and a pull request linked', async ({ page }) => {
	test.setTimeout(120_000);
	await agents(page);
	const { dir, id } = await saved(page);
	const sent = (method: string) => page.waitForRequest((r) => r.url().endsWith(`/${method}`)).then((r) => r.postDataJSON() as object);
	const opened = async () => {
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		return new URL(page.url()).searchParams.get('id')!;
	};
	const how = sheet(page, 'Set up goal');
	const agent = (of: typeof how) => of.getByLabel('Agent', { exact: true });

	// A pull request of this repository is picked from a list; then it is a link, and the choice is gone.
	execFileSync('sh', ['-c', 'git checkout -q -b feature && git -c user.name=T -c user.email=t@example.com commit -q --allow-empty -m notes && git checkout -q main'], { cwd: dir });
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Notes in order', body: 'Why.' });
	await page.goto(`/local/issue?id=${id}`);
	await button(page, 'Link a pull request').tap();
	const linking = sheet(page, 'Link a pull request');
	await linking.getByLabel('Pull request url').fill('https://example.com/notes');
	await linking.getByRole('button', { name: 'Link', exact: true }).tap();
	await expect(linking.getByRole('alert')).toBeVisible();
	await fits(page, 'linking a pull request');
	await linking.getByRole('button', { name: /^#1 Notes in order/ }).tap();
	await expect(linking).toBeHidden();
	await expect(page.getByTestId('issue-link').getByRole('link', { name: 'Local PR#1' })).toHaveAttribute('href', /^\/local\/pr\?.*n=1/);
	await button(page, 'Link a pull request').tap();
	await expect(linking.getByTestId('local-pr-choice')).toHaveCount(0);
	await shut(page, 'Link a pull request');

	// A goal with one of pi's models; its session's page opens, and the issue shows the goal in place of the button.
	await button(page, 'Set up goal').tap();
	const model = (await agent(how).locator('option').nth(2).textContent())!.replace('pi · ', '');
	await agent(how).selectOption({ label: `pi · ${model}` });
	await fits(page, 'setting up a goal');
	let call = sent('StartSetup');
	await how.getByRole('button', { name: 'Start' }).tap();
	expect(await call).toMatchObject({ issueId: id, kind: 'pi', model });
	const first = await opened();
	await page.goto(`/local/issue?id=${id}`);
	const goal = region(page, 'Issue').getByRole('link', { name: /^Goal: / });
	await expect(goal).toHaveAttribute('href', /^\/local\/goal\?id=/);
	await expect(button(page, 'Set up goal')).toHaveCount(0);
	await fits(page, 'an issue with a goal');
	await ok(page, 'TerminalService/CancelSession', { id: first });

	// A bug is a one-shot only. Its pull request open from the start needs Forgejo: refused in the sheet, which stays to be changed.
	const bug = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Notes go missing', body: 'B.' })).issue.id as string;
	await page.goto(`/local/issue?id=${bug}`);
	await button(page, 'One-shot').tap();
	const shot = sheet(page, 'One-shot');
	await expect(shot.getByLabel('How')).toHaveCount(0);
	await shot.getByRole('switch', { name: 'Open the pull request at the start' }).tap();
	call = sent('OneShot');
	await shot.getByRole('button', { name: 'Start' }).tap();
	expect(await call).toMatchObject({ issueId: bug, kind: 'claude', openPr: true });
	await expect(shot.getByRole('alert')).toContainText('origin on the Forgejo');
	await shot.getByRole('switch', { name: 'Open the pull request at the start' }).tap();
	call = sent('OneShot');
	await shot.getByRole('button', { name: 'Start' }).tap();
	expect(await call).toMatchObject({ issueId: bug, kind: 'claude' });
	const second = await opened();
	await ok(page, 'TerminalService/CancelSession', { id: second });

	// Work started by hand: a shell in a worktree of its own, and the issue in progress.
	const byHand = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Fold the notes', body: 'B.' })).issue.id as string;
	await page.goto(`/local/issue?id=${byHand}`);
	await button(page, 'Start work in a worktree').tap();
	const shell = await opened();
	await page.goto(`/local/issue?id=${byHand}`);
	await expect(state(page)).toHaveText('in progress');
	await api(page, 'TerminalService/CancelSession', { id: shell });

	// Quiet and Pair modes: no goal, no agent; work by hand stays.
	try {
		for (const mode of ['MODE_QUIET', 'MODE_PAIR']) {
			await ok(page, 'SettingsService/SetMode', { mode });
			await page.reload();
			await expect(button(page, 'Start work in a worktree')).toBeVisible();
			await expect(region(page, 'Goal')).toHaveCount(0);
			await expect(region(page, 'Queue').getByLabel('Agent', { exact: true })).toHaveCount(0);
		}
	} finally {
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('every start form opens on the default agent, and starts another when it is picked', async ({ page }) => {
	const { dir, id } = await saved(page);
	const { path: cwd } = await ok(page, 'LocalService/AddRepo', { path: dir });
	await ok(page, 'SettingsService/ChangeSetting', { repoAgent: { cwd, agent: { kind: 'AGENT_KIND_PI', model: 'local/fast' } } });
	// What is started is read off its call, which is refused: no session runs.
	const starts = async (method: string, press: () => Promise<unknown>, what: object) => {
		const sent = new Promise((got) =>
			page.route(`**/anvil.v1.${method}`, (route) => (got(route.request().postDataJSON()), route.fulfill({ status: 400, json: { code: 'failed_precondition', message: 'Not in this test.' } })), { times: 1 })
		);
		await press();
		expect(await sent).toMatchObject(what);
	};

	await page.goto(`/local/issue?id=${id}`);
	await expect(region(page, 'Queue').getByLabel('Agent', { exact: true }).locator('option:checked')).toHaveText('The default agent: pi · local/fast');
	await button(page, 'Set up goal').tap();
	const how = sheet(page, 'Set up goal');
	const agent = how.getByLabel('Agent', { exact: true });
	await expect(agent.locator('option:checked')).toHaveText('pi · local/fast');
	await fits(page, 'a start on the default agent');
	const go = () => how.getByRole('button', { name: 'Start' }).tap();
	await starts('GoalService/StartSetup', go, { kind: 'pi', model: 'local/fast' });
	await agent.selectOption({ label: 'Claude Code' });
	await starts('GoalService/StartSetup', go, { kind: 'claude' });

	await page.goto(`/new-issue?repo=${encodeURIComponent(cwd)}`);
	const picked = page.getByRole('form', { name: 'New issue' }).getByLabel('Agent', { exact: true });
	await expect(picked.locator('option:checked')).toHaveText('pi · local/fast');
	await page.getByLabel('The problem').fill('Notes go missing');
	await starts('TerminalService/StartTerminal', () => button(page, 'Write it up').tap(), { kind: 'pi', model: 'local/fast', purpose: 'issue' });
	await picked.selectOption({ label: 'pi · local/plain' });
	await starts('TerminalService/StartTerminal', () => button(page, 'Write it up').tap(), { kind: 'pi', model: 'local/plain' });

	await page.goto(`/local?repo=${encodeURIComponent(cwd)}`);
	await button(page, 'Session').tap();
	const session = sheet(page, 'New session');
	await expect(session.getByRole('button', { name: 'pi', exact: true })).toHaveAttribute('aria-pressed', 'true');
	await expect(session.getByLabel('pi model', { exact: true }).locator('option:checked')).toHaveText('local/fast');
	const start = () => session.getByRole('button', { name: 'Start', exact: true }).tap();
	await starts('TerminalService/StartTerminal', start, { kind: 'pi', model: 'local/fast' });
	await session.getByRole('button', { name: 'Claude Code', exact: true }).tap();
	await starts('TerminalService/StartTerminal', start, { kind: 'claude' });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});
