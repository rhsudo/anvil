import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { existsSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// Goal port-chase, group 2: the Workbench sub-tab of a Local changes tab, VS Code's workbench on the tab's folder.

function repo(): string {
	const dir = scratch('workbench-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	// The workbench's own commit (VS Code's git extension) reads the repository's config: CI has no global identity.
	git('config', 'user.name', 'T');
	git('config', 'user.email', 't@example.com');
	writeFileSync(join(dir, 'README.md'), '# Hello from the workbench\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	return dir;
}

const review = (dir: string, query = '') => `/local/review?path=${encodeURIComponent(dir)}${query}`;
const subTabs = (page: Page) => page.getByRole('navigation', { name: 'Local review' }).getByRole('link');

test('sub-tab: Workbench is leftmost and the default; Changes, Commits, Guide and Review follow', async ({ page }) => {
	const dir = repo();
	await page.goto(review(dir));
	await expect(subTabs(page)).toHaveText(['Workbench', /^Changes/, /^Commits/, /^Guide/, /^Review/]);
	await expect(subTabs(page).first()).toHaveAttribute('aria-current', 'page');
	await expect(page.getByTestId('workbench')).toBeVisible();

	// Changes is a click away, in the address, and back again.
	await subTabs(page).nth(1).click();
	await expect(page).toHaveURL(/tab=changes/);
	await expect(subTabs(page).nth(1)).toHaveAttribute('aria-current', 'page');
	await expect(page.getByTestId('workbench')).toBeHidden();
	await subTabs(page).first().click();
	await expect(page).not.toHaveURL(/tab=/);
	await expect(page.getByTestId('workbench')).toBeVisible();
});

test('loading: a skeleton and a status line while it starts; a failed start shows its error and a Retry', async ({ page }) => {
	const dir = repo();
	// The server's start, held: first until the skeleton is seen, then answered with a failure, then held again.
	let answer: (() => Promise<void>) | undefined;
	let calls = 0;
	await page.route('**/anvil.v1.WorkbenchService/StartWorkbench', async (route) => {
		calls++;
		if (calls === 1) {
			await new Promise<void>((done) => (answer = async () => (await route.fulfill({ status: 503, json: { code: 'unavailable', message: 'the workbench server is not at /nowhere' } }), done())));
		}
		// Later starts wait, so the status line stays.
	});
	await page.goto(review(dir));
	const pane = page.getByTestId('workbench');
	const starting = pane.getByRole('status').filter({ hasText: 'Starting the workbench…' });
	await expect(pane.getByTestId('workbench-skeleton')).toBeVisible();
	await expect(starting).toBeVisible();
	await expect(pane.getByRole('alert')).toHaveCount(0);

	await expect.poll(() => answer !== undefined).toBe(true);
	await answer!();
	await expect(pane.getByRole('alert')).toContainText('The workbench did not start: the workbench server is not at /nowhere');
	await expect(starting).toHaveCount(0);

	await pane.getByRole('button', { name: 'Retry' }).click();
	await expect(pane.getByRole('alert')).toHaveCount(0);
	await expect(starting).toBeVisible();
	await expect.poll(() => calls).toBe(2);
});

test('opens the folder: the explorer lists its files and a file opens in the editor', async ({ page }) => {
	// The real server starts (scripts/fetch-workbench-server.sh) and the workbench loads its bundle.
	test.setTimeout(120_000);
	const dir = repo();
	await page.goto(review(dir));
	const pane = page.getByTestId('workbench');
	await expect(pane.getByTestId('workbench-skeleton')).toBeHidden({ timeout: 90_000 });
	await expect(pane.getByRole('alert')).toHaveCount(0);

	const wb = page.frameLocator('iframe[title="Workbench"]');
	const file = wb.getByRole('treeitem', { name: 'README.md' });
	await expect(file).toBeVisible({ timeout: 30_000 });
	await file.click();
	await expect(wb.locator('.editor-instance .view-lines')).toContainText('# Hello from the workbench', { timeout: 30_000 });
	// Git runs on the server beside Git Base, which it depends on: no "Cannot activate" notice.
	await expect(wb.getByRole('treeitem', { name: 'README.md' })).toBeVisible();
	await page.waitForTimeout(3000);
	await expect(wb.getByText(/Cannot activate/)).toHaveCount(0);
});

test('no folder: no workbench, and the page says so once', async ({ page }) => {
	// The review's load, held: the workbench must not start (and fail) on an empty folder meanwhile.
	let release: (() => void) | undefined;
	await page.route('**/anvil.v1.PrService/GetPr', async (route) => {
		await new Promise<void>((done) => (release = done));
		await route.fallback();
	});
	await page.goto('/local/review');
	await expect.poll(() => release !== undefined).toBe(true);
	await expect(page.getByTestId('workbench')).toHaveCount(0);
	release!();
	await expect(page.getByRole('alert')).toHaveCount(1);
});

test('stalled: a workbench page that never answers gives up after 2 minutes, with a Retry', async ({ page }) => {
	await page.clock.install();
	// Its page loads but never says ready or failed (a dropped chunk, a stale build).
	await page.route((url) => url.pathname === '/workbench', (route) => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
	await page.goto(review(repo()));
	const pane = page.getByTestId('workbench');
	await expect(pane.getByRole('status').filter({ hasText: 'Starting the workbench…' })).toBeVisible();
	await page.clock.fastForward('02:01');
	await expect(pane.getByRole('alert')).toContainText('The workbench did not start: the workbench page did not answer within 2 minutes');
	await expect(pane.getByRole('button', { name: 'Retry' })).toBeVisible();
});

// Goal port-chase, group 3: a day of editing through the server.

/** The workbench on `dir`, started and showing its explorer. */
async function openWorkbench(page: Page, dir: string) {
	await page.goto(review(dir));
	const pane = page.getByTestId('workbench');
	await expect(pane.getByTestId('workbench-skeleton')).toBeHidden({ timeout: 90_000 });
	const wb = page.frameLocator('iframe[title="Workbench"]');
	await expect(wb.getByRole('treeitem', { name: 'README.md' })).toBeVisible({ timeout: 30_000 });
	return wb;
}

/** Runs a workbench command from its command palette. */
async function command(page: Page, wb: ReturnType<Page['frameLocator']>, name: string) {
	await wb.locator('.monaco-workbench').click({ position: { x: 5, y: 200 } });
	await page.keyboard.press('F1');
	const input = wb.locator('.quick-input-widget input');
	await expect(input).toBeVisible();
	await input.fill(`>${name}`);
	await wb.locator('.quick-input-list .monaco-list-row', { hasText: name }).first().click();
}

test('search: a word across the folder lists the file it is in', async ({ page }) => {
	test.setTimeout(120_000);
	const wb = await openWorkbench(page, repo());
	await command(page, wb, 'Search: Find in Files');
	const query = wb.getByRole('textbox', { name: 'Search' }).first();
	await expect(query).toBeFocused();
	await page.keyboard.type('Hello from');
	await expect(wb.locator('.search-view .monaco-list-row', { hasText: 'README.md' })).toBeVisible({ timeout: 30_000 });
});

test('source control: a change is staged and committed', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	const wb = await openWorkbench(page, dir);
	writeFileSync(join(dir, 'README.md'), '# Changed in the workbench\n');
	await wb.getByRole('tab', { name: /^Source Control/ }).click();
	const change = wb.locator('.scm-view .monaco-list-row', { hasText: 'README.md' });
	await change.hover({ timeout: 30_000 });
	await change.getByRole('button', { name: 'Stage Changes' }).click();
	await expect.poll(() => execFileSync('git', ['diff', '--cached', '--name-only'], { cwd: dir }).toString(), { timeout: 30_000 }).toContain('README.md');
	const message = wb.locator('.scm-editor .monaco-editor').first();
	await message.click();
	await page.keyboard.type('From the workbench');
	await page.keyboard.press('ControlOrMeta+Enter');
	await expect
		.poll(() => execFileSync('git', ['log', '-1', '--format=%s'], { cwd: dir }).toString().trim(), { timeout: 30_000 })
		.toBe('From the workbench');
});

test('terminal: a command runs in the folder', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	const wb = await openWorkbench(page, dir);
	await command(page, wb, 'Terminal: Create New Terminal');
	await expect(wb.locator('.terminal-wrapper .xterm')).toBeVisible({ timeout: 30_000 });
	await wb.locator('.terminal-wrapper .xterm').click();
	await page.keyboard.type('echo ok > from-terminal.txt');
	await page.keyboard.press('Enter');
	await expect.poll(() => existsSync(join(dir, 'from-terminal.txt')), { timeout: 30_000 }).toBe(true);
});

test('switch folders: another tab reopens the one workbench on its folder; going back restores the open editors', async ({ page }) => {
	test.setTimeout(240_000);
	const a = repo();
	const b = repo();
	writeFileSync(join(b, 'only-b.txt'), 'b\n');
	const tabs = page.getByRole('tablist', { name: 'Open tabs' });
	const tab = (dir: string) => tabs.getByRole('tab', { name: `main · ${basename(dir)}` });
	const pane = page.getByTestId('workbench');
	const wb = page.frameLocator('iframe[title="Workbench"]');
	const editorTab = (name: string) => wb.locator('.tabs-container .tab', { hasText: name });

	// Both folders' tabs, kept (not previews, which the next folder would replace).
	await openWorkbench(page, a);
	await tab(a).dblclick();
	await openWorkbench(page, b);
	await tab(b).dblclick();
	await expect(wb.getByRole('treeitem', { name: 'only-b.txt' })).toBeVisible();

	// A's, by its tab, with README.md opened there.
	await tab(a).click();
	await expect(pane).toHaveAttribute('data-folder', a);
	await expect(pane.getByTestId('workbench-skeleton')).toBeHidden({ timeout: 90_000 });
	await wb.getByRole('treeitem', { name: 'README.md' }).dblclick();
	await expect(editorTab('README.md')).toBeVisible({ timeout: 30_000 });

	// B's: the skeleton, then B's folder in the one workbench, with nothing open.
	await tab(b).click();
	await expect(pane.getByTestId('workbench-skeleton')).toBeVisible();
	await expect(wb.getByRole('treeitem', { name: 'only-b.txt' })).toBeVisible({ timeout: 90_000 });
	await expect(editorTab('README.md')).toHaveCount(0);

	// Back to A by its tab: the skeleton meanwhile, then A's folder with README.md open again.
	await tab(a).click();
	await expect(pane.getByTestId('workbench-skeleton')).toBeVisible();
	await expect(pane.getByTestId('workbench-skeleton')).toBeHidden({ timeout: 90_000 });
	await expect(page.locator('iframe[title="Workbench"]')).toHaveCount(1);
	await expect(pane).toHaveAttribute('data-folder', a);
	await expect(wb.getByRole('treeitem', { name: 'only-b.txt' })).toHaveCount(0);
	await expect(editorTab('README.md')).toBeVisible({ timeout: 30_000 });

	// And to B again, by its tab: its folder, as it was left (nothing open).
	await tab(b).click();
	await expect(wb.getByRole('treeitem', { name: 'only-b.txt' })).toBeVisible({ timeout: 90_000 });
	await expect(editorTab('README.md')).toHaveCount(0);
});

test('keys: the workbench takes them only while it has focus', async ({ page }) => {
	test.setTimeout(120_000);
	const wb = await openWorkbench(page, repo());
	const rail = page.locator('button[title$="sidebar — ⌘B"]');
	const explorer = wb.locator('.part.sidebar');
	await expect(rail).toHaveAttribute('aria-pressed', 'false');
	await expect(explorer).toBeVisible();

	// In the workbench, ⌘B is its own: its side bar closes, Anvil's stays.
	await wb.getByRole('treeitem', { name: 'README.md' }).dblclick();
	await expect(wb.locator('.editor-instance .view-lines')).toContainText('Hello', { timeout: 30_000 });
	await page.keyboard.press('ControlOrMeta+b');
	await expect(explorer).toBeHidden();
	await expect(rail).toHaveAttribute('aria-pressed', 'false');

	// In Anvil, ⌘B is Anvil's: its sidebar narrows, the workbench's stays as it was.
	await page.getByRole('navigation', { name: 'Local review' }).getByRole('link', { name: 'Workbench' }).focus();
	await page.keyboard.press('ControlOrMeta+b');
	await expect(rail).toHaveAttribute('aria-pressed', 'true');
	await expect(explorer).toBeHidden();

	// And ⌘, in the workbench opens its settings, not Anvil's.
	await wb.locator('.editor-instance .view-lines').click();
	await page.keyboard.press('ControlOrMeta+,');
	await expect(wb.getByText('Commonly Used', { exact: true }).locator('visible=true').first()).toBeVisible({ timeout: 30_000 });
	await expect(page).toHaveURL(/\/local\/review/);
});

test('keys: the app menu’s ⌘W and ⌘, act in the workbench when Anvil passes them on', async ({ page }) => {
	// In the app, the menu's keys reach Anvil's page even while the workbench has focus, and the page passes them on
	// (+layout.svelte, menu()). The menu itself is the app's: here the message is sent as the page sends it.
	test.setTimeout(120_000);
	const wb = await openWorkbench(page, repo());
	const send = (id: string) =>
		page.locator('iframe[title="Workbench"]').evaluate((frame: HTMLIFrameElement, id) => frame.contentWindow!.postMessage({ type: 'menu', id }, location.origin), id);
	const editorTab = wb.locator('.tabs-container .tab', { hasText: 'README.md' });
	await wb.getByRole('treeitem', { name: 'README.md' }).dblclick();
	await expect(editorTab).toBeVisible({ timeout: 30_000 });

	await send('close-tab');
	await expect(editorTab).toHaveCount(0);
	// Anvil's own tab stays.
	await expect(page.getByRole('tablist', { name: 'Open tabs' }).getByRole('tab')).toHaveCount(1);

	await send('settings');
	await expect(wb.getByText('Commonly Used', { exact: true }).locator('visible=true').first()).toBeVisible({ timeout: 30_000 });
	await expect(page).toHaveURL(/\/local\/review/);
});
