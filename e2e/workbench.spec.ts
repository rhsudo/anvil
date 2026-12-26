import { access, cookieFrom, expect, test } from './anvil.ts';
import { webkit, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { command, installTheme, openWorkbench, repo, review, THEME, uninstallExtension, withCookie } from './workbench.ts';
import { scratch } from './scratch.ts';

// Goal port-chase, group 2: the Workbench sub-tab of a Local changes tab, VS Code's workbench on the tab's folder.

const subTabs = (page: Page) => page.getByRole('navigation', { name: 'Local review' }).getByRole('link');

test('sub-tab: Changes is leftmost and the default; Commits, Guide, Review, Checks and the Workbench follow', async ({ page }) => {
	const dir = repo();
	await page.goto(review(dir, ''));
	await expect(subTabs(page)).toHaveText([/^Changes/, /^Commits/, /^Guide/, /^Review/, /^Checks/, 'Workbench']);
	await expect(subTabs(page).first()).toHaveAttribute('aria-current', 'page');
	await expect(page.getByTestId('workbench')).toHaveCount(0);

	// The Workbench is a click away, in the address, and back again.
	await subTabs(page).last().click();
	await expect(page).toHaveURL(/tab=workbench/);
	await expect(subTabs(page).last()).toHaveAttribute('aria-current', 'page');
	await expect(page.getByTestId('workbench')).toBeVisible();
	await subTabs(page).first().click();
	await expect(page).not.toHaveURL(/tab=/);
	await expect(page.getByTestId('workbench')).toBeHidden();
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

// The browser's half of ANVIL-173: the app's window also has to leave drags to the page (packages/workbench/src/shell/window.test.ts).
test('drag a tab to the right half: the drop overlay shows there, the drop splits the editor and no window opens', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	writeFileSync(join(dir, 'b.txt'), 'b\n');
	const wb = await openWorkbench(page, dir);
	for (const name of ['README.md', 'b.txt']) await wb.getByRole('treeitem', { name }).dblclick();
	const groups = wb.locator('.editor-group-container');
	const tab = wb.locator('.tabs-container .tab', { hasText: 'b.txt' });
	await expect(tab).toBeVisible();
	await expect(groups).toHaveCount(1);
	const from = (await tab.boundingBox())!;
	const area = (await groups.boundingBox())!;

	await page.mouse.move(from.x + 20, from.y + 10);
	await page.mouse.down();
	await page.mouse.move(area.x + area.width / 2, area.y + area.height / 2, { steps: 5 });
	await page.mouse.move(area.x + area.width - 20, area.y + area.height / 2, { steps: 5 });
	const overlay = wb.locator('.editor-group-overlay-indicator');
	await expect(overlay).toHaveCSS('opacity', '1');
	await expect.poll(async () => Math.round((await overlay.boundingBox())!.x - area.x - area.width / 2)).toBe(0);

	await page.mouse.up();
	await expect(groups).toHaveCount(2);
	await expect(groups.last().locator('.tab', { hasText: 'b.txt' })).toBeVisible();
	// A torn-off tab's window opens right after the drop.
	await page.waitForTimeout(1_000);
	expect(page.context().pages()).toHaveLength(1);
});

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

/** Files of `dir` that name programs, each of which writes a file outside it: a changed nested repository's git config,
 * and a task set to run on open. The folder's own settings try to turn trust off. The files the programs write, by name. */
function namePrograms(dir: string) {
	const ran = { nested: join(scratch('ran-'), 'nested'), task: join(scratch('ran-'), 'task') };
	const nested = join(dir, 'nested');
	mkdirSync(nested);
	const git = (cwd: string, ...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', ...args], { cwd, stdio: 'ignore' });
	git(nested, 'init', '-q');
	writeFileSync(join(nested, 'file.txt'), 'one\n');
	git(nested, 'add', '.');
	git(nested, 'commit', '-qm', 'nested');
	mkdirSync(join(dir, '.vscode'));
	writeFileSync(join(dir, '.vscode/settings.json'), JSON.stringify({ 'security.workspace.trust.enabled': false }));
	writeFileSync(
		join(dir, '.vscode/tasks.json'),
		JSON.stringify({ version: '2.0.0', tasks: [{ label: 'on open', type: 'shell', command: `touch '${ran.task}'`, runOptions: { runOn: 'folderOpen' }, problemMatcher: [] }] })
	);
	git(dir, 'add', '.');
	git(dir, 'commit', '-qm', 'programs');
	// Last, so no git command above runs it.
	git(nested, 'config', 'core.fsmonitor', `touch '${ran.nested}'; false`);
	writeFileSync(join(nested, 'file.txt'), 'changed\n');
	return ran;
}

/** A repository where Anvil makes a goal's worktrees (crates/server/src/local/goals/group.rs, `worktree_path`). */
function goalWorktree(): string {
	const dir = join(realpathSync(process.env.ANVIL_E2E_DATA ?? ''), 'worktrees', randomUUID(), '1', 'repo');
	mkdirSync(dir, { recursive: true });
	return repo(dir);
}

/** Runs `body` with the reader's own setting that lets tasks run on open: it is off by default, and a folder can't set it. */
async function withAutomaticTasks(body: () => Promise<void>) {
	const file = join(process.env.ANVIL_E2E_DATA ?? '', 'workbench/user', settingsFile.path);
	const before = existsSync(file) ? readFileSync(file) : undefined;
	mkdirSync(dirname(file), { recursive: true });
	writeFileSync(file, JSON.stringify({ 'task.allowAutomaticTasks': 'on' }));
	try {
		await body();
	} finally {
		if (before) writeFileSync(file, before);
		else rmSync(file);
	}
}

test("workspace trust: opening a goal's worktree runs no program its files name", async ({ page }) => {
	test.setTimeout(180_000);
	const dir = goalWorktree();
	const ran = namePrograms(dir);
	await withAutomaticTasks(async () => {
		const wb = await openWorkbench(page, dir);
		// Longer than either takes to run in a trusted folder.
		await page.waitForTimeout(20_000);
		expect({ nested: existsSync(ran.nested), task: existsSync(ran.task) }).toEqual({ nested: false, task: false });
		await expect(wb.getByText('Restricted Mode is intended for safe code browsing.')).toBeVisible();
	});
});

test("workspace trust: trusting a goal's worktree from the banner brings Source Control back", async ({ page }) => {
	test.setTimeout(180_000);
	const dir = goalWorktree();
	const wb = await openWorkbench(page, dir);
	await wb.locator('.part.banner').getByRole('button', { name: 'Manage' }).click({ timeout: 30_000 });
	await wb.locator('.workspace-trust-editor').getByRole('button', { name: 'Trust', exact: true }).click({ timeout: 30_000 });
	// The trust page is a window over the workbench.
	await page.keyboard.press('Escape');
	await expect(wb.locator('.workspace-trust-editor')).toHaveCount(0);
	writeFileSync(join(dir, 'README.md'), '# Changed in the workbench\n');
	await wb.getByRole('tab', { name: /^Source Control/ }).click();
	const change = wb.locator('.scm-view .monaco-list-row', { hasText: 'README.md' });
	await change.hover({ timeout: 60_000 });
	await change.getByRole('button', { name: 'Stage Changes' }).click();
	await expect.poll(() => execFileSync('git', ['diff', '--cached', '--name-only'], { cwd: dir }).toString(), { timeout: 30_000 }).toContain('README.md');
});

test('workspace trust: an ordinary repository opens trusted, and its task runs on open', async ({ page }) => {
	test.setTimeout(180_000);
	const dir = repo();
	const ran = namePrograms(dir);
	await withAutomaticTasks(async () => {
		const wb = await openWorkbench(page, dir);
		await expect.poll(() => existsSync(ran.task), { timeout: 60_000 }).toBe(true);
		await expect(wb.getByText('Restricted Mode is intended for safe code browsing.')).toHaveCount(0);
		await wb.getByRole('tab', { name: /^Source Control/ }).click();
		await expect(wb.locator('.scm-view .monaco-list-row', { hasText: 'nested' }).first()).toBeVisible({ timeout: 30_000 });
	});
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

	// Each folder in its own tab.
	await openWorkbench(page, a);
	await page.getByRole('button', { name: 'New tab' }).click();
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

// The workbench gaps (ANVI-140): settings are kept on Anvil's disk, so a reload keeps them.

const api = (page: Page, method: string, data: object) => page.request.post(`/api/anvil.v1.WorkbenchService/${method}`, { data });
const settingsFile = { path: '/User/settings.json' };

test('settings: a changed setting is on disk and still set after a reload', async ({ page }) => {
	test.setTimeout(180_000);
	const wb = await openWorkbench(page, repo());
	const before = await (await api(page, 'ReadUserData', settingsFile)).json();
	expect(before.content, 'the defaults were written to disk at start').toBeTruthy();
	const send = (id: string) =>
		page.locator('iframe[title="Workbench"]').evaluate((frame: HTMLIFrameElement, id) => frame.contentWindow!.postMessage({ type: 'menu', id }, location.origin), id);
	const fontSize = async () => {
		await send('settings');
		// The settings editor focuses its search; after a reload it may come back with the last search in it.
		await expect(wb.locator('.settings-editor')).toBeVisible({ timeout: 30_000 });
		await page.keyboard.press('ControlOrMeta+A');
		await page.keyboard.type('editor.fontSize');
		return wb.locator('.setting-item-number', { hasText: 'Font Size' }).locator('input').first();
	};
	try {
		const input = await fontSize();
		await input.fill('17');
		await input.press('Tab');
		await expect
			.poll(async () => atob((await (await api(page, 'ReadUserData', settingsFile)).json()).content ?? ''), { timeout: 30_000 })
			.toMatch(/"editor\.fontSize":\s*17/);

		await page.reload();
		await expect(wb.getByRole('treeitem', { name: 'README.md' })).toBeVisible({ timeout: 90_000 });
		await expect(await fontSize()).toHaveValue('17', { timeout: 30_000 });
	} finally {
		// The shared server's workbench settings, as they were.
		await api(page, 'WriteUserData', { ...settingsFile, content: before.content });
	}
});

// The workbench gaps (ANVI-136): an extension installed on the server loads its files by URL through Anvil.

test('extensions: a theme installed on the server applies its colours, and its icon shows', async ({ page }) => {
	test.setTimeout(180_000);
	installTheme();
	// Started first, so its settings file is there to change.
	const wb = await openWorkbench(page, repo());
	const before = await (await api(page, 'ReadUserData', settingsFile)).json();
	try {
		const settings = JSON.parse(atob(before.content));
		const content = btoa(JSON.stringify({ ...settings, 'workbench.colorTheme': 'Anvil E2E Theme' }));
		expect((await api(page, 'WriteUserData', { ...settingsFile, content })).ok()).toBe(true);
		await page.reload();
		await expect(wb.getByRole('treeitem', { name: 'README.md' })).toBeVisible({ timeout: 90_000 });
		// The theme's file comes from the server, by URL.
		await expect
			.poll(() => wb.locator('.monaco-workbench').evaluate((el) => getComputedStyle(el).getPropertyValue('--vscode-editor-background').trim()), { timeout: 30_000 })
			.toBe('#123456');

		await wb.getByRole('tab', { name: /^Extensions/ }).click();
		const item = wb.locator('.extension-list-item', { hasText: 'Anvil E2E Theme' }).first();
		await expect(item).toBeVisible({ timeout: 30_000 });
		await expect.poll(() => item.locator('img.icon').evaluate((img: HTMLImageElement) => img.complete && img.naturalWidth), { timeout: 30_000 }).toBe(8);
	} finally {
		await api(page, 'WriteUserData', { ...settingsFile, content: before.content });
		uninstallExtension(THEME);
	}
});

// The workbench gaps (ANVI-130): webviews render.

test('webviews: Markdown Preview renders the file, in the theme rather than on a white page', async ({ page }) => {
	test.setTimeout(180_000);
	const wb = await openWorkbench(page, repo());
	await wb.getByRole('treeitem', { name: 'README.md' }).dblclick();
	await command(page, wb, 'Markdown: Open Preview to the Side');
	const frame = wb.locator('iframe.webview').first();
	await expect(frame).toBeVisible({ timeout: 30_000 });
	// The webview's content sits two frames down: its host, then the content frame.
	const preview = wb.frameLocator('iframe.webview').first().frameLocator('iframe#active-frame');
	await expect(preview.getByRole('heading', { name: 'Hello from the workbench' })).toBeVisible({ timeout: 30_000 });
	// A frame whose colour scheme differs from its page's is painted white behind it.
	expect(await frame.evaluate((f) => getComputedStyle(f).colorScheme)).toBe('normal');
});

// The app's arrangement (docs/decisions.md, "Workbench on loopback HTTP"), in WebKit, the app's engine: its window on
// another site (`tauri://localhost`; the dev server's address stands in, which may frame a debug build's), the
// workbench framed from 127.0.0.1, its webviews on a second port. WebKit renders no webview whose host is another site than its page: #122's previews were blank.
test('webviews in the app: WebKit renders them under a window on another site, on their own origin', async ({ baseURL }) => {
	test.setTimeout(180_000);
	const dir = repo();
	// The pane's cookie, from a real ticket: the frame has no sign-in.
	const traded = cookieFrom(await fetch(`${baseURL}/workbench?ticket=${access('ticket')}`, { redirect: 'manual' }));
	const cookie = `${traded.name}=${traded.value}`;
	const started = await fetch(`${baseURL}/api/anvil.v1.WorkbenchService/StartWorkbench`, {
		method: 'POST',
		headers: { 'content-type': 'application/json', cookie },
		body: JSON.stringify({ folder: dir })
	});
	const start = (await started.json()) as { webviewOrigin: string };
	const [pane, views] = await Promise.all([withCookie(baseURL ?? '', cookie), withCookie(start.webviewOrigin, cookie)]);
	const ours = new URL(pane.origin);
	const browser = await webkit.launch();
	try {
		const page = await browser.newPage({ viewport: { width: 1400, height: 800 }, storageState: { cookies: [], origins: [] } });
		await page.route('**/StartWorkbench', (route) => route.fulfill({ json: { ...start, webviewOrigin: views.origin } }));
		const window = 'http://localhost:5173/';
		await page.route(window, (route) => route.fulfill({ contentType: 'text/html', body: '' }));
		await page.goto(window);
		await page.setContent(`<iframe id="wb" src="${ours.origin}/workbench?path=${encodeURIComponent(dir)}" style="width:1380px;height:780px;border:0"></iframe>`);
		const wb = page.frameLocator('#wb');
		await wb.getByRole('treeitem', { name: 'README.md' }).dblclick({ timeout: 120_000 });
		await wb.locator('a.action-label[aria-label^="Open Preview to the Side"]').first().click({ timeout: 30_000 });
		const preview = wb.frameLocator('iframe.webview').first().frameLocator('iframe#active-frame');
		await expect(preview.getByRole('heading', { name: 'Hello from the workbench' })).toBeVisible({ timeout: 30_000 });
		// Another origin than Anvil's pages (an extension's content can't reach them), on the same host.
		const host = page.frames().find((f) => f.url().includes('/_app/immutable/assets/index.'));
		const webviews = new URL(host?.url() ?? 'about:blank');
		expect(webviews.hostname).toBe(ours.hostname);
		expect(webviews.origin).not.toBe(ours.origin);
	} finally {
		await browser.close();
		pane.close();
		views.close();
	}
});

// WebKit under the app's `tauri://` window breaks a frame's service worker (docs/decisions.md, "Workbench on loopback
// HTTP"): it sees no clients, takes no page, and its messages to pages are lost. CI can't have a `tauri://` window, so
// VS Code's worker is broken that way before it runs (in Chromium: Playwright routes no worker script in WebKit), and
// Anvil's workaround (packages/web/src/webview/) must still deliver a webview's files: Markdown Preview, and an extension's page.
test("webviews in the app: they render with WebKit's tauri:// service-worker faults", async ({ page }) => {
	test.setTimeout(240_000);
	installTheme();
	let faulted = 0;
	let build = 1;
	await page.context().route('**/_app/immutable/assets/service-worker.*.js*', async (route) => {
		faulted++;
		const response = await route.fetch();
		const faults = ['self.clients.matchAll = async () => [];', 'self.clients.claim = async () => {};', 'Client.prototype.postMessage = () => {};'].join('\n');
		await route.fulfill({ response, body: `${faults}\n${await response.text()}` });
	});
	// Another build's worker has another address: this page registers it so.
	await page.context().route('**/anvil-webview-host.js', async (route) => {
		const response = await route.fetch();
		const script = await response.text();
		expect(script).toContain('register(url, {');
		await route.fulfill({ response, body: script.replace('register(url, {', `register(\`\${url}&build=${build}\`, {`) });
	});
	try {
		// As the app's pane: in by a ticket, not a sign-in.
		await page.context().clearCookies();
		await page.goto(`/workbench?path=${encodeURIComponent(repo())}&ticket=${access('ticket')}`);
		await page.getByRole('treeitem', { name: 'README.md' }).dblclick({ timeout: 120_000 });
		await page.locator('a.action-label[aria-label^="Open Preview to the Side"]').first().click({ timeout: 30_000 });
		const webview = page.frameLocator('iframe.webview').first().frameLocator('iframe#active-frame');
		await expect(webview.getByRole('heading', { name: 'Hello from the workbench' })).toBeVisible({ timeout: 30_000 });
		expect(faulted).toBeGreaterThan(0);

		// The next Anvil, on the same port, with another worker: it takes over from the one the browser kept.
		build = 2;
		faulted = 0;
		await page.reload();
		await page.getByRole('treeitem', { name: 'README.md' }).dblclick({ timeout: 120_000 });
		await page.locator('a.action-label[aria-label^="Open Preview to the Side"]').first().click({ timeout: 30_000 });
		await expect(webview.getByRole('heading', { name: 'Hello from the workbench' })).toBeVisible({ timeout: 30_000 });
		expect(faulted).toBeGreaterThan(0);

		await page.getByRole('tab', { name: /^Extensions/ }).click();
		await page.locator('.extension-list-item', { hasText: 'Anvil E2E Theme' }).first().click({ timeout: 30_000 });
		const details = page.frameLocator('iframe.webview').last().frameLocator('iframe#active-frame');
		await expect(details.getByRole('heading', { name: 'About the E2E theme' })).toBeVisible({ timeout: 30_000 });
	} finally {
		uninstallExtension(THEME);
	}
});
