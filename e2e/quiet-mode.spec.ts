import { choose, combobox } from './combobox.ts';
import { expect, test } from './anvil.ts';
import { api, fake, repo, say, screen, setCommands } from './goal.ts';
import { toSessionPage } from './dock.ts';
import { showsNoAi } from './ai-free.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

// Quiet mode (goal "AI off", group 3): the status bar's toggle, its confirmation, and a UI with no AI in it. The mode is
// the server's; each test ends in Assistant mode, so the next starts there.

// A Forgejo with one PR of two files, for the PR page and its guide (as guide.spec.ts; tests/fake-pi/guide-reply.txt).
const TOKEN = 'e2e-quiet-token-5c1d';
let forgejo: Server;
let base = '';
const texts: Record<string, [string, string]> = {
	'src/retry.ts': ['export function attempts() {\n\treturn 3;\n}\n', 'export function attempts() {\n\treturn 1;\n}\n'],
	'src/fmt.ts': ['export const sum = (a: number, b: number) => a + b;\n', 'export const sum = (a: number, b: number) => a+b;\n']
};
const diff = Object.entries(texts)
	.map(([path, [after, before]]) =>
		[`diff --git a/${path} b/${path}`, 'index 1111111..2222222 100644', `--- a/${path}`, `+++ b/${path}`, '@@ -1,1 +1,1 @@', `-${before.split('\n')[0]}`, `+${after.split('\n')[0]}`].join('\n')
	)
	.join('\n')
	.concat('\n');
const pr = () => {
	const repository = { full_name: 'team/quiet', name: 'quiet', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/quiet/pulls/1`,
		title: 'Retry uploads',
		body: 'Uploads retry.',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: new Date(Date.now() - 86_400_000).toISOString(),
		updated_at: new Date(Date.now() - 3_600_000).toISOString(),
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 2,
		deletions: 2,
		merge_base: 'mb',
		base: { ref: 'main', sha: 'mb', repo: repository },
		head: { ref: 'retry', sha: 'head1', repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const [path, query = ''] = (req.url ?? '').split('?');
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([], 0);
		if (path === '/api/v1/repos/team/quiet/pulls/1') return json(pr());
		if (path === '/api/v1/repos/team/quiet/pulls/1.diff') return res.end(diff);
		const raw = decodeURIComponent(path).match(/^\/api\/v1\/repos\/team\/quiet\/raw\/(.+)$/);
		if (raw && texts[raw[1]]) return res.end(texts[raw[1]][new URLSearchParams(query).get('ref') === 'head1' ? 0 : 1]);
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [] });
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

test.afterEach(async ({ page }) => {
	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' })).ok()).toBe(true);
});

const toggle = (page: Page) => page.getByTestId('mode-toggle');
const ask = (page: Page) => page.getByRole('dialog', { name: 'Go quiet?' });

/** Picks a mode from the status bar's picker menu. */
async function pickMode(page: Page, name: 'Assistant' | 'Pair' | 'Quiet') {
	await toggle(page).click();
	await page.getByRole('menuitem', { name: new RegExp(`^✓?\\s*${name}\\b`) }).click();
}

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

test('the toggle reads the mode in its colour, switches at once with nothing running, and holds across a reload and windows', async ({ page, browser, baseURL }) => {
	await page.goto('/overview');
	await expect(toggle(page)).toHaveText('ASSISTANT MODE');
	await expect(toggle(page)).toHaveClass(/text-primary/);
	// Another window, in a browser of its own: a browser allows 6 connections to Anvil, and each page's streams hold some.
	const other = await browser.newPage({ baseURL });
	await other.goto('/overview');
	await expect(toggle(other)).toHaveText('ASSISTANT MODE');

	await pickMode(page, 'Quiet');
	await expect(toggle(page)).toHaveText('QUIET MODE');
	await expect(toggle(page)).toHaveClass(/text-muted-foreground/);
	await expect(ask(page)).toBeHidden();
	// The other window follows, live.
	await expect(toggle(other)).toHaveText('QUIET MODE');
	await page.reload();
	await expect(toggle(page)).toHaveText('QUIET MODE');

	await pickMode(page, 'Assistant');
	await expect(toggle(page)).toHaveText('ASSISTANT MODE');
	await expect(toggle(other)).toHaveText('ASSISTANT MODE');
	await other.close();
});

test('going quiet with a session running asks first; Cancel keeps it, Go quiet pauses it, and Assistant mode relaunches only that one', async ({ page }) => {
	const dir = repo();
	await setCommands(page, fake);
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	const start = async (purpose: string, prompt: string) => {
		const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt, purpose });
		expect(r.ok()).toBe(true);
		return (await r.json()).session.id as string;
	};
	const running = await start('', 'quiet-run');
	const rested = await start('repo', '');
	expect((await api(page, 'TerminalService/PauseSession', { id: rested })).ok()).toBe(true);
	await page.goto('/overview');
	const count = page.getByTestId('terminal-count');
	await expect(count).toHaveText('terminals 1');

	await toggle(page).click();
	await page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ }).click();
	await expect(ask(page)).toBeVisible();
	await expect(ask(page).getByTestId('mode-preview').locator('li')).toHaveCount(1);
	await ask(page).getByRole('button', { name: 'Cancel' }).click();
	await expect(ask(page)).toBeHidden();
	await expect(toggle(page)).toHaveText('ASSISTANT MODE');
	await expect(count).toHaveText('terminals 1');

	await toggle(page).click();
	await page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ }).click();
	await ask(page).getByRole('button', { name: 'Go quiet' }).click();
	await expect(toggle(page)).toHaveText('QUIET MODE');
	await expect(count).toBeHidden();

	await pickMode(page, 'Assistant');
	await expect(toggle(page)).toHaveText('ASSISTANT MODE');
	await expect(count).toHaveText('terminals 1', { timeout: 15_000 });
	await page.goto(`/local/terminal?id=${running}`);
	await expect(page.getByRole('button', { name: 'Stop' })).toBeVisible();
	await page.goto(`/local/terminal?id=${rested}`);
	await expect(page.getByRole('button', { name: 'Resume' })).toBeVisible();

	for (const id of [running, rested]) await api(page, 'TerminalService/CancelSession', { id });
	await api(page, 'TerminalService/StopTerminal', { id: running });
});

/** The page at `url` shows no AI (e2e/ai-free.ts). */
async function noAi(page: Page, url: string, ready: (page: Page) => Promise<void>) {
	await page.goto(url);
	await expect(toggle(page)).toHaveText('QUIET MODE');
	await ready(page);
	await showsNoAi(page, url);
}

test('a guide written in Assistant mode hides in Quiet mode and shows again after', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/quiet/1?tab=guide');
	await expect(combobox(page, 'Model')).toBeEnabled();
	await choose(page, 'Model', /^Fast/);
	await page.getByRole('form', { name: 'Guide setup' }).getByRole('button', { name: 'Generate' }).click();
	const heading = page.getByTestId('guide').getByRole('heading', { name: 'Retry uploads three times' });
	await expect(heading).toBeVisible({ timeout: 15_000 });

	// The PR page's streams hold the browser's connections, so the switch goes through the API (the toggle has its tests).
	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' })).ok()).toBe(true);
	await expect(toggle(page)).toHaveText('QUIET MODE');
	await expect(page.getByRole('link', { name: /^Guide\b/ })).toHaveCount(0);
	// A link to the Guide tab opens Summary.
	await page.goto('/pr/team/quiet/1?tab=guide');
	await expect(page.getByRole('link', { name: /^Summary\b/ })).toHaveAttribute('aria-current', 'page');
	await expect(heading).toHaveCount(0);

	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' })).ok()).toBe(true);
	await expect(toggle(page)).toHaveText('ASSISTANT MODE');
	await page.goto('/pr/team/quiet/1?tab=guide');
	await expect(heading).toBeVisible();
});

test('in Quiet mode no page shows AI: the PR, local review, overview, queue, work, issue, console, goals and Settings', async ({ page }) => {
	await signIn(page);
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	const made = await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Tidy the board', body: 'Old cards.' })).json();
	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' })).ok()).toBe(true);

	await noAi(page, '/pr/team/quiet/1', (p) => expect(p.getByRole('link', { name: /^Changes\b/ })).toBeVisible());
	await noAi(page, `/local/review?path=${encodeURIComponent(dir)}`, (p) => expect(p.getByRole('link', { name: /^Commits\b/ })).toBeVisible());
	await noAi(page, '/overview', (p) => expect(p.getByRole('heading').first()).toBeVisible());
	await noAi(page, '/queue', (p) => expect(p.getByText('No PRs match.')).toBeVisible());
	await noAi(page, '/work', (p) => expect(p.getByTestId('work-repository').or(p.getByText('Nothing queued')).first()).toBeVisible());
	// The queue's Start and Stop are an agent's (a shell's Start stays, in the console).
	await expect(page.getByRole('button', { name: /^(Start|Stop|Stop after the current goal)$/ })).toHaveCount(0);
	await noAi(page, `/local/issue?id=${made.issue.id}`, (p) => expect(p.getByRole('button', { name: 'Start work' }).first()).toBeVisible());
	// The console beside a local review: New session there starts in its folder.
	await noAi(page, `/local/review?path=${encodeURIComponent(dir)}`, async (p) => {
		// The console as an earlier test left it (folded, or on a session): open it on New session.
		const panel = p.getByTestId('repo-side-panel');
		const open = p.getByRole('button', { name: 'Open the console' });
		// Folded, the panel stays in the page, hidden.
		await expect(async () => expect((await panel.isVisible()) || (await open.isVisible())).toBe(true)).toPass();
		if (await open.isVisible()) await open.click();
		const add = panel.getByRole('button', { name: 'New session', exact: true });
		if ((await add.getAttribute('aria-pressed')) !== 'true') await add.click();
		await expect(p.getByRole('form', { name: 'New session' })).toBeVisible();
		await expect(p.getByRole('form', { name: 'New session' }).getByText('Shell')).toBeVisible();
	});
	await noAi(page, '/goals', (p) => expect(p.getByText('Goals are hidden in Quiet mode.')).toBeVisible());
	await noAi(page, '/local/goal?id=none', (p) => expect(p.getByText('Goals are hidden in Quiet mode.')).toBeVisible());
	await noAi(page, '/', (p) => expect(p.getByRole('heading', { name: 'Adapters' }).first()).toBeVisible());
	// A link to a hidden section opens the first one shown.
	await noAi(page, '/?section=ai', (p) => expect(p.getByRole('heading', { name: 'Adapters' }).first()).toBeVisible());
	await expect(page.getByRole('navigation', { name: 'Settings sections' })).not.toContainText('Terminals');
});

test("in Quiet mode a lane's goal and Orchestrate leave the lane page and the board, with no link to a hidden page", async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	try {
		await setCommands(page, fake);
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		const lane = (await (await api(page, 'IssueService/CreateLane', { cwd: added.path, name: 'Delta' })).json()).lane.id as string;
		const issue = (await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title: 'Draw the panel', body: 'B.' })).json()).issue.id as string;
		expect((await api(page, 'IssueService/SetIssueLane', { id: issue, laneId: lane })).ok()).toBe(true);

		// The lane's goal, set up by the fake CLI in Assistant mode.
		await page.goto(`/lane?id=${lane}`);
		await page.getByRole('button', { name: 'Set up goal with Claude Code' }).click();
		await toSessionPage(page);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		await facts.getByRole('button', { name: 'Accept all' }).click();
		await facts.getByRole('button', { name: 'Accept facts' }).click();
		await expect(screen(page)).toContainText('answer: accepted');
		await say(page, 'plan plan.md');
		await page.getByRole('region', { name: 'Proposed plan' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: /^Closed/ })).toBeVisible();
		await page.goto(`/lane?id=${lane}`);
		await expect(page.getByTestId('lane-goal-panel')).toBeVisible();

		// Orchestrate on, with the fake CLI as the point of contact.
		await page.goto('/?section=terminals');
		await page.getByRole('combobox', { name: 'Point of contact' }).click();
		await page.getByRole('option', { name: 'Claude Code' }).click();
		await page.getByRole('switch', { name: 'Point of contact answers everything' }).check();
		await page.getByRole('button', { name: 'Save' }).click();
		await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
		const on = await api(page, 'WorkService/SetOrchestration', { cwd: added.path, on: true });
		expect(on.ok(), await on.text()).toBe(true);
		await page.goto('/issues');
		await expect(page.getByTestId('orchestrating').first()).toBeVisible();

		expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' })).ok()).toBe(true);
		await page.goto(`/lane?id=${lane}`);
		await expect(toggle(page)).toHaveText('QUIET MODE');
		await expect(page.getByRole('tablist', { name: 'Lane sections' })).toBeVisible();
		await expect(page.getByTestId('lane-goal-panel')).toHaveCount(0);
		await expect(page.locator('a[href*="/local/goal"]')).toHaveCount(0);

		await page.goto('/issues');
		await expect(toggle(page)).toHaveText('QUIET MODE');
		await expect(page.getByTestId('board-card').filter({ hasText: 'Draw the panel' }).first()).toBeVisible();
		await expect(page.getByTestId('orchestrating')).toHaveCount(0);
		await expect(page.locator('a[href*="/local/goal"]')).toHaveCount(0);
		// No card opens an empty issue page (a lane's goal has no issue of its own).
		await expect(page.locator('a[href$="/local/issue?id="]')).toHaveCount(0);
	} finally {
		await api(page, 'WorkService/SetOrchestration', { cwd: dir, on: false });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});
