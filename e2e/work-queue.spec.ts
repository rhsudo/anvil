// The work queue (goal "A work queue…", group 2): an issue's page queues it (as a one-shot with no approved goal; Queue
// and Queue next once its goal's plan is approved); the Work queue page shows each repository's queue in order, live,
// and moves and removes items.
import { expect, streamsOverHttp, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';
import { toSessionPage } from './dock.ts';
import { api, fake, repo, say, screen, setCommands, setUpGoal, settingsSaved } from './goal.ts';
import { execFileSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { basename, dirname, join } from 'node:path';
import type { Page } from '@playwright/test';
import { pageOf } from '../packages/web/src/lib/title.ts';

/** The reader's mark: only an issue marked ready for work can be queued. */
const ready = (page: Page, id: string) => api(page, 'IssueService/SetIssueReady', { id, ready: true });

test('Queue as one-shot on the issue page; the Work queue page keeps the order, moves and removes', async ({ page }) => {
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	const dir = repo();
	const issue = async (title: string) => {
		const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title, body: 'x' })).json()).issue.id as string;
		await ready(page, id);
		return id;
	};
	const [first, second, urgent] = [await issue('Write the readme'), await issue('Add a licence'), await issue('Fix the build')];

	for (const id of [first, second]) {
		await page.goto(`/local/issue?id=${id}`);
		await page.getByRole('button', { name: 'Queue as one-shot', exact: true }).click();
		await expect(page.getByTestId('queued')).toBeVisible();
	}
	// No goal approved, so no Queue next on the page: the urgent one goes to the front through the API.
	await api(page, 'WorkService/AddWork', { issueId: urgent, next: true, oneShot: true });
	await page.goto(`/local/issue?id=${urgent}`);
	await expect(page.getByTestId('queued')).toHaveText('Queued: next in its repository, as a one-shot');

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
	await expect(page.getByTestId('queued')).toHaveText('Queued: number 2 in its repository, as a one-shot');
	// Taken out here too, and back in at the end.
	await page.getByRole('button', { name: 'Take out of the queue' }).click();
	await expect(page.getByTestId('queued')).toHaveCount(0);
	await page.getByRole('button', { name: 'Queue as one-shot', exact: true }).click();
	await expect(page.getByTestId('queued')).toHaveText('Queued: number 2 in its repository, as a one-shot');
	await page.goto(`/local/issue?id=${urgent}`);
	await expect(page.getByRole('button', { name: 'Queue as one-shot' })).toBeVisible();
	expect(errors).toEqual([]);
});

test('a dropped queue stream shows its error only until it reconnects', async ({ page }) => {
	let dropped = false;
	await streamsOverHttp(page);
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

test("an issue's place in the queue comes back once its stream does", async ({ page }) => {
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: repo(), type: 'bug', title: 'Follow the queue', body: 'x' })).json()).issue.id as string;
	await ready(page, id);
	await api(page, 'WorkService/AddWork', { issueId: id, oneShot: true });
	let down = true;
	await streamsOverHttp(page);
	await page.route('**/anvil.v1.WorkService/WatchWork', (route) => (down ? route.abort() : route.fallback()));
	await page.goto(`/local/issue?id=${id}`);
	const lost = page.getByText('Reconnecting to the work queue');
	await expect(lost).toBeVisible();
	down = false;
	await expect(page.getByTestId('queued')).toHaveText('Queued: next in its repository, as a one-shot');
	await expect(lost).toHaveCount(0);
	await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test('an issue not ready shows only Mark ready for work; marked, Queue as one-shot and Not ready appear, and Queue waits for an approved goal', async ({ page }) => {
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Not yet ready', body: 'x' })).json()).issue.id as string;
	// The reader's own issue starts ready; cleared, it is as one Anvil or an agent made.
	await api(page, 'IssueService/SetIssueReady', { id, ready: false });
	await page.goto(`/local/issue?id=${id}`);
	const mark = page.getByRole('button', { name: 'Mark ready for work' });
	const options = ['Queue as one-shot', 'Not ready'].map((name) => page.getByRole('button', { name, exact: true }));
	const goalOnly = ['Queue', 'Queue next'].map((name) => page.getByRole('button', { name, exact: true }));
	await expect(mark).toBeVisible();
	for (const o of options) await expect(o).toHaveCount(0);
	await mark.click();
	for (const o of options) await expect(o).toBeVisible();
	// The queue takes a goal only once its plan is approved: with none, Queue and Queue next don't show.
	for (const o of goalOnly) await expect(o).toHaveCount(0);
	await expect(mark).toHaveCount(0);
	await page.getByRole('button', { name: 'Not ready', exact: true }).click();
	await expect(mark).toBeVisible();
	await expect(page.getByRole('button', { name: 'Queue', exact: true })).toHaveCount(0);
	// Queued, then its mark cleared: it leaves the queue at once, and marking it again doesn't queue it.
	await mark.click();
	await page.getByRole('button', { name: 'Queue as one-shot', exact: true }).click();
	await expect(page.getByTestId('queued')).toBeVisible();
	await page.getByRole('button', { name: 'Not ready', exact: true }).click();
	await expect(mark).toBeVisible();
	await expect(page.getByTestId('queued')).toHaveCount(0);
	await expect(page.getByText('Reason: marked not ready')).toBeVisible();
	await mark.click();
	for (const o of options) await expect(o).toBeVisible();
	await expect(page.getByTestId('queued')).toHaveCount(0);
});

test('an approved goal is queued from its own page, and taken out there', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	await setUpGoal(page, dir, []);
	const url = page.url();
	const { issueId } = (await (await api(page, 'GoalService/GetGoal', { id: new URL(url).searchParams.get('id') })).json()).goal;
	const other = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Waits already', body: 'x' })).json()).issue.id as string;
	await ready(page, other);
	await api(page, 'WorkService/AddWork', { issueId: other, oneShot: true });
	const place = page.getByTestId('queued');
	const button = (name: string) => page.getByRole('button', { name, exact: true });

	// Its mark cleared elsewhere reaches the open page: why it can't be queued, and the way on.
	await expect(button('Queue')).toBeVisible();
	await api(page, 'IssueService/SetIssueReady', { id: issueId, ready: false });
	await expect(page.getByTestId('queue-not-ready')).toHaveText("It isn't marked ready for work, so it can't be queued.");
	await expect(button('Queue')).toHaveCount(0);
	await button('Mark ready for work').click();
	await button('Queue').click();
	await expect(place).toHaveText('Queued: number 2 in its repository');
	await expect(page.locator('[data-testid="phase"][aria-current="step"]')).toContainText('Queued: it starts in its turn.');
	await expect(button('Start goal with Claude Code')).toBeVisible();
	await place.click();
	await expect(page).toHaveURL(/\/work$/);
	await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('work-item')).toHaveText([/Waits already/, /Add the file/]);

	await page.goto(url);
	await button('Take out of the queue').click();
	await expect(place).toHaveCount(0);
	await button('Queue next').click();
	await expect(place).toHaveText('Queued: next in its repository');
	await page.getByRole('link', { name: 'Its issue', exact: true }).click();
	await expect(page).toHaveURL(new RegExp(`/local/issue\\?id=${issueId}$`));
	await expect(place).toHaveText('Queued: next in its repository');

	// The goal's page asks for its issue again when that stream is lost.
	let down = true;
	await streamsOverHttp(page);
	await page.route('**/anvil.v1.IssueService/WatchIssue', (route) => (down ? route.abort() : route.fallback()));
	const refused = page.waitForEvent('requestfailed', (r) => r.url().endsWith('/WatchIssue'));
	await page.goto(url);
	await refused;
	await expect(page.getByTestId('goal-state')).toBeVisible();
	await expect(page.getByRole('link', { name: 'Its issue', exact: true })).toHaveCount(0);
	down = false;
	await expect(page.getByRole('link', { name: 'Its issue', exact: true })).toBeVisible();
	for (const id of [issueId, other]) await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test("Follow-up on a goal page: the saved issue doesn't join the queue, and the inbox says to set up its goal or queue it as a one-shot", async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	await setUpGoal(page, dir, []);
	// Something already waits in this repository's queue.
	const waiting = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Waiting already', body: 'x' })).json()).issue.id as string;
	await ready(page, waiting);
	await api(page, 'WorkService/AddWork', { issueId: waiting, oneShot: true });

	await page.getByRole('button', { name: 'Follow-up' }).click();
	await toSessionPage(page);
	await expect(screen(page)).toContainText('ready');
	await say(page, 'propose Tidy the follow-up');
	await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
	const approved = page.getByRole('complementary', { name: 'Approved issue' });
	await approved.getByRole('button', { name: 'Save' }).click();
	await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');

	await page.goto('/inbox');
	await expect(page.getByText('A follow-up is saved').first()).toBeVisible();
	await page.goto('/work');
	const queue = page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('work-item');
	await expect(queue).toHaveText([/Waiting already/]);
});

test("Anvil's own issue shows automated on its page, on Issues and in the Work queue, and waits for the reader's mark", async ({ page }) => {
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: "Fix main's CI at abc1234", body: 'x' })).json()).issue.id as string;
	// shortcut: no RPC makes an Anvil-made issue, so this spec's own database (never the reader's) is written directly.
	const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
	try {
		db.prepare("UPDATE issues SET automated = 1, ready = 0, groomed = '' WHERE id = ?").run(id);
		// A `ready` event as it was recorded before grooming: a plain true.
		db.prepare("INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES (?, 'reader', '', 'issue', ?, 'ready', 'false', 'true')").run(Date.now(), id);
	} finally {
		db.close();
	}
	await page.goto(`/local/issue?id=${id}`);
	await expect(page.getByTestId('issue-automated')).toHaveText('automated');
	await expect(page.getByText('You marked it ready for work', { exact: true })).toHaveCount(1);
	await expect(page.getByText('You marked it ready for work: created it', { exact: true })).toHaveCount(1);
	await expect(page.getByRole('button', { name: 'Mark ready for work' })).toBeVisible();
	for (const name of ['Queue', 'Queue next', 'Queue as one-shot', 'Not ready']) await expect(page.getByRole('button', { name, exact: true })).toHaveCount(0);
	await expect(page.getByTestId('issue-groomed')).toHaveCount(0);

	await page.goto('/issues');
	await expect(page.getByTestId('board-card').filter({ hasText: "Fix main's CI at abc1234" }).getByTestId('issue-automated')).toBeVisible();

	await page.goto(`/local/issue?id=${id}`);
	await page.getByRole('button', { name: 'Mark ready for work' }).click();
	await expect(page.getByTestId('issue-groomed')).toHaveText('Ready for work: you marked it ready');
	await page.getByRole('button', { name: 'Queue as one-shot', exact: true }).click();
	await page.goto('/work');
	const row = page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('work-item');
	await expect(row).toHaveText([/Fix main's CI at abc1234/]);
	await expect(row.getByTestId('work-automated')).toHaveText('automated');
	await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test('a Work issue on its page: set up as a goal, not queued as a one-shot, and why; a bug: one-shot only', async ({ page }) => {
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Design it first', body: 'x' })).json()).issue.id as string;
	const oneShot = page.getByRole('button', { name: 'Queue as one-shot', exact: true });
	const why = page.getByTestId('queue-needs-goal');
	const start = (name: string) => page.getByRole('button', { name: `${name} with Claude Code`, exact: true });
	const more = page.getByRole('button', { name: 'More choices' });
	const setUp = page.getByRole('menuitem', { name: /Set up goal/ });
	for (const type of ['work', 'idea']) {
		await api(page, 'IssueService/SetIssueType', { id, type });
		await page.goto(`/local/issue?id=${id}`);
		await expect(why).toHaveText('A Work or Idea issue queues once you have set up its goal: its interview, facts and plan.');
		await expect(start('Set up goal')).toBeVisible();
		await more.click();
		await expect(setUp).toBeVisible();
		await page.keyboard.press('Escape');
		await expect(oneShot).toHaveCount(0);
	}
	await api(page, 'IssueService/SetIssueType', { id, type: 'bug' });
	await page.reload();
	await expect(oneShot).toBeVisible();
	await expect(start('One-shot')).toBeVisible();
	await expect(start('Set up goal')).toHaveCount(0);
	await more.click();
	await expect(page.getByRole('menuitem', { name: /One-shot/ })).toBeVisible();
	await expect(setUp).toHaveCount(0);
	await expect(why).toHaveCount(0);
});

test('Queue as one-shot on the issue page: the queue says so', async ({ page }) => {
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Fix a typo', body: 'x' })).json()).issue.id as string;
	await ready(page, id);
	await page.goto(`/local/issue?id=${id}`);
	await page.getByRole('button', { name: 'Queue as one-shot' }).click();
	await expect(page.getByTestId('queued')).toHaveText('Queued: next in its repository, as a one-shot');
	await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test('Orchestrate on the Work queue page: refused with no point of contact, then on with its session linked, and off; the Goals lane links there', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const tidy = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Tidy the board', body: 'x' })).json()).issue.id as string;
	// Queued, so the section shows the server's control; no pool agents yet, so nothing starts.
	await ready(page, tidy);
	await api(page, 'WorkService/AddWork', { issueId: tidy, oneShot: true });
	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	await section.getByRole('button', { name: 'Orchestrate', exact: true }).click();
	await expect(page.getByRole('alert')).toContainText('point of contact');
	// The queue's next update leaves the refusal there.
	const update = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Queued meanwhile', body: 'x' })).json()).issue.id as string;
	await ready(page, update);
	await api(page, 'WorkService/AddWork', { issueId: update, oneShot: true });
	await expect(section.getByRole('link', { name: 'Queued meanwhile' })).toBeVisible();
	await expect(page.getByRole('alert')).toContainText('point of contact');
	await api(page, 'WorkService/RemoveWork', { issueId: update });

	// Through the Settings page, which keeps the fake CLI commands (no real CLI starts).
	await page.goto('/?section=terminals');
	await page.getByRole('combobox', { name: 'Point of contact' }).click();
	await page.getByRole('option', { name: 'Claude Code' }).click();
	await page.getByRole('switch', { name: 'Point of contact answers everything' }).check();
	await settingsSaved(page);
	await page.goto('/work');
	await section.getByRole('button', { name: 'Orchestrate', exact: true }).click();
	await expect(section.getByTestId('orchestrating')).toHaveText('Orchestrating');
	await expect(section.getByTestId('work-control')).toHaveText('Started');
	await expect(section.getByTestId('contact-agent')).toHaveText('Claude Code');
	await expect(section.getByTestId('contact-session')).toHaveAttribute('href', /\/local\/terminal\?id=.+/);

	// Stop keeps the switch on for the next Start, and it can still be turned off meanwhile.
	await section.getByRole('button', { name: 'Stop', exact: true }).click();
	await expect(section.getByTestId('work-control')).toHaveText('Stopped');
	await expect(section.getByTestId('orchestrating')).toHaveText('Orchestrating');
	await expect(section.getByRole('button', { name: 'Stop orchestrating' })).toBeEnabled();
	await section.getByRole('button', { name: 'Start', exact: true }).click();
	await expect(section.getByTestId('work-control')).toHaveText('Started');
	await expect(section.getByTestId('orchestrating')).toHaveText('Orchestrating');

	// The Goals lane has no switch: only "Orchestrating", a link to its section here.
	await page.goto('/issues');
	const lane = page.getByTestId('swimlane').filter({ hasText: basename(dir) });
	await expect(lane.getByRole('button', { name: 'Orchestrate', exact: true })).toHaveCount(0);
	const link = lane.getByTestId('orchestrating');
	await expect(link).toHaveAttribute('href', `/work#${encodeURIComponent(dir)}`);
	// Repositories added and listed above it, and a short window, put the section below the fold: the link scrolls
	// the page to it.
	const aboves: string[] = [];
	for (let i = 0; i < 6; i++) {
		const above = join(dirname(dir), `0-${basename(dir)}-${i}`);
		mkdirSync(above);
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', 'init', '-q'], { cwd: above });
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', 'commit', '-q', '--allow-empty', '-m', 'base'], { cwd: above });
		expect((await api(page, 'LocalService/AddRepo', { path: above })).ok()).toBe(true);
		aboves.push(above);
	}
	const size = page.viewportSize()!;
	await page.setViewportSize({ width: size.width, height: 480 });
	await link.click();
	await expect(page).toHaveURL(/\/work#/);
	await expect(section).toBeInViewport();
	await page.setViewportSize(size);

	await section.getByRole('button', { name: 'Stop orchestrating' }).click();
	await expect(section.getByRole('button', { name: 'Orchestrate', exact: true })).toBeVisible();
	await expect(section.getByTestId('orchestrating')).toHaveCount(0);
	// Nothing runs, so "Stop after the current goal" is Stopped at once.
	await expect(section.getByTestId('work-control')).toHaveText('Stopped');
	await api(page, 'WorkService/RemoveWork', { issueId: tidy });
	for (const path of aboves) await api(page, 'LocalService/RemoveRepo', { path });

	// A folder that isn't an added repository (an old issue filed from a goal's worktree) gets no section of its own.
	const stray = join(dirname(dir), `stray-${basename(dir)}`);
	mkdirSync(stray);
	execFileSync('git', ['init', '-q'], { cwd: stray });
	await api(page, 'IssueService/CreateIssue', { cwd: stray, type: 'work', title: 'Filed from a worktree', body: 'x' });
	await page.goto('/work');
	await expect(page.getByTestId('work-repository').or(page.getByText('Nothing queued')).first()).toBeVisible();
	await expect(page.getByRole('region', { name: basename(stray), exact: true })).toHaveCount(0);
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
	await settingsSaved(page);
	await page.reload();
	await expect(page.getByRole('switch', { name: 'Point of contact merges PRs' })).toBeChecked();

	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Mine to merge', body: 'x' })).json()).issue.id as string;
	await ready(page, id);
	await page.goto(`/local/issue?id=${id}`);
	await page.getByRole('checkbox', { name: 'I merge this one' }).check();
	await page.getByRole('button', { name: 'Queue as one-shot', exact: true }).click();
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

test('"Since you left" on the Work page: an item that runs, then the same item done, with its PR', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	// A goal set up and approved already: the queue adopts it, with no agent of its own.
	await setUpGoal(page, dir, []);
	const goal = new URL(page.url()).searchParams.get('id')!;
	const id = (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).goal.issueId as string;
	await ready(page, id);
	await api(page, 'WorkService/AddWork', { issueId: id });

	await page.goto('/work');
	// Queuing is not the go-ahead: Start is.
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Start', exact: true }).click();
	const since = page.getByRole('region', { name: 'Since you left' });
	const item = since.getByTestId('since-item').filter({ hasText: 'Add the file' });
	await expect(item).toContainText('running');
	// Its PR opened when the goal's plan was approved.
	await expect(item).toContainText('#1 open');

	// Its mark cleared while it runs: it goes on, and its page says where to stop it. In a second tab of the same browser,
	// the Work page still open: the streams of both leave its calls a connection (ANVIL-381).
	const own = await page.context().newPage();
	await own.goto(`/local/issue?id=${id}`);
	await own.getByRole('button', { name: 'Not ready', exact: true }).click();
	await expect(own.getByRole('button', { name: 'Mark ready for work' })).toBeVisible();
	await expect(own.getByTestId('queued')).toContainText('Running from the work queue');
	await own.getByRole('link', { name: 'Still running: end its goal to stop it' }).click();
	await expect(own).toHaveURL(new RegExp(`/local/goal\\?id=${goal}$`));
	await expect(own.getByRole('button', { name: 'End goal here…' })).toBeVisible();
	await own.close();
	await expect(item).toContainText('running');

	// Its goal ends: the item leaves the queue, and the report says why in plain words, live. End waits out the
	// start of group 1 the queue began.
	await expect.poll(async () => (await api(page, 'GoalService/EndGoal', { id: goal, reason: 'not needed' })).ok(), { timeout: 30_000 }).toBe(true);
	await expect(item).toContainText('ended', { timeout: 15_000 });
	await expect(page.getByTestId('work-item').filter({ hasText: 'Add the file' })).toHaveCount(0);
});

test('Start, Stop and Stop after the current goal on a repository\'s queue; Move and Remove stay, and there is no Skip', async ({ page }) => {
	test.setTimeout(60_000);
	await setCommands(page, fake);
	const dir = repo();
	// A goal set up and approved already: the queue adopts it once started, with no agent of its own.
	await setUpGoal(page, dir, []);
	const goal = new URL(page.url()).searchParams.get('id')!;
	const first = (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).goal.issueId as string;
	const second = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Next in line', body: 'x' })).json()).issue.id as string;
	for (const [id, oneShot] of [[first, false], [second, true]] as const) {
		await ready(page, id);
		await api(page, 'WorkService/AddWork', { issueId: id, oneShot });
	}

	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const state = section.getByTestId('work-control');
	const item = (title: string) => section.getByTestId('work-item').filter({ hasText: title });
	const press = (name: string) => section.getByRole('button', { name, exact: true }).click();
	// Every row names its kind, queued or running.
	const expectKinds = async () => {
		await expect(item('Add the file').getByTestId('work-kind')).toHaveText('goal');
		await expect(item('Next in line').getByTestId('work-kind')).toHaveText('one-shot');
	};
	await expectKinds();
	// The repository's open PRs from queued work, of the limit: none yet.
	await expect(section.getByTestId('open-prs')).toHaveText('0 of 3 PRs open');
	// Stopped after queuing: nothing starts. The runner acts within milliseconds of a change; a second is ample.
	await expect(state).toHaveText('Stopped');
	await expect(section.getByRole('button', { name: 'Stop', exact: true })).toBeDisabled();
	await page.waitForTimeout(1000);
	await expect(item('Add the file').getByText('running')).toHaveCount(0);

	await press('Start');
	await expect(state).toHaveText('Started');
	await expect(item('Add the file').getByText('running')).toBeVisible();
	await expectKinds();
	// The runner's status names what runs.
	await expect(section.getByTestId('work-status')).toContainText('Running: Add the file');

	// Stop starts nothing new and pauses the running goal's session; its item stays, and Start reopens the session.
	const session = async () => (await (await api(page, 'GoalService/GetGoal', { id: goal })).json()).groups[0].sessionId as string;
	await expect.poll(session, { timeout: 15_000 }).toBeTruthy();
	const terminal = await page.context().newPage();
	await terminal.goto(`/local/terminal?id=${await session()}`);
	const button = (name: string) => terminal.locator('main').getByRole('button', { name, exact: true });
	await expect(button('Pause')).toBeVisible({ timeout: 15_000 });
	await press('Stop');
	await expect(state).toHaveText('Stopped');
	await expect(button('Resume')).toBeVisible({ timeout: 15_000 });
	await expect(item('Add the file').getByText('running')).toBeVisible();

	await press('Start');
	await expect(state).toHaveText('Started');
	await expect(button('Pause')).toBeVisible({ timeout: 15_000 });
	await terminal.close();
	await press('Stop after the current goal');
	await expect(state).toHaveText('Stopping after the current goal');
	// Its goal ends: the queue stops, and the next item waits.
	await expect.poll(async () => (await api(page, 'GoalService/EndGoal', { id: goal, reason: 'not needed' })).ok(), { timeout: 30_000 }).toBe(true);
	await expect(item('Add the file')).toHaveCount(0, { timeout: 15_000 });
	await expect(state).toHaveText('Stopped');
	await page.waitForTimeout(1000);
	await expect(item('Next in line').getByText('running')).toHaveCount(0);

	// Move and Remove are as they were; nothing skips.
	await expect(section.getByRole('button', { name: 'Move Next in line up' })).toBeVisible();
	await expect(section.getByRole('button', { name: 'Move Next in line down' })).toBeVisible();
	await expect(page.getByRole('button', { name: /Skip/ })).toHaveCount(0);
	await section.getByRole('button', { name: 'Remove Next in line from the queue' }).click();
	// Its issues keep the section (for Orchestrate); the queue is empty.
	await expect(section.getByTestId('work-item')).toHaveCount(0);
});

test('a repository with nothing queued shows its real control', async ({ page }) => {
	const [dir, stray] = [repo(), repo()];
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	// A started folder that isn't an added repository (a removed one, an old goal's worktree).
	expect((await api(page, 'WorkService/SetWorkControl', { cwd: stray, control: 'WORK_CONTROL_STARTED' })).ok()).toBe(true);
	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const state = section.getByTestId('work-control');
	const start = section.getByRole('button', { name: 'Start', exact: true });
	await expect(state).toHaveText('Stopped');
	await start.click();
	await expect(state).toHaveText('Started');
	await expect(start).toBeDisabled();
	await page.reload();
	await expect(state).toHaveText('Started');
	await expect(start).toBeDisabled();
	// Started comes from the queue's stream, which names the stray folder too: it has arrived, and gets no section.
	await expect(page.getByRole('region', { name: basename(stray), exact: true })).toHaveCount(0);
	await section.getByRole('button', { name: 'Stop', exact: true }).click();
	await expect(state).toHaveText('Stopped');
	await expect(start).toBeEnabled();
	await api(page, 'WorkService/SetWorkControl', { cwd: stray, control: 'WORK_CONTROL_STOPPED' });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('an issue names its agent: picked from the pool, shown on the Work queue, kept as a copy, and cleared', async ({ page }) => {
	const agents = async (list: object[]) => expect((await api(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: list } } })).ok()).toBe(true);
	// Its queue is never started, so no agent takes anything.
	await agents([
		{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' },
		{ kind: 'AGENT_KIND_PI', model: 'qwen' }
	]);
	try {
		const dir = repo();
		const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Picked agent', body: 'x' })).json()).issue.id as string;
		await ready(page, id);
		await page.goto(`/local/issue?id=${id}`);
		const field = page.getByRole('combobox', { name: 'Agent' });
		await expect(field).toHaveText("The pool's turn");
		await field.click();
		await page.getByRole('option', { name: 'pi · qwen' }).click();
		// Only a one-shot takes a named agent: a goal runs in its own work session.
		await page.getByRole('button', { name: 'Queue as one-shot', exact: true }).click();
		await expect(page.getByTestId('queued')).toBeVisible();

		const shown = page.getByTestId('work-item').filter({ hasText: 'Picked agent' }).getByTestId('work-agent');
		await page.goto('/work');
		await expect(shown).toHaveText('pi · qwen (named)');
		// The pool changes: the pick is a copy, and stays.
		await agents([{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' }]);
		await page.goto(`/local/issue?id=${id}`);
		await expect(field).toHaveText('pi · qwen');

		// The pool's turn clears it, kept by the server.
		await field.click();
		const saved = page.waitForResponse('**/anvil.v1.WorkService/SetWorkAgent');
		await page.getByRole('option', { name: "The pool's turn" }).click();
		expect((await saved).ok()).toBe(true);
		await page.reload();
		await expect(field).toHaveText("The pool's turn");
		await page.goto('/work');
		await expect(page.getByTestId('work-item').filter({ hasText: 'Picked agent' })).toBeVisible();
		await expect(shown).toHaveText("the pool's turn");
		await api(page, 'WorkService/RemoveWork', { issueId: id });
	} finally {
		await agents([]);
	}
});

test("a repository's default agent: picked in its section, shown on what waits, on the Overview and the board, and cleared", async ({ page }) => {
	const agents = async (list: object[]) => expect((await api(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: list } } })).ok()).toBe(true);
	await agents([
		{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' },
		{ kind: 'AGENT_KIND_PI', model: 'qwen' }
	]);
	const dir = repo();
	const name = basename(dir);
	await api(page, 'LocalService/AddRepo', { path: dir });
	const ids: string[] = [];
	try {
		// Its queue is never started, so no agent takes anything.
		for (const [title, agent] of [['Nobody named', undefined], ['Opus named', { kind: 'AGENT_KIND_CLAUDE', model: 'opus' }]] as const) {
			const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title, body: 'x' })).json()).issue.id as string;
			await ready(page, id);
			expect((await api(page, 'WorkService/AddWork', { issueId: id, oneShot: true, agent })).ok()).toBe(true);
			ids.push(id);
		}
		await page.goto('/work');
		const field = `${name}'s default agent`;
		const shown = page.getByRole('region', { name, exact: true }).getByTestId('work-agent');
		await expect(combobox(page, field)).toHaveText(/^None/);
		await expect(shown).toHaveText(["the pool's turn", 'Claude Code · opus (named)']);
		await choose(page, field, 'pi · qwen');
		await expect(shown).toHaveText(['pi · qwen (the default)', 'Claude Code · opus (named)']);
		// Kept, though the agent leaves Settings › Agents.
		await agents([{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' }]);
		await page.reload();
		await expect(combobox(page, field)).toHaveText('pi · qwen');

		await page.goto('/overview');
		const next = page.getByTestId('next-repo').filter({ hasText: name });
		await expect(next).toContainText('Nobody named · pi · qwen (the default)');
		await expect(next).toContainText('Opus named · Claude Code · opus (named)');
		await page.goto('/issues');
		await page.getByRole('tab', { name: /^Ready for work/ }).click();
		await expect(page.getByTestId('board-card').filter({ hasText: 'Nobody named' }).getByTestId('queued-agent')).toHaveText('pi · qwen (the default)');

		await page.goto('/work');
		await choose(page, field, /^None/);
		await expect(shown).toHaveText(["the pool's turn", 'Claude Code · opus (named)']);
		await page.reload();
		await expect(shown).toHaveCount(2);
		await expect(combobox(page, field)).toHaveText(/^None/);
	} finally {
		for (const issueId of ids) await api(page, 'WorkService/RemoveWork', { issueId });
		await agents([]);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test("the Work queue page's status: nothing queued, main's red CI holding the head, then running once it is green", async ({ page }) => {
	test.setTimeout(60_000);
	await setCommands(page, fake);
	const agents = async (list: object[]) => expect((await api(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: list } } })).ok()).toBe(true);
	const dir = repo();
	await api(page, 'LocalService/AddRepo', { path: dir });
	const created = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Held by main', body: 'x' })).json()).issue;
	const id = created.id as string;
	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const status = section.getByTestId('work-status');
	await expect(status).toHaveText('Nothing queued');

	// shortcut: main's CI is the Forgejo watcher's record; with no forge here, this spec's own database (never the
	// reader's) gets it directly.
	const url = (sha: string) => `http://forge.test/o/r/commit/${sha}`;
	const runUrl = 'http://forge.test/o/r/actions/runs/1/jobs/0';
	const mainCi = (state: string, sha: string, run = false) => {
		const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
		try {
			db.prepare("INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES (?, 'system', 'forgejo', 'ci', 'o/r:main', 'base_ci', 'null', ?)").run(
				Date.now(),
				JSON.stringify({ cwd: created.cwd, sha, state, url: run ? runUrl : url(sha), run })
			);
		} finally {
			db.close();
		}
	};
	await agents([{ kind: 'AGENT_KIND_CLAUDE', model: '' }]);
	try {
		mainCi('failed', 'm1', true);
		await ready(page, id);
		await api(page, 'WorkService/AddWork', { issueId: id, oneShot: true });
		await section.getByRole('button', { name: 'Start', exact: true }).click();
		await expect(status).toContainText("Waiting for main's CI (failed)");
		await expect(status.getByRole('link', { name: "main's run" })).toHaveAttribute('href', runUrl);

		// A new head still holds it: its commit while it has no run.
		mainCi('pending', 'm2');
		await api(page, 'IssueService/AddIssueComment', { id, body: 'main runs again' });
		await expect(status).toContainText("Waiting for main's CI (pending)");
		await expect(status.getByRole('link', { name: "main's commit" })).toHaveAttribute('href', url('m2'));

		// Green, then any recorded change runs the queue: the head starts, and the status names it.
		mainCi('passed', 'm2');
		await api(page, 'IssueService/AddIssueComment', { id, body: 'main is green' });
		await expect(status).toContainText('Running: Held by main');
	} finally {
		// Its goal ends, so the next test's agents are free (End waits out a group start under way).
		const goals = (await (await api(page, 'GoalService/ListGoals', {})).json()).goals as { id: string; issueId: string }[];
		const goal = goals.find((g) => g.issueId === id);
		if (goal) await expect.poll(async () => (await api(page, 'GoalService/EndGoal', { id: goal.id, reason: 'test over' })).ok(), { timeout: 30_000 }).toBe(true);
		await agents([]);
	}
});

test("the open-PR limit holding a started queue shows the server's status on the Work queue page", async ({ page }) => {
	// The server's numbers at the limit, as one WatchWork message: a Connect stream body is envelopes (a flag byte, a
	// 4-byte big-endian length, the JSON), ended by an end-stream envelope (flag 2).
	const envelope = (flag: number, body: object) => {
		const json = Buffer.from(JSON.stringify(body));
		const head = Buffer.alloc(5);
		head.writeUInt8(flag, 0);
		head.writeUInt32BE(json.length, 1);
		return Buffer.concat([head, json]);
	};
	const cwd = '/tmp/anvil-e2e-at-the-limit';
	const message = {
		repositories: [
			{
				cwd,
				name: 'at-the-limit',
				control: 'WORK_CONTROL_STARTED',
				openPrs: 3,
				prLimit: 3,
				items: [{ issueId: 'x', title: 'Waits its turn', state: 'WORK_STATE_QUEUED' }],
				status: { kind: 'WORK_STATUS_KIND_PR_LIMIT', text: '3 of 3 PRs open: waiting for one to merge or close', prUrls: ['http://forge/o/r/pulls/7'] }
			}
		]
	};
	await streamsOverHttp(page);
	await page.route('**/anvil.v1.WorkService/WatchWork', (route) =>
		route.fulfill({ status: 200, contentType: 'application/connect+json', body: Buffer.concat([envelope(0, message), envelope(2, {})]) })
	);
	await page.goto('/work');
	const section = page.getByRole('region', { name: 'at-the-limit', exact: true });
	await expect(section.getByTestId('open-prs')).toHaveText('3 of 3 PRs open');
	const status = section.getByTestId('work-status');
	await expect(status).toContainText('3 of 3 PRs open: waiting for one to merge or close');
	await expect(status.getByRole('link', { name: '#7' })).toHaveAttribute('href', 'http://forge/o/r/pulls/7');
	await page.unroute('**/anvil.v1.WorkService/WatchWork');
});

test("the back link on an issue and a goal names the page the tab came from and returns to it; opened fresh, their list", async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Go back to the queue', body: 'x' })).json()).issue.id as string;
	await ready(page, id);
	await api(page, 'WorkService/AddWork', { issueId: id, oneShot: true });
	const back = page.getByRole('link', { name: /^← / });

	await page.goto(`/local/issue?id=${id}`);
	await expect(page.getByRole('heading', { name: 'Go back to the queue' })).toBeVisible();
	await expect(back).toHaveText('← Issues');
	await expect(back).toHaveAttribute('href', '/issues');

	await page.goto('/work');
	await page.getByRole('link', { name: 'Go back to the queue' }).click();
	await expect(back).toHaveText('← Work queue');
	await page.reload();
	await expect(page.getByRole('heading', { name: 'Go back to the queue' })).toBeVisible();
	await expect(back).toHaveText('← Work queue');
	await back.click();
	await expect(page).toHaveURL(/\/work$/);
	await api(page, 'WorkService/RemoveWork', { issueId: id });

	await setUpGoal(page, dir, []);
	const goal = page.url();
	await page.goto('/inbox');
	// The tab has moved to the Inbox, so the goal's address is a page opened fresh, not a reload.
	await expect(page.getByRole('tablist', { name: 'Open tabs' }).getByRole('tab', { selected: true })).toHaveText('Inbox');
	await page.goto(goal);
	await expect(page.getByTestId('goal-state')).toBeVisible();
	await expect(back).toHaveText('← Goals');
	const { access } = await (await api(page, 'AccessService/GetAccess', {})).json();
	const title = pageOf(await page.title(), access.name);
	await page.getByRole('link', { name: /^Issue: / }).click();
	await expect(page).toHaveURL(/\/local\/issue\?id=/);
	await expect(back).toHaveText(`← ${title}`);
	await back.click();
	await expect(page).toHaveURL(goal);
	// Returning is not a visit from the issue: the goal's link doesn't point back at it.
	await expect(back).toHaveText('← Goals');
});
