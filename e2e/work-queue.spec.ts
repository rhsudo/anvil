// The work queue (goal "A work queue…", group 2): an issue's page queues it (Queue at the end, Queue next at the
// front); the Work queue page shows each repository's queue in order, live, and moves and removes items.
import { expect, test } from './anvil.ts';
import { toSessionPage } from './dock.ts';
import { api, fake, repo, say, screen, setCommands, setUpGoal } from './goal.ts';
import { execFileSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { basename, dirname, join } from 'node:path';
import type { Page } from '@playwright/test';

/** The reader's mark: only an issue marked ready for work can be queued. */
const ready = (page: Page, id: string) => api(page, 'IssueService/SetIssueReady', { id, ready: true });

test('Queue and Queue next on the issue page; the Work queue page keeps the order, moves and removes', async ({ page }) => {
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	const dir = repo();
	const issue = async (title: string) => {
		const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'x' })).json()).issue.id as string;
		await ready(page, id);
		return id;
	};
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

test('an issue not ready shows only Mark ready for work; marked, the queue options and Not ready appear', async ({ page }) => {
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Not yet ready', body: 'x' })).json()).issue.id as string;
	// The reader's own issue starts ready; cleared, it is as one Anvil or an agent made.
	await api(page, 'IssueService/SetIssueReady', { id, ready: false });
	await page.goto(`/local/issue?id=${id}`);
	const mark = page.getByRole('button', { name: 'Mark ready for work' });
	const options = ['Queue', 'Queue next', 'Queue as one-shot', 'Not ready'].map((name) => page.getByRole('button', { name, exact: true }));
	await expect(mark).toBeVisible();
	for (const o of options) await expect(o).toHaveCount(0);
	await mark.click();
	for (const o of options) await expect(o).toBeVisible();
	await expect(mark).toHaveCount(0);
	await page.getByRole('button', { name: 'Not ready', exact: true }).click();
	await expect(mark).toBeVisible();
	await expect(page.getByRole('button', { name: 'Queue', exact: true })).toHaveCount(0);
	// Queued, then its mark cleared: it stays queued, and can be marked ready again from its page.
	await mark.click();
	await page.getByRole('button', { name: 'Queue', exact: true }).click();
	await page.getByRole('button', { name: 'Not ready', exact: true }).click();
	await expect(page.getByTestId('queued')).toBeVisible();
	await mark.click();
	await expect(page.getByRole('button', { name: 'Not ready', exact: true })).toBeVisible();
	await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test('Follow-up on a goal page: the issue the reader approved and saved joins the head of the queue', async ({ page }) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	await setUpGoal(page, dir, []);
	// Something already waits in this repository's queue.
	const waiting = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Waiting already', body: 'x' })).json()).issue.id as string;
	await ready(page, waiting);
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
	await page.getByRole('button', { name: 'Queue', exact: true }).click();
	await page.goto('/work');
	const row = page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('work-item');
	await expect(row).toHaveText([/Fix main's CI at abc1234/]);
	await expect(row.getByTestId('work-automated')).toHaveText('automated');
	await api(page, 'WorkService/RemoveWork', { issueId: id });
});

test('Queue as one-shot on the issue page: the queue says so', async ({ page }) => {
	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Fix a typo', body: 'x' })).json()).issue.id as string;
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
	const tidy = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Tidy the board', body: 'x' })).json()).issue.id as string;
	// Queued, so the section shows the server's control; no pool agents yet, so nothing starts.
	await ready(page, tidy);
	await api(page, 'WorkService/AddWork', { issueId: tidy });
	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	await section.getByRole('button', { name: 'Orchestrate', exact: true }).click();
	await expect(page.getByRole('alert')).toContainText('point of contact');

	// Through the Settings page, which keeps the fake CLI commands (no real CLI starts).
	await page.goto('/?section=terminals');
	await page.getByRole('combobox', { name: 'Point of contact' }).click();
	await page.getByRole('option', { name: 'Claude Code' }).click();
	await page.getByRole('switch', { name: 'Point of contact answers everything' }).check();
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	await page.goto('/work');
	await section.getByRole('button', { name: 'Orchestrate', exact: true }).click();
	await expect(section.getByTestId('orchestrating')).toHaveText('Orchestrating');
	await expect(section.getByTestId('work-control')).toHaveText('Started');
	await expect(section.getByTestId('contact-agent')).toHaveText('Claude Code');
	await expect(section.getByTestId('contact-session')).toHaveAttribute('href', /\/local\/terminal\?id=.+/);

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
	await page.setViewportSize({ width: size.width, height: 240 });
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
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	await page.reload();
	await expect(page.getByRole('switch', { name: 'Point of contact merges PRs' })).toBeChecked();

	const dir = repo();
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Mine to merge', body: 'x' })).json()).issue.id as string;
	await ready(page, id);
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
	await ready(page, id);
	await api(page, 'WorkService/AddWork', { issueId: id });

	await page.goto('/work');
	// Queuing is not the go-ahead: Start is.
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Start', exact: true }).click();
	const since = page.getByRole('region', { name: 'Since you left' });
	const item = since.getByTestId('since-item').filter({ hasText: 'Overnight item' });
	await expect(item).toContainText('running');
	await expect(item).toContainText('no PR');

	// Its goal stops: the item leaves the queue, and the report says why in plain words, live.
	await api(page, 'TerminalService/CancelSession', { id: setup.sessionId });
	await expect(item).toContainText('setup cancelled', { timeout: 15_000 });
	await expect(page.getByTestId('work-item').filter({ hasText: 'Overnight item' })).toHaveCount(0);
});

test('Start, Stop and Stop after the current goal on a repository\'s queue; Move and Remove stay, and there is no Skip', async ({ page }) => {
	test.setTimeout(60_000);
	await setCommands(page, fake);
	const dir = repo();
	const create = async (title: string) => (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'x' })).json()).issue.id as string;
	const [first, second] = [await create('Adopted goal'), await create('Next in line')];
	// A goal set up already: the queue adopts it once started, with no agent of its own.
	const setup = await (await api(page, 'GoalService/StartSetup', { issueId: first, kind: 'claude' })).json();
	for (const id of [first, second]) {
		await ready(page, id);
		await api(page, 'WorkService/AddWork', { issueId: id });
	}

	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const state = section.getByTestId('work-control');
	const item = (title: string) => section.getByTestId('work-item').filter({ hasText: title });
	const press = (name: string) => section.getByRole('button', { name, exact: true }).click();
	// The repository's open PRs from queued work, of the limit: none yet.
	await expect(section.getByTestId('open-prs')).toHaveText('0 of 3 PRs open');
	// Stopped after queuing: nothing starts. The runner acts within milliseconds of a change; a second is ample.
	await expect(state).toHaveText('Stopped');
	await expect(section.getByRole('button', { name: 'Stop', exact: true })).toBeDisabled();
	await page.waitForTimeout(1000);
	await expect(item('Adopted goal').getByText('running')).toHaveCount(0);

	await press('Start');
	await expect(state).toHaveText('Started');
	await expect(item('Adopted goal').getByText('running')).toBeVisible();
	// The runner's status names what runs.
	await expect(section.getByTestId('work-status')).toContainText('Running: Adopted goal');

	// Stop starts nothing new; the running goal carries on.
	await press('Stop');
	await expect(state).toHaveText('Stopped');
	await page.waitForTimeout(1000);
	await expect(item('Adopted goal').getByText('running')).toBeVisible();

	await press('Start');
	await expect(state).toHaveText('Started');
	await press('Stop after the current goal');
	await expect(state).toHaveText('Stopping after the current goal');
	// Its goal ends: the queue stops, and the next item waits.
	await api(page, 'TerminalService/CancelSession', { id: setup.sessionId });
	await expect(item('Adopted goal')).toHaveCount(0, { timeout: 15_000 });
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

test('an issue names its agent: picked from the pool, shown on the Work queue, kept as a copy, and cleared', async ({ page }) => {
	const agents = async (list: object[]) => expect((await api(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: list } } })).ok()).toBe(true);
	// Its queue is never started, so no agent takes anything.
	await agents([
		{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' },
		{ kind: 'AGENT_KIND_PI', model: 'qwen' }
	]);
	try {
		const dir = repo();
		const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Picked agent', body: 'x' })).json()).issue.id as string;
		await ready(page, id);
		await page.goto(`/local/issue?id=${id}`);
		const field = page.getByRole('combobox', { name: 'Agent' });
		await expect(field).toHaveText("The pool's turn");
		await field.click();
		await page.getByRole('option', { name: 'pi · qwen' }).click();
		await page.getByRole('button', { name: 'Queue', exact: true }).click();
		await expect(page.getByTestId('queued')).toBeVisible();

		const shown = page.getByTestId('work-item').filter({ hasText: 'Picked agent' }).getByTestId('work-agent');
		await page.goto('/work');
		await expect(shown).toHaveText('pi · qwen');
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
		await expect(shown).toHaveCount(0);
		await api(page, 'WorkService/RemoveWork', { issueId: id });
	} finally {
		await agents([]);
	}
});

test("the Work queue page's status: nothing queued, main's CI holding the head, then running once it is green", async ({ page }) => {
	test.setTimeout(60_000);
	await setCommands(page, fake);
	const agents = async (list: object[]) => expect((await api(page, 'SettingsService/UpdateSettings', { settings: { agents: { agents: list } } })).ok()).toBe(true);
	const dir = repo();
	await api(page, 'LocalService/AddRepo', { path: dir });
	const created = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Held by main', body: 'x' })).json()).issue;
	const id = created.id as string;
	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const status = section.getByTestId('work-status');
	await expect(status).toHaveText('Nothing queued');

	// shortcut: main's CI is the Forgejo watcher's record; with no forge here, this spec's own database (never the
	// reader's) gets it directly.
	const url = 'http://forge.test/o/r/commit/m1';
	const mainCi = (state: string) => {
		const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
		try {
			db.prepare("INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES (?, 'system', 'forgejo', 'ci', 'o/r:main', 'base_ci', 'null', ?)").run(
				Date.now(),
				JSON.stringify({ cwd: created.cwd, sha: 'm1', state, url })
			);
		} finally {
			db.close();
		}
	};
	await agents([{ kind: 'AGENT_KIND_CLAUDE', model: '' }]);
	try {
		mainCi('pending');
		await ready(page, id);
		await api(page, 'WorkService/AddWork', { issueId: id });
		await section.getByRole('button', { name: 'Start', exact: true }).click();
		await expect(status).toContainText("Waiting for main's CI (pending)");
		await expect(status.getByRole('link', { name: "main's run" })).toHaveAttribute('href', url);

		// Green, then any recorded change runs the queue: the head starts, and the status names it.
		mainCi('passed');
		await api(page, 'IssueService/AddIssueComment', { id, body: 'main is green' });
		await expect(status).toContainText('Running: Held by main (setting up)');
	} finally {
		// Its goal stops, so the next test's agents are free.
		const goals = (await (await api(page, 'GoalService/ListGoals', {})).json()).goals as { issueId: string; sessionId: string }[];
		const goal = goals.find((g) => g.issueId === id);
		if (goal) await api(page, 'TerminalService/CancelSession', { id: goal.sessionId });
		await agents([]);
	}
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
		for (const id of [first, second]) {
			await ready(page, id);
			await api(page, 'WorkService/AddWork', { issueId: id });
		}
		await api(page, 'WorkService/SetWorkControl', { cwd: dir, control: 'WORK_CONTROL_STARTED' });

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
