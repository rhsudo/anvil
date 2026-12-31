// The work queue on a phone, in WebKit, the engine an iPhone uses. The desktop's is work-queue.spec.ts; both layouts share
// their behaviour (packages/web/src/lib/work-page/state.svelte.ts).
import { devices, type Page } from '@playwright/test';
import { basename, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, test } from './anvil.ts';
import { api, repo, say, screen } from './goal.ts';
import { agents, fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const POOL = [{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' }, { kind: 'AGENT_KIND_PI', model: 'qwen' }];
const pool = (page: Page, agents: object) => ok(page, 'SettingsService/UpdateSettings', { settings: { agents } });

/** A repository with these bugs queued in order, its queue stopped; their ids. */
async function queued(page: Page, bugs: Record<string, object>) {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const ids: string[] = [];
	for (const [title, more] of Object.entries(bugs)) {
		const id = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title, body: 'x' })).issue.id as string;
		await ok(page, 'IssueService/SetIssueReady', { id, ready: true });
		await ok(page, 'WorkService/AddWork', { issueId: id, oneShot: true, ...more });
		ids.push(id);
	}
	return { dir, ids };
}
/** Ends what the queue started, so the next test's agents are free. */
async function over(page: Page, dir: string, ids: string[]) {
	await ok(page, 'WorkService/SetWorkControl', { cwd: dir, control: 'WORK_CONTROL_STOPPED' });
	const goals = ((await ok(page, 'GoalService/ListGoals', {})).goals ?? []) as { id: string; issueId: string; progress: string }[];
	for (const { id } of goals.filter((g) => ids.includes(g.issueId) && g.progress === 'ready')) await expect.poll(async () => (await api(page, 'GoalService/EndGoal', { id, reason: 'test over' })).ok(), { timeout: 30_000 }).toBe(true);
	await pool(page, { agents: [] });
	await api(page, 'TerminalService/StopAllTerminals', {});
	await api(page, 'LocalService/RemoveRepo', { path: dir });
}

test('the queue shows since you left, running and next', async ({ page }) => {
	test.setTimeout(120_000);
	await pool(page, { agents: POOL });
	const { dir, ids } = await queued(page, { 'Fix the build': {}, 'Add a licence': { agent: POOL[1] } });
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const since = page.getByRole('region', { name: 'Since you left' });

	// A goal whose facts wait for the reader.
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Sort the notes', body: 'x' });
	const setup = (await ok(page, 'GoalService/StartSetup', { issueId: issue.id, kind: 'claude' })).sessionId as string;
	await onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(setup)}`);
		await expect(screen(page)).toHaveText(/\S/);
		await say(page, 'facts');
		await expect(screen(page)).toContainText('proposed, waiting');
	});
	// Only a point of contact decides for the reader: one decision joins the server's own report.
	await page.route('**/anvil.v1.WorkService/GetSinceReport', async (route) => {
		const response = await route.fetch();
		const json = await response.json();
		json.decisions = [{ atMs: String(Date.now()), sessionId: 's', what: 'approved the plan proposal', reason: 'It keeps every fact.', title: 'Print the notes' }];
		await route.fulfill({ response, json });
	});

	await page.goto('/work');
	// Nothing runs before Start: both wait, in order.
	const running = section.getByRole('list', { name: 'Running' }).getByTestId('work-item');
	const next = section.getByRole('list', { name: 'Next' }).getByTestId('work-item');
	await expect(next).toHaveText([/Fix the build/, /Add a licence/]);
	await expect(running).toHaveCount(0);
	await section.getByRole('button', { name: 'Start', exact: true }).tap();
	await expect(running).toHaveText([/Fix the build.*one-shot.*running/s]);
	await expect(running.getByRole('link', { name: 'Goal' })).toHaveAttribute('href', /\/local\/goal\?id=.+/);
	await expect(next).toHaveText([/Add a licence/]);
	await expect(next.getByTestId('work-agent')).toHaveText('pi · qwen (named)');
	await expect(section.getByTestId('work-status')).toContainText('Running: Fix the build');

	// What ran, what was decided with its reason, and what waits, which opens.
	await expect(since.getByTestId('since-item').filter({ hasText: 'Fix the build' })).toContainText('running');
	await expect(since.getByText('Decided for you')).toBeVisible();
	const decision = since.getByTestId('since-decision');
	await expect(decision.getByText('It keeps every fact.')).toBeHidden();
	await decision.getByText('approved the plan proposal').tap();
	await expect(decision.getByText('It keeps every fact.')).toBeVisible();
	const wait = since.getByTestId('since-wait').filter({ hasText: 'facts proposal' }).getByRole('link');
	await expect(wait).toBeVisible();

	// Top to bottom: since you left, what runs, what is next.
	const tops = await Promise.all([since, running.first(), next.first()].map(async (l) => (await l.boundingBox())!.y));
	expect(tops).toEqual([...tops].sort((a, b) => a - b));
	await fits(page, 'the queue');

	// Quiet and Pair modes: the list and its order stay; the agents' part goes, and is back in Assistant mode.
	for (const mode of ['MODE_QUIET', 'MODE_PAIR']) {
		await ok(page, 'SettingsService/SetMode', { mode });
		await expect(section.getByTestId('work-control')).toHaveCount(0);
		await expect(since.getByText('Decided for you')).toHaveCount(0);
		await expect(section.getByTestId('work-agent')).toHaveCount(0);
		await expect(next).toHaveText([/Add a licence/]);
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
		await expect(section.getByTestId('work-control')).toBeVisible();
		await expect(since.getByText('Decided for you')).toBeVisible();
	}

	await wait.tap();
	await expect(page).toHaveURL(/\/inbox\?/);
	await over(page, dir, ids);
});

test("main's CI links its run on a phone", async ({ page }) => {
	// No agents, so the queue starts nothing.
	const { dir, ids } = await queued(page, { 'Held by main': {} });
	const cwd = (await ok(page, 'IssueService/GetIssue', { id: ids[0] })).issue.cwd as string;
	const status = page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('work-status');
	// shortcut: the Forgejo watcher's record, put in this spec's own database, as in work-queue.spec.ts.
	const mainCi = async (state: string, sha: string, url: string, run: boolean) => {
		const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
		try {
			db.prepare("INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES (?, 'system', 'forgejo', 'ci', 'o/r:main', 'base_ci', 'null', ?)").run(Date.now(), JSON.stringify({ cwd, sha, state, url, run }));
		} finally {
			db.close();
		}
		// Any recorded change runs the queue.
		await ok(page, 'IssueService/AddIssueComment', { id: ids[0], body: state });
	};
	await mainCi('failed', 'm1', 'http://forge.test/o/r/actions/runs/1/jobs/0', true);
	await ok(page, 'WorkService/SetWorkControl', { cwd: dir, control: 'WORK_CONTROL_STARTED' });
	await page.goto('/work');
	await expect(status).toContainText("Waiting for main's CI (failed)");
	await expect(status.getByRole('link', { name: "main's run" })).toHaveAttribute('href', 'http://forge.test/o/r/actions/runs/1/jobs/0');
	await mainCi('pending', 'm2', 'http://forge.test/o/r/commit/m2', false);
	await expect(status).toContainText("Waiting for main's CI (pending)");
	await expect(status.getByRole('link', { name: "main's commit" })).toHaveAttribute('href', 'http://forge.test/o/r/commit/m2');
	await fits(page, 'the held queue');
	await over(page, dir, ids);
});

test('the queue is reordered, controlled and orchestrated', async ({ page }) => {
	test.setTimeout(120_000);
	// No agents yet, so a started queue takes nothing.
	const { dir, ids } = await queued(page, { 'Write the readme': {}, 'Add a licence': {}, 'Fix the build': {} });
	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const items = section.getByTestId('work-item');
	const button = (name: string) => section.getByRole('button', { name, exact: true });
	const state = section.getByTestId('work-control');

	await expect(items).toHaveText([/Write the readme/, /Add a licence/, /Fix the build/]);
	await expect(button('Move Write the readme up')).toBeDisabled();
	await expect(button('Move Fix the build down')).toBeDisabled();
	await button('Move Fix the build up').tap();
	await expect(items).toHaveText([/Write the readme/, /Fix the build/, /Add a licence/]);
	await button('Move Write the readme down').tap();
	await expect(items).toHaveText([/Fix the build/, /Write the readme/, /Add a licence/]);
	await button('Remove Add a licence from the queue').tap();
	await expect(items).toHaveText([/Fix the build/, /Write the readme/]);
	// Kept by the server, not only here.
	await page.reload();
	await expect(items).toHaveText([/Fix the build/, /Write the readme/]);

	// Refused with no point of contact; then on, with its session, and off.
	await expect(state).toHaveText('Stopped');
	await button('Orchestrate').tap();
	await expect(page.getByRole('alert')).toContainText('point of contact');
	await expect(page.getByRole('alert')).toBeInViewport();
	await pool(page, { agents: [], contact: 'AGENT_KIND_CLAUDE', contactDecides: true });
	await button('Orchestrate').tap();
	await expect(section.getByTestId('orchestrating')).toHaveText('Orchestrating');
	await expect(section.getByTestId('contact-agent')).toHaveText('Claude Code');
	await expect(section.getByTestId('contact-session')).toHaveAttribute('href', /\/local\/terminal\?id=.+/);
	await expect(state).toHaveText('Started');
	await fits(page, 'an orchestrated queue');
	// Stop keeps the switch on for the next Start, and it can still be turned off meanwhile.
	await button('Stop').tap();
	await expect(state).toHaveText('Stopped');
	await expect(section.getByTestId('orchestrating')).toHaveText('Orchestrating');
	await expect(button('Stop orchestrating')).toBeEnabled();
	await button('Start').tap();
	await expect(state).toHaveText('Started');
	await expect(section.getByTestId('orchestrating')).toHaveText('Orchestrating');
	await button('Stop orchestrating').tap();
	await expect(section.getByTestId('orchestrating')).toHaveCount(0);
	// Nothing runs, so stopping after the current goal is stopped at once.
	await expect(state).toHaveText('Stopped');

	// With an agent: started, stopping after the current goal, stopped.
	await pool(page, { agents: [POOL[0]] });
	await expect(button('Stop')).toBeDisabled();
	await button('Start').tap();
	await expect(state).toHaveText('Started');
	await expect(section.getByRole('list', { name: 'Running' })).toContainText('Fix the build');
	await button('Stop after the current goal').tap();
	await expect(state).toHaveText('Stopping after the current goal');
	await button('Stop').tap();
	await expect(state).toHaveText('Stopped');
	// What runs is moved and removed by nobody.
	await expect(section.getByRole('button', { name: /Fix the build/ })).toHaveCount(0);
	await over(page, dir, ids);
});

test("a repository's default agent is picked, shown on what waits and cleared", async ({ page }) => {
	await pool(page, { agents: POOL });
	const { dir, ids } = await queued(page, { 'Nobody named': {}, 'Opus named': { agent: POOL[0] } });
	await page.goto('/work');
	const section = page.getByRole('region', { name: basename(dir), exact: true });
	const field = section.getByLabel('Default agent', { exact: true });
	const shown = section.getByTestId('work-agent');
	await expect(field.locator('option:checked')).toHaveText(/^None/);
	await expect(shown).toHaveText(["the pool's turn", 'Claude Code · opus (named)']);
	await field.selectOption({ label: 'pi · qwen' });
	await expect(shown).toHaveText(['pi · qwen (the default)', 'Claude Code · opus (named)']);
	await fits(page, 'a default agent');
	await page.reload();
	await expect(field.locator('option:checked')).toHaveText('pi · qwen');

	await page.goto('/overview');
	const next = page.getByTestId('next-repo').filter({ hasText: basename(dir) });
	await expect(next).toContainText('pi · qwen (the default)');
	await expect(next).toContainText('Claude Code · opus (named)');

	await page.goto('/work');
	await field.selectOption({ index: 0 });
	await expect(shown).toHaveText(["the pool's turn", 'Claude Code · opus (named)']);
	await over(page, dir, ids);
});
