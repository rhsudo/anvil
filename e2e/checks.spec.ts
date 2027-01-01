import { expect, streamsOverHttp, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { execFileSync } from 'node:child_process';
import { showsNoAi } from './ai-free.ts';
import { agents, ok } from './phone.ts';
import { scratch } from './scratch.ts';
import { settingsSaved } from './goal.ts';

// The Checks tab: PR #1's head has a re-triggered run (the older one superseded) with a failed and a passed job; the
// failed job's steps and log (ANSI stripped), stored after the first read. And CI on the base branch: PR #2, merged by
// the user an hour ago, then `main` failing: a Fix row on the Overview and a status line on the merged PR.
const TOKEN = 'e2e-checks-token-7a1d';
const HEAD = 'c'.repeat(40);
let forgejo: Server;
let base = '';

const repository = () => ({ full_name: 'team/app', name: 'app', owner: { login: 'team' }, default_branch: 'main' });
const pr = (n: number, extra: Record<string, unknown> = {}) => ({
	number: n,
	html_url: `${base}/team/app/pulls/${n}`,
	title: n === 1 ? 'Checked change' : 'Merged change',
	body: '',
	user: { login: n === 1 ? 'ana' : 'me' },
	state: 'open',
	merged: false,
	draft: false,
	mergeable: true,
	created_at: '2026-11-01T09:00:00Z',
	updated_at: '2026-11-03T10:00:00Z',
	labels: [],
	requested_reviewers: [],
	comments: 0,
	review_comments: 0,
	additions: 1,
	deletions: 1,
	changed_files: 1,
	base: { ref: 'main', sha: 'base', repo: repository() },
	head: { ref: `b${n}`, sha: n === 1 ? HEAD : 'd'.repeat(40), repo: repository() },
	...extra
});
const mergedAt = () => new Date(Date.now() - 60 * 60 * 1000).toISOString();
const merged = () => pr(2, { state: 'closed', merged: true, merged_at: mergedAt(), merged_by: { login: 'me' }, merge_commit_sha: 'm2' });

const run = (id: number) => ({
	id,
	index_in_repo: id - 100,
	workflow_id: 'pr.yml',
	event: 'pull_request',
	title: 'Checked change',
	commit_sha: HEAD,
	html_url: `${base}/team/app/actions/runs/${id - 100}`
});
const job = (id: number, runId: number, name: string, status: string, last = status) => ({
	id,
	run_id: runId,
	name,
	status,
	attempt: 1,
	html_url: `${base}/team/app/actions/runs/${runId - 100}/jobs/0`,
	steps: [
		{ number: 0, name: 'Set up job', status: 'success', started: '2026-11-03T10:00:00Z', stopped: '2026-11-03T10:00:02Z' },
		{ number: 1, name: 'cargo test', status: last, started: '2026-11-03T10:00:02Z', stopped: '2026-11-03T10:01:02Z' }
	]
});
const jobs: Record<number, ReturnType<typeof job>[]> = {
	202: [job(21, 202, 'test', 'failure'), job(22, 202, 'lint', 'success')],
	201: [job(11, 201, 'test', 'failure')]
};
// Each job's log by step, as Forgejo slices it.
const logs: Record<number, string[]> = { 21: ['set up\n', '\u001b[31merror\u001b[0m: test failed\n'], 11: ['set up\n', 'an older failure\n'] };
let logReads = 0;
// The API calls this Forgejo says it serves (its /swagger.v1.json); none: it has no such page.
let serves: string[] | undefined;
let refuse = 0;
const reruns: string[] = [];

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const url = new URL(req.url ?? '/', 'http://x');
		const path = url.pathname;
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (path === '/swagger.v1.json' && serves) return json({ paths: Object.fromEntries(serves.map((p) => [p, {}])) });
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		const repo = '/api/v1/repos/team/app';
		let m: RegExpMatchArray | null;
		if (path === '/api/v1/version') return json({ version: '17.0.2+gitea-1.22.0' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			// The user's merges: a closed search for PRs they created.
			const hits =
				url.searchParams.get('state') === 'closed' && url.searchParams.get('created') === 'true'
					? [{ number: 2, updated_at: mergedAt(), repository: { full_name: 'team/app' }, pull_request: { merged: true } }]
					: [];
			return json(hits, hits.length);
		}
		if (path === `${repo}/pulls/1`) return json(pr(1));
		if (path === `${repo}/pulls/2`) return json(merged());
		if ((m = path.match(/\/pulls\/(\d)\.diff$/)))
			return res.end(['diff --git a/a.ts b/a.ts', 'index 1..2 100644', '--- a/a.ts', '+++ b/a.ts', '@@ -1 +1 @@', '-a', '+b', ''].join('\n'));
		if (path === `${repo}/branches/main`) return json({ name: 'main', commit: { id: 'm2' } });
		if (path === `${repo}/commits/m2/status`)
			return json({ state: 'failure', statuses: [{ id: 1, context: 'ci / test (push)', status: 'failure', target_url: '/team/app/actions/runs/9/jobs/0' }] });
		if (path === `${repo}/statuses/${HEAD}`) return json([], 0);
		if (path === `${repo}/actions/runs`) {
			const runs = url.searchParams.get('head_sha') === HEAD ? [run(202), run(201)] : [];
			return json({ workflow_runs: runs, total_count: runs.length });
		}
		if ((m = path.match(/\/actions\/runs\/(\d+)\/jobs$/))) {
			// Listed without steps, as a bare array, as Forgejo lists them.
			return json((jobs[Number(m[1])] ?? []).map((j) => ({ ...j, steps: null })));
		}
		if ((m = path.match(/\/actions\/jobs\/(\d+)\/logs$/))) {
			logReads++;
			const parts = logs[Number(m[1])] ?? [];
			const step = url.searchParams.get('step');
			return res.end(step === null ? parts.join('') : (parts[Number(step)] ?? ''));
		}
		if ((m = path.match(/\/actions\/jobs\/(\d+)\/rerun$/)) && req.method === 'POST') {
			reruns.push(m[1]);
			if (refuse) {
				res.statusCode = refuse;
				return json({ message: 'no' });
			}
			// The same job, at its next attempt.
			const again = jobs[202].find((j) => j.id === Number(m![1]))!;
			Object.assign(again, job(again.id, 202, again.name, 'running'), { attempt: again.attempt + 1 });
			logs[again.id] = ['set up\n', 'testing again\n'];
			res.statusCode = 204;
			return res.end();
		}
		if ((m = path.match(/\/actions\/jobs\/(\d+)$/))) {
			const found = Object.values(jobs)
				.flat()
				.find((j) => j.id === Number(m![1]));
			if (found) return json(found);
		}
		if (/\/pulls\/\d\/commits$/.test(path) || /\/issues\/\d\/timeline$/.test(path) || /\/(reviews|comments)$/.test(path)) return json([], 0);
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

test('the Checks tab lists attention first, opens a job with its steps and stored log, and keeps superseded runs apart', async ({ page }) => {
	await signIn(page);
	// The tab carries the server's count before it is opened: passed of the checks that decide.
	await page.goto('/pr/team/app/1');
	await expect(page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Checks/ })).toHaveText('Checks 1/2');
	await page.goto('/pr/team/app/1?tab=checks');
	const rows = page.getByTestId('checks-list').getByTestId('check-row');
	await expect(rows.first()).toHaveAttribute('data-check', 'job:21');
	await expect(rows.nth(1)).toHaveAttribute('data-check', 'job:22');
	await expect(page.getByTestId('checks')).toContainText('1 check needs attention');
	// Saved commands are for local reviews.
	await expect(page.getByTestId('check-commands')).toHaveCount(0);

	// The first check opens: the failed step open on its log (ANSI codes stripped), the finished one closed.
	const detail = page.getByTestId('check-detail');
	await expect(rows.first().getByRole('heading', { name: 'test' })).toBeVisible();
	await expect(rows.first().getByRole('button', { name: /^test/ })).toHaveAttribute('aria-expanded', 'true');
	await expect(detail.getByText('2 of 2 complete')).toBeVisible();
	const failed = detail.locator('li[data-state=attention]');
	await expect(failed.getByRole('button')).toHaveAttribute('aria-expanded', 'true');
	await expect(failed.getByTestId('step-log')).toHaveText('error: test failed');
	const passed = detail.locator('li[data-state=passed]');
	await expect(passed.getByTestId('step-log')).toHaveCount(0);
	await passed.getByRole('button').click();
	await expect(passed.getByTestId('step-log')).toHaveText('set up');
	const log = detail.getByTestId('check-log');
	await expect(log).toHaveAttribute('data-stored', 'false');

	// Read again after a reload: from Anvil's store, not Forgejo.
	const reads = logReads;
	await page.goto('/pr/team/app/1?tab=checks&job=job%3A21');
	await expect(log).toHaveAttribute('data-stored', 'true');
	await expect(failed.getByTestId('step-log')).toHaveText('error: test failed');
	expect(logReads).toBe(reads);

	// The card's header folds the job away and opens it again.
	const header = rows.first().getByRole('button', { name: /^test/ });
	await header.click();
	await expect(detail).toHaveCount(0);
	await header.click();
	await expect(failed.getByTestId('step-log')).toHaveText('error: test failed');

	// The superseded run's job and its log.
	await page.getByText('Superseded runs (1)').click();
	await page.locator('[data-check="job:11"]').getByRole('button').first().click();
	await expect(page).toHaveURL(/job=job%3A11$/);
	await expect(failed.getByTestId('step-log')).toHaveText('an older failure');
});

test('a running job updates on its own: its log follows the output, then it completes and is stored', async ({ page }) => {
	// Job 23 runs: its first step is done, its second is writing.
	jobs[202].push(job(23, 202, 'build', 'running', 'running'));
	jobs[202][2].steps[0].status = 'success';
	logs[23] = ['set up\n', 'compiling\n'];
	await signIn(page);
	await page.goto('/pr/team/app/1?tab=checks&job=job%3A23');
	const detail = page.getByTestId('check-detail');
	const running = detail.locator('li[data-state=running]');
	await expect(running.getByTestId('step-log')).toHaveText('compiling');
	const card = page.locator('[data-check="job:23"]');
	await expect(card).toHaveAttribute('data-state', 'running');

	// More output: it appears without a click, and the box stays at its end.
	const more = Array.from({ length: 120 }, (_, i) => `line ${i}`).join('\n');
	logs[23][1] = `compiling\n${more}\nlinking\n`;
	const stepLog = running.getByTestId('step-log');
	await expect(stepLog).toContainText('line 119\nlinking', { timeout: 10_000 });
	await expect
		.poll(() => stepLog.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight))
		.toBeLessThan(8);

	// It completes: the list updates, the passed step closes, and the log is stored.
	jobs[202][2] = job(23, 202, 'build', 'success');
	await expect(card).toHaveAttribute('data-state', 'passed', { timeout: 10_000 });
	await expect(detail.locator('li[data-state=running]')).toHaveCount(0);
	await expect(detail.getByTestId('step-log')).toHaveCount(0);
	await page.reload();
	await expect(detail.getByTestId('check-log')).toHaveAttribute('data-stored', 'true');
	await detail.locator('li[data-state=passed]').last().getByRole('button').click();
	await expect(detail.getByTestId('step-log')).toContainText('line 119\nlinking');
	jobs[202].pop();
});

test('a failing main after the user merged a PR is a Fix row, and the merged PR says so', async ({ page }) => {
	await signIn(page);
	await page.goto('/overview');
	const row = page.locator('[data-lane=fix]').getByTestId('overview-row');
	await expect(row).toContainText('main is failing after #2 merged', { timeout: 15_000 });
	await expect(row.getByRole('link', { name: 'Open the failing job ↗' })).toHaveAttribute('href', `${base}/team/app/actions/runs/9/jobs/0`);

	await row.getByText('main is failing after #2 merged').click();
	await expect(page.getByTestId('base-ci')).toContainText("main's CI is failing since this merged");
	await expect(page.getByTestId('base-ci').getByRole('link', { name: 'Open the failing job ↗' })).toBeVisible();
});

// pr-checks (donor browser check): switching job while a log is on its way never shows the first job's log.
test('a log that arrives after switching job is not shown', async ({ page }) => {
	await streamsOverHttp(page);
	await signIn(page);
	await page.goto('/pr/team/app/1?tab=checks');
	const failed = page.getByTestId('check-detail').locator('li[data-state=attention]');
	await expect(failed.getByTestId('step-log')).toHaveText('error: test failed');
	// The superseded job's log takes a second and a half.
	await page.route('**/api/anvil.v1.PrService/WatchJobLog', async (route) => {
		if (route.request().postData()?.includes('"11"')) await new Promise((r) => setTimeout(r, 1500));
		await route.continue().catch(() => {});
	});
	await page.getByText('Superseded runs (1)').click();
	await page.locator('[data-check="job:11"]').getByRole('button').first().click();
	await page.locator('[data-check="job:21"]').getByRole('button').first().click();
	await expect(page).toHaveURL(/job=job%3A21$/);
	await page.waitForTimeout(2000);
	await expect(failed.getByTestId('step-log')).toHaveText('error: test failed');
});

test('a failed job runs again, and a check that cannot says why', async ({ page }) => {
	const [failedJob, itsLog] = [jobs[202][0], logs[21]];
	const RERUN = '/repos/{owner}/{repo}/actions/jobs/{job_id}/rerun';
	const rows = page.getByTestId('checks-list').getByTestId('check-row');
	const first = rows.first();
	const again = first.getByRole('button', { name: 'Run again' });
	const why = first.getByTestId('no-rerun');
	// What this Forgejo can do is read once per sign-in.
	const signOut = async () => {
		const call = (method: string, data: object) => page.request.post(`/api/anvil.v1.${method}`, { data });
		expect((await call('AuthService/ClearToken', {})).ok()).toBe(true);
		expect((await call('PrService/GetChecks', { pr: { owner: 'team', repo: 'app', index: 1 } })).ok()).toBe(false);
	};
	try {
		// This Forgejo can't: no button, and why.
		serves = ['/repos/{owner}/{repo}/actions/jobs/{job_id}'];
		await signOut();
		await signIn(page);
		await page.goto('/pr/team/app/1?tab=checks');
		await expect(why).toHaveText("This Forgejo's API can't run a job again.");
		await expect(again).toHaveCount(0);

		// One that can, after a new sign-in: only the failed job of the newest run has the button.
		serves = [RERUN];
		await signOut();
		await signIn(page);
		await page.goto('/pr/team/app/1?tab=checks');
		await expect(again).toBeVisible();
		await expect(why).toHaveCount(0);
		await expect(page.getByRole('button', { name: 'Run again' })).toHaveCount(1);
		await page.getByText('Superseded runs (1)').click();
		await page.locator('[data-check="job:11"]').getByRole('button').first().click();
		await expect(page.locator('[data-check="job:11"]').getByTestId('no-rerun')).toHaveText('A newer run replaced this one.');
		await expect(page.getByRole('button', { name: 'Run again' })).toHaveCount(1);

		// It runs, live, with no reload.
		await again.click();
		await expect(first).toHaveAttribute('data-state', 'running');
		await expect(first).toContainText('attempt 2');
		await expect(again).toHaveCount(0);
		await first.getByRole('button', { name: /^test/ }).click();
		await expect(first.locator('li[data-state=running]').getByTestId('step-log')).toHaveText('testing again');
		expect(reruns).toEqual(['21']);

		// It fails again, and this time Forgejo refuses: the button goes, and the page says why.
		refuse = 403;
		Object.assign(jobs[202][0], job(21, 202, 'test', 'failure'), { attempt: 2 });
		await expect(again).toBeVisible({ timeout: 10_000 });
		await again.click();
		await expect(first).toContainText("Forgejo didn't let your account run this job again");
		await expect(again).toHaveCount(0);
		await page.reload();
		await expect(why).toContainText('write access to team/app');
		await expect(again).toHaveCount(0);
	} finally {
		jobs[202][0] = failedJob;
		logs[21] = itsLog;
		serves = undefined;
		refuse = 0;
	}
});

test('asking an agent links to its session, asks once, and is absent in Quiet mode', async ({ page }) => {
	// The pull request's repository, its branch checked out here; no session runs in it.
	const dir = scratch('checks-fix-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', ...args], { cwd: dir });
	git('init', '-q', '-b', 'b1');
	git('commit', '-q', '--allow-empty', '-m', 'Checked change');
	git('remote', 'add', 'origin', `${base}/team/app.git`);
	// Before the sign-in: this save leaves out the forge's address, which clears it.
	await agents(page);
	await signIn(page);
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const settings = (list: object[]) => ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base, agents: { agents: list } } });
	const checks = async () => (await ok(page, 'PrService/GetChecks', { pr: { owner: 'team', repo: 'app', index: 1 } })).checks as { id: string; fixSession?: string }[];
	const asked = async () => (await checks()).find((c) => c.id === 'job:21')?.fixSession;
	const ask = page.getByRole('button', { name: 'Ask an agent to fix it' });
	const open = page.getByRole('link', { name: "Open the agent's session" });
	const failed = page.locator('[data-check="job:21"]');
	let session = '';
	try {
		await page.goto('/pr/team/app/1?tab=checks');
		// On the failed check alone; seeing it asks nothing, and a request that can't start says why.
		await expect(failed.getByRole('button', { name: 'Ask an agent to fix it' })).toBeVisible();
		await expect(ask).toHaveCount(1);
		expect(await asked()).toBeUndefined();
		await ask.click();
		await expect(failed.getByRole('alert')).toContainText('No agent is set up');
		await expect(ask).toBeEnabled();

		await settings([{ kind: 'AGENT_KIND_CLAUDE' }]);
		await ask.click();
		await expect(open).toBeVisible();
		await expect(ask).toHaveCount(0);
		session = (await asked())!;
		expect(session).toBeTruthy();
		await page.reload();
		await expect(open).toHaveAttribute('href', `/local/terminal?id=${session}`);
		await expect(ask).toHaveCount(0);
		// Asked again from a page that hadn't heard, it is the same session.
		expect((await ok(page, 'PrService/AskFix', { pr: { owner: 'team', repo: 'app', index: 1 }, checkId: 'job:21' })).sessionId).toBe(session);

		// Its session is watched and stopped like any other; then the check can be asked again.
		await open.click();
		await page.getByRole('button', { name: 'Stop', exact: true }).click();
		await expect.poll(asked).toBeUndefined();
		await page.goto('/pr/team/app/1?tab=checks');
		await expect(ask).toBeVisible();

		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' });
		await expect(ask).toHaveCount(0);
		await page.reload();
		await expect(failed).toBeVisible();
		await expect(page.getByTestId('mode-toggle')).toHaveText('QUIET MODE');
		await expect(ask).toHaveCount(0);
		await showsNoAi(page, 'the Checks tab');
	} finally {
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
		await settings([]);
	}
});
