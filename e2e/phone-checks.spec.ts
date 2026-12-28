// A pull request's checks on a phone, in WebKit: against a Forgejo whose jobs run, fail and run again; and a Local PR's,
// run through the fake act (tests/fake-act).
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import { expect, test } from './anvil.ts';
import { agents, back, fits, ok, title } from './phone.ts';
import { scratch } from './scratch.ts';

test.use({ ...devices['iPhone 15'], serverEnv: { PATH: `${join(import.meta.dirname, '../tests/fake-act')}:${process.env.PATH}` } });

const TOKEN = 'e2e-phone-checks-token-93be';
const HEAD = 'headk1';
let forgejo: Server;
let base = '';

type State = 'success' | 'failure' | 'cancelled' | 'running' | 'waiting';
const run = (id: number) => ({ id, index_in_repo: id - 100, workflow_id: 'pr.yml', event: 'pull_request', title: 'Sort the notes', commit_sha: HEAD, html_url: `${base}/team/notes/actions/runs/${id - 100}` });
const job = (id: number, runId: number, name: string, status: State, attempt = 1) => ({
	id,
	run_id: runId,
	name,
	status,
	attempt,
	html_url: `${base}/team/notes/actions/runs/${runId - 100}/jobs/0`,
	steps: [
		{ number: 0, name: 'Set up job', status: 'success', started: '2026-12-03T10:00:00Z', stopped: '2026-12-03T10:00:02Z' },
		{ number: 1, name: 'cargo test', status, started: '2026-12-03T10:00:02Z', stopped: status === 'running' ? null : '2026-12-03T10:01:02Z' }
	]
});
type Job = ReturnType<typeof job>;
let jobs: Record<number, Job[]> = {};
let logs: Record<number, string[]> = {};
let statuses: object[] = [];
let serves = true;
let reruns: string[] = [];

const long = 'a line much longer than the phone is wide '.repeat(6).trim();
function reset() {
	jobs = {
		// By name, the cancelled job comes before the one that failed.
		202: [job(20, 202, 'audit', 'cancelled'), job(21, 202, 'test', 'failure'), job(22, 202, 'lint', 'success')],
		201: [job(11, 201, 'test', 'failure')]
	};
	logs = {
		20: ['set up\n', 'stopped\n'],
		21: ['set up\n', `${Array.from({ length: 60 }, (_, i) => `test ${i} passed`).join('\n')}\n${long}\n\u001b[31merror\u001b[0m: keeps_titles failed\n`],
		22: ['set up\n', 'clean\n'],
		11: ['set up\n', 'an older failure\n']
	};
	statuses = [{ id: 3, context: 'deploy/preview', status: 'success', description: 'Deployed', target_url: 'https://preview.example/1', created_at: '2026-12-03T10:00:00Z' }];
	serves = true;
	reruns = [];
}

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const url = new URL(req.url ?? '/', 'http://x');
		const path = url.pathname;
		const json = (body: unknown, status = 200) => {
			res.statusCode = status;
			res.setHeader('content-type', 'application/json');
			if (Array.isArray(body)) res.setHeader('x-total-count', String(body.length));
			res.end(JSON.stringify(body));
		};
		if (path === '/api/v1/version') return json({ version: '17.0.2+gitea-1.22.0' });
		if (path === '/swagger.v1.json') return json({ paths: serves ? { '/repos/{owner}/{repo}/actions/jobs/{job_id}/rerun': {} } : {} });
		if (req.headers.authorization !== `token ${TOKEN}`) return json({ message: 'user does not exist' }, 401);
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([]);
		const repo = '/api/v1/repos/team/notes';
		const repository = { full_name: 'team/notes', name: 'notes', owner: { login: 'team' }, default_branch: 'main' };
		const found = (id: string) =>
			Object.values(jobs)
				.flat()
				.find((j) => j.id === Number(id));
		if (path === `${repo}/pulls/1`)
			return json({
				number: 1,
				html_url: `${base}/team/notes/pulls/1`,
				title: 'Sort the notes',
				body: '',
				user: { login: 'ana' },
				state: 'open',
				merged: false,
				draft: false,
				mergeable: true,
				created_at: '2026-12-01T09:00:00Z',
				updated_at: '2026-12-01T10:00:00Z',
				labels: [],
				assignees: [],
				requested_reviewers: [],
				comments: 0,
				review_comments: 0,
				additions: 1,
				deletions: 1,
				changed_files: 1,
				base: { ref: 'main', sha: 'basek', repo: repository },
				head: { ref: 'sort', sha: HEAD, repo: repository }
			});
		if (path === `${repo}/pulls/1.diff`) return res.end('diff --git a/a.ts b/a.ts\nindex 1..2 100644\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-a\n+b\n');
		if (path === `${repo}/statuses/${HEAD}`) return json(statuses);
		if (path === `${repo}/actions/runs`) return json({ total_count: 2, workflow_runs: [run(202), run(201)] });
		let m = path.match(/\/actions\/runs\/(\d+)\/jobs$/);
		if (m) return json((jobs[Number(m[1])] ?? []).map((j) => ({ ...j, steps: null })));
		m = path.match(/\/actions\/jobs\/(\d+)\/logs$/);
		if (m) return res.end(logs[Number(m[1])]?.[Number(url.searchParams.get('step'))] ?? '');
		m = path.match(/\/actions\/jobs\/(\d+)\/rerun$/);
		if (m && req.method === 'POST') {
			reruns.push(m[1]);
			const again = found(m[1])!;
			Object.assign(again, job(again.id, 202, again.name, 'running', again.attempt + 1));
			logs[again.id] = ['set up\n', 'testing again\n'];
			res.statusCode = 204;
			return res.end();
		}
		m = path.match(/\/actions\/jobs\/(\d+)$/);
		if (m && found(m[1])) return json(found(m[1]));
		if (/\/(comments|commits|reviews|timeline)$/.test(path)) return json([]);
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

const ref = { owner: 'team', repo: 'notes', index: 1 };
async function open(page: Page) {
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
	await page.goto('/pr/team/notes/1');
	await page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Checks/ }).tap();
}
const list = (page: Page) => page.getByTestId('checks-list').getByRole('link');
const again = (page: Page) => page.getByRole('button', { name: 'Run again' });
const log = (page: Page) => page.getByTestId('step-log');
const fromEnd = (page: Page) => log(page).evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);

test('failures come first with their log, and can be run again', async ({ page }) => {
	reset();
	await open(page);
	// What failed, not what was cancelled before it: its step, and only the end of its log, wrapped.
	const failure = page.getByTestId('failure');
	await expect(failure.getByRole('heading')).toHaveText('Failed: test');
	await expect(failure).toContainText('In cargo test');
	const end = page.getByTestId('failure-log');
	await expect(end).toContainText('error: keeps_titles failed');
	await expect(end).not.toContainText('test 40 passed');
	expect((await failure.boundingBox())!.y).toBeLessThan((await page.getByTestId('checks-list').boundingBox())!.y);
	await expect(list(page)).toHaveText([/audit.*Cancelled/, /^\s*test.*Failed · 1m 2s/, /deploy\/preview.*Passed/, /lint.*Passed/]);
	await fits(page, 'the checks');

	// That step's whole log, at its end, at a readable size; Back leads to its check, and to the list.
	await failure.getByRole('link', { name: "Open this step's whole log" }).tap();
	await expect(log(page)).toContainText('test 0 passed');
	await expect.poll(() => fromEnd(page)).toBeLessThan(8);
	expect(await log(page).evaluate((el) => parseFloat(getComputedStyle(el).fontSize))).toBeGreaterThanOrEqual(13);
	await fits(page, "a step's log");
	await back(page).tap();
	const detail = page.getByTestId('check-detail');
	await expect(detail.getByRole('heading', { name: 'test' })).toBeVisible();
	await expect(detail.getByRole('link', { name: 'Open in Forgejo ↗' })).toHaveAttribute('href', `${base}/team/notes/actions/runs/102/jobs/0`);
	await fits(page, 'a check');
	// Any other step's log too.
	await detail.getByRole('link', { name: /^Set up job/ }).tap();
	await expect(log(page)).toHaveText('set up');
	await back(page).tap();
	await back(page).tap();
	await expect(failure).toBeVisible();

	// An older run's failure opens, and says why it can't run again; a status has its own words.
	await page.getByRole('button', { name: 'Show superseded runs (1)' }).tap();
	await page.getByTestId('superseded').getByRole('link').tap();
	await expect(page.getByTestId('no-rerun')).toHaveText('A newer run replaced this one.');
	await expect(again(page)).toHaveCount(0);
	await back(page).tap();
	await list(page).filter({ hasText: 'deploy/preview' }).tap();
	await expect(detail).toContainText('Deployed');
	await back(page).tap();

	// Run again from the failure: it runs, nothing else failed first, and its log follows the output.
	await again(page).tap();
	await expect(list(page).filter({ hasText: /^\s*test/ })).toContainText('attempt 2');
	expect(reruns).toEqual(['21']);
	await expect(failure.getByRole('heading')).toHaveText('Cancelled: audit');
	await list(page).filter({ hasText: /^\s*test/ }).tap();
	await expect(detail).toHaveAttribute('data-state', 'running');
	await detail.getByRole('link', { name: /^cargo test/ }).tap();
	await expect(log(page)).toHaveText('testing again');
	logs[21][1] += `${Array.from({ length: 90 }, (_, i) => `line ${i}`).join('\n')}\nalmost there\n`;
	await expect(log(page)).toContainText('almost there', { timeout: 10_000 });
	await expect.poll(() => fromEnd(page)).toBeLessThan(8);
	// Scrolled up, it stays where the reader is.
	await log(page).evaluate((el) => (el.scrollTop = 0));
	await page.waitForTimeout(100);
	logs[21][1] += 'the end\n';
	await expect(log(page)).toContainText('the end', { timeout: 10_000 });
	expect(await log(page).evaluate((el) => el.scrollTop)).toBe(0);
});

test("a failed job whose log isn't split by step offers its whole log", async ({ page }) => {
	reset();
	jobs = { 202: [{ ...job(31, 202, 'test', 'failure'), steps: [] }] };
	logs = { 31: ['no runner took it\n'] };
	await open(page);
	await expect(page.getByTestId('failure-log')).toHaveText('no runner took it');
	await page.getByRole('link', { name: 'Open the whole log' }).tap();
	await expect(log(page)).toHaveText('no runner took it');
	await back(page).tap();
	await page.getByRole('link', { name: /Whole log/ }).tap();
	await expect(log(page)).toHaveText('no runner took it');
});

test('a Forgejo that cannot run a job again says so, and a check gone from the list says it is', async ({ page }) => {
	reset();
	serves = false;
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	// A new sign-in reads again what this Forgejo can do.
	await ok(page, 'AuthService/ClearToken', {});
	await page.request.post('/api/anvil.v1.PrService/GetChecks', { data: { pr: ref } });
	await open(page);
	await expect(page.getByTestId('no-rerun')).toHaveText("This Forgejo's API can't run a job again.");
	await expect(again(page)).toHaveCount(0);
	await page.goto('/pr/team/notes/1?tab=checks&job=job%3A777');
	await expect(page.getByText('This check is no longer listed')).toBeVisible();
	await back(page).tap();
	await expect(page.getByTestId('failure')).toBeVisible();
});

test('an agent asked to fix a check is linked from it', async ({ page }) => {
	reset();
	const dir = scratch('phone-fix-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', ...args], { cwd: dir });
	git('init', '-q', '-b', 'sort');
	git('commit', '-q', '--allow-empty', '-m', 'Sort the notes');
	git('remote', 'add', 'origin', `${base}/team/notes.git`);
	await agents(page);
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await open(page);
	const ask = page.getByRole('button', { name: 'Ask an agent to fix it' });
	const session = page.getByRole('link', { name: "Open the agent's session" });
	const failure = page.getByTestId('failure');
	const settings = (list: object[]) => ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base, agents: { agents: list } } });
	try {
		await fits(page, 'a failure an agent can fix');
		await ask.tap();
		await expect(failure.getByRole('alert')).toContainText('No agent is set up');
		await settings([{ kind: 'AGENT_KIND_CLAUDE' }]);
		await ask.tap();
		await expect(session).toBeVisible();
		await expect(ask).toHaveCount(0);
		await fits(page, 'a failure an agent fixes');
		// The check's own page says the same; a cancelled one has no failure to fix.
		await list(page).filter({ hasText: /^\s*test/ }).tap();
		await expect(session).toBeVisible();
		await back(page).tap();
		await list(page).filter({ hasText: 'audit' }).tap();
		await expect(page.getByTestId('check-detail')).toContainText('Cancelled');
		await expect(ask.or(session)).toHaveCount(0);
		await back(page).tap();
		const id = new URL((await session.getAttribute('href'))!, 'http://x').searchParams.get('id');
		await session.tap();
		await expect(page).toHaveURL(new RegExp(`/local/terminal\\?id=${id}$`));
		await ok(page, 'TerminalService/StopTerminal', { id });
	} finally {
		await settings([]);
	}
});

test("a Local PR's checks run, stop and run again", async ({ page }) => {
	const dir = scratch('phone-checks-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a1\n');
	mkdirSync(join(dir, '.github/workflows'), { recursive: true });
	writeFileSync(join(dir, '.github/workflows/ci.yml'), 'on: pull_request\njobs:\n  slow:\n    runs-on: ubuntu-latest\n    steps:\n      - run: wait\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	git('checkout', '-qb', 'feature');
	writeFileSync(join(dir, '.fake-act'), '{"job":"CI/slow","step":"Run wait","msg":"waiting\\n","raw_output":true}\nsleep 30');
	git('add', '.');
	git('commit', '-qm', 'feature');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Feature' });
	await page.goto(`/local/pr?path=${encodeURIComponent(dir)}&n=1&tab=checks`);
	const [stop, start] = [page.getByRole('button', { name: 'Stop' }), page.getByRole('button', { name: 'Run checks' })];
	try {
		// Its first run started as it was opened.
		await expect(list(page)).toContainText(['slow'], { timeout: 30_000 });
		await expect(title(page)).toHaveText('Feature · #1');
		await stop.tap();
		await expect(page.getByTestId('run-state')).toContainText('Stopped');
		await expect(page.getByTestId('failure').getByRole('heading')).toHaveText(/^Cancelled: .*slow/);
		// One job never runs again alone.
		await expect(page.getByTestId('no-rerun')).toHaveText('These checks run again together, not one by one.');
		await fits(page, "a Local PR's checks");
		await start.tap();
		await expect(stop).toBeVisible({ timeout: 30_000 });
		await expect(page.getByTestId('failure')).toHaveCount(0, { timeout: 30_000 });
	} finally {
		await ok(page, 'LocalService/StopLocalChecks', { path: dir, number: 1 });
	}
});
