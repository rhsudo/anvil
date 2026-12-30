// A first run with nothing configured (invariant 10): no Forgejo, no GitHub. Each service is an optional
// adapter, and no screen shows an error because one is missing.
import { expect, test } from './anvil.ts';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import type { Page } from '@playwright/test';
import { scratch } from './scratch.ts';

/** A repository with no remote: main (a.txt) and feature (a commit), on feature. */
function repo(): { dir: string; git: (...args: string[]) => string } {
	const dir = scratch('first-run-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir }).toString().trim();
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	git('config', 'user.name', 'T');
	git('config', 'user.email', 't@example.com');
	writeFileSync(join(dir, 'a.txt'), 'a1\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	git('checkout', '-qb', 'feature');
	writeFileSync(join(dir, 'a.txt'), 'a2\n');
	git('commit', '-qam', 'feature work');
	return { dir, git };
}

async function addRepo(page: Page, dir: string) {
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree').filter({ hasText: 'feature' })).toBeVisible();
}

/** Each page's own content, loaded, then no alert on it. */
async function noAlert(page: Page, path: string, loaded: (p: Page) => ReturnType<Page['getByText']>) {
	await page.goto(path);
	await expect(loaded(page).first()).toBeVisible();
	await expect(page.locator('[role=alert]')).toHaveCount(0);
}

test('Settings opens on the optional adapters', async ({ page }) => {
	await page.goto('/');
	await expect(page.getByRole('link', { name: 'Adapters', exact: true })).toHaveAttribute('aria-current', 'page');
	await expect(page.getByText('Anvil works with none of them')).toBeVisible();

	const forgejo = page.getByTestId('adapter-forgejo');
	await expect(forgejo).toContainText('Remote pull requests');
	await expect(forgejo).toContainText('Not set up');
	await expect(forgejo.getByRole('link', { name: 'Set up' })).toHaveAttribute('href', /\?section=forgejo$/);

	// The fake pi's models.json lists models.
	const models = page.getByTestId('adapter-models');
	await expect(models).toContainText(/\d+ models?/);
	await expect(models.getByRole('link', { name: 'Set up' })).toHaveAttribute('href', /\?section=ai$/);
	// Behind its feature flag, off by default (flags.spec.ts).
	await expect(page.getByTestId('adapter-github')).toHaveCount(0);

	await page.getByRole('link', { name: 'Forgejo', exact: true }).click();
	await expect(page.getByLabel('Forgejo base URL')).toBeVisible();
});

test('Nothing configured shows no error', async ({ page }) => {
	await noAlert(page, '/', (p) => p.getByTestId('adapter-forgejo'));
	await noAlert(page, '/overview', (p) => p.getByTestId('adapter-hint'));
	await expect(page.getByTestId('adapter-hint').locator('..').getByRole('link')).toHaveAttribute('href', /\?section=forgejo$/);
	await noAlert(page, '/queue', (p) => p.getByTestId('adapter-hint'));
	await expect(page.getByTestId('adapter-hint')).toContainText('Remote pull requests come from the Forgejo adapter.');
	await expect(page.getByTestId('adapter-hint').locator('..').getByRole('link')).toHaveAttribute('href', /\?section=forgejo$/);
	await expect(page.getByTestId('sync')).not.toContainText('Sign in');
	await noAlert(page, '/local', (p) => p.getByRole('button', { name: '+ Repository' }));
	await noAlert(page, '/issues', (p) => p.getByRole('heading', { level: 2 }));
	await noAlert(page, '/work', (p) => p.getByText('Nothing queued'));
	await noAlert(page, '/inbox', (p) => p.getByText('No threads'));
});

test('Signed out, the queue still lists a Local PR', async ({ page }) => {
	const { dir } = repo();
	await addRepo(page, dir);
	const res = await page.request.post('/api/anvil.v1.LocalService/CreateLocalPr', {
		data: { path: dir, head: 'feature', base: 'main', title: 'Local only work' }
	});
	expect(res.ok(), await res.text()).toBe(true);
	await page.goto('/queue');
	await expect(page.getByTestId('adapter-hint')).toBeVisible();
	await expect(page.getByTestId('queue-row').filter({ hasText: 'Local only work' })).toBeVisible();
});

test('A signed-in Forgejo shows no setup hint', async ({ page }) => {
	await page.route('**/api/anvil.v1.AuthService/GetAuth', (route) =>
		route.fulfill({ json: { status: { hasToken: true, login: 'reader', forgejoVersion: '11.0' } } })
	);
	await page.goto('/queue');
	await expect(page.getByTestId('sync')).toBeVisible();
	await page.goto('/overview');
	await expect(page.getByTestId('sync')).toBeVisible();
	// Longer than GetAuth takes on a local server.
	await page.waitForTimeout(1500);
	await expect(page.getByTestId('adapter-hint')).toHaveCount(0);
});

test('with no model, AI shows as off and the review works', async ({ page }) => {
	const off = { json: { unavailable: 'No models in models.json' } };
	await page.route('**/api/anvil.v1.AgentService/ListModels', (route) => route.fulfill(off));
	await page.route('**/api/anvil.v1.AiReviewService/GetAiReviewSetup', (route) => route.fulfill(off));
	await page.route('**/api/anvil.v1.GuideService/GetSetup', (route) => route.fulfill(off));
	const { dir } = repo();
	await addRepo(page, dir);
	await page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree').filter({ hasText: 'feature' }).click();
	await expect(page.getByRole('region', { name: 'a.txt', exact: true })).toBeVisible();

	for (const tab of ['Review', 'Guide']) {
		await page.getByRole('link', { name: new RegExp(`^${tab}`) }).click();
		const hint = page.getByTestId('adapter-hint').filter({ hasText: tab === 'Review' ? 'AI reviews are off' : 'Guides are off' });
		await expect(hint).toBeVisible();
		await expect(hint).toContainText('No models in models.json');
		await expect(hint.locator('..').getByRole('link')).toHaveAttribute('href', /\?section=ai$/);
		await expect(page.locator('[role=alert]')).toHaveCount(0);
	}

	// Models come back: Settings reads them again, never the stale off.
	await page.unroute('**/api/anvil.v1.AgentService/ListModels');
	await page.goto('/?section=adapters');
	await expect(page.getByTestId('adapter-models')).toContainText(/\d+ models?/);
});

test('a repository with no origin, then two remotes, pushes on request', async ({ page }) => {
	const { dir, git } = repo();
	await addRepo(page, dir);
	const region = page.getByRole('region', { name: basename(dir), exact: true });
	const remotes = region.getByTestId('remotes');

	// (1) No remote: Local only, PRs on Local, nothing to push, and no screen calls it an error.
	await expect(remotes).toContainText('No remote · Local only');
	await expect(remotes).toContainText('PRs: Local');
	await expect(remotes.getByRole('button', { name: /^Push/ })).toHaveCount(0);
	await noAlert(page, '/issues', (p) => p.getByRole('heading', { level: 2 }));
	await noAlert(page, '/work', (p) => p.getByTestId('work-repository').or(p.getByText('Nothing queued')));

	// (2) Two bare remotes, added with git: both show after Fetch and refresh.
	const bare = (name: string) => {
		const b = scratch(`${name}-`);
		execFileSync('git', ['init', '-q', '--bare', b]);
		git('remote', 'add', name, b);
		return (...args: string[]) => execFileSync('git', args, { cwd: b }).toString().trim();
	};
	const one = bare('one');
	const two = bare('two');
	await page.goto('/local');
	await page.getByRole('button', { name: 'Fetch and refresh' }).click();
	await expect(remotes.getByText('one', { exact: true })).toBeVisible();
	await expect(remotes.getByText('two', { exact: true })).toBeVisible();

	// (3) Push to the first only.
	await remotes.getByRole('button', { name: 'Push', exact: true }).click();
	// While it runs, the menu's other choices are off: one push at a time.
	let pushes = 0;
	let release!: () => void;
	const held = new Promise<void>((r) => (release = r));
	const PUSH = '**/anvil.v1.LocalService/PushRepo';
	await page.route(PUSH, async (route) => (pushes++, await held, await route.continue()));
	await page.getByRole('menuitem', { name: /^one/ }).click();
	await expect(page.getByRole('menuitem', { name: /^one/ })).toHaveAttribute('aria-busy', 'true');
	await page.getByRole('menuitem', { name: 'All remotes' }).dispatchEvent('click');
	await expect(page.getByRole('menuitem', { name: 'All remotes' })).toBeDisabled();
	release();
	await expect(region.getByText('Pushed to one')).toBeVisible();
	await expect(page.getByRole('menu')).toHaveCount(0);
	expect(pushes).toBe(1);
	await page.unroute(PUSH);
	expect(one('rev-parse', 'main')).toBe(git('rev-parse', 'main'));
	expect(() => two('rev-parse', '--verify', '-q', 'main')).toThrow();

	// (4) All remotes: the second has it too.
	await remotes.getByRole('button', { name: 'Push', exact: true }).click();
	await page.getByRole('menuitem', { name: 'All remotes' }).click();
	await expect(region.getByText('Pushed to two')).toBeVisible();
	expect(two('rev-parse', 'main')).toBe(git('rev-parse', 'main'));
	await expect(page.locator('[role=alert]')).toHaveCount(0);
});

test('with no model, the queue offers no Brief: it says briefings are off', async ({ page }) => {
	const { dir } = repo();
	await addRepo(page, dir);
	const res = await page.request.post('/api/anvil.v1.LocalService/CreateLocalPr', {
		data: { path: dir, head: 'feature', base: 'main', title: 'Brief this one' }
	});
	expect(res.ok(), await res.text()).toBe(true);
	const bar = page.getByTestId('briefings');

	// With a model (the fake pi), the bar offers Brief.
	await page.goto('/queue');
	await expect(bar.getByRole('button', { name: /^(Brief \d+ PRs?|Write briefing)$/ })).toBeVisible();

	// No model: the bar says so, links to Settings › AI, and offers nothing to run.
	await page.route('**/api/anvil.v1.AgentService/ListModels', (route) => route.fulfill({ json: { unavailable: 'No models in models.json' } }));
	await page.reload();
	await expect(bar.getByTestId('adapter-hint')).toContainText('Briefings are off');
	await expect(bar.getByTestId('adapter-hint').locator('..').getByRole('link')).toHaveAttribute('href', /\?section=ai$/);
	await expect(bar.getByRole('button', { name: /^(Brief|Write briefing)/ })).toHaveCount(0);
	await expect(page.locator('[role=alert]')).toHaveCount(0);
});
