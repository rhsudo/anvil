// Local on a phone, in WebKit: the repositories, one's own page, what starts from it, and stars that every browser shares.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { rmSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { api, repo, screen } from './goal.ts';
import { agents, back, fits, ok, onComputer, start, title } from './phone.ts';
import { scratch } from './scratch.ts';

test.use({ ...devices['iPhone 15'] });

const git = (cwd: string, ...args: string[]) => execFileSync('git', args, { cwd }).toString().trim();
/** A repository Anvil has, with a branch of its own in a worktree: its folder as Anvil names it, and the worktree's. */
async function added(page: Page) {
	const dir = repo();
	const side = `${dir}-side`;
	git(dir, 'worktree', 'add', '-q', '-b', 'side', side);
	const { path } = await ok(page, 'LocalService/AddRepo', { path: dir });
	return { path: path as string, name: basename(dir), side };
}
const row = (page: Page, name: string) => page.getByTestId('repository').filter({ hasText: name });
const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const sheet = (page: Page, name: string) => page.getByRole('dialog', { name });
const at = (path: string) => `/local?repo=${encodeURIComponent(path)}`;
const star = (page: Page, name: string) => button(page, `Star ${name}: show it on the Overview`);
const stars = async (page: Page) => (await ok(page, 'SettingsService/GetSettings', {})).settings.starredRepos ?? [];

test.afterEach(async ({ page }) => {
	const { repos = [] } = await ok(page, 'LocalService/GetLocal', {});
	for (const { path } of repos) await api(page, 'LocalService/RemoveRepo', { path });
});

test('a star follows to another browser', async ({ page, browser, baseURL }) => {
	const one = await added(page);
	const two = await added(page);
	// A browser that kept its own star, as every one did before Anvil kept them.
	const KEY = 'anvil.starredRepos';
	const phone = async (kept?: string[]) => {
		const { defaultBrowserType: _, ...iPhone } = devices['iPhone 15'];
		const origins = kept ? [{ origin: new URL(baseURL!).origin, localStorage: [{ name: KEY, value: JSON.stringify(kept) }] }] : [];
		const context = await browser.newContext({ ...iPhone, baseURL, storageState: { cookies: await page.context().cookies(), origins } });
		return context.newPage();
	};
	const old = await phone([one.path]);
	const kept = () => old.evaluate((key) => localStorage.getItem(key), KEY);

	// Anvil doesn't answer: the star still shows, and stays where it was.
	await old.route('**/anvil.v1.SettingsService/ChangeSetting', (r) => r.abort());
	await old.goto('/local');
	await expect(old.getByRole('alert')).toBeVisible();
	await expect(row(old, one.name)).toContainText('Starred');
	expect(await kept()).toBe(JSON.stringify([one.path]));
	// It does: Anvil has the star, and only then the browser drops it.
	await old.unroute('**/anvil.v1.SettingsService/ChangeSetting');
	await old.reload();
	await expect.poll(kept).toBeNull();
	await expect(row(old, one.name)).toContainText('Starred');
	expect(await stars(page)).toEqual([one.path]);

	// Another browser has it, and stars the other repository.
	await page.goto('/local');
	await expect(row(page, one.name)).toContainText('Starred');
	await expect(row(page, two.name)).not.toContainText('Starred');
	await row(page, two.name).tap();
	await star(page, two.name).tap();
	await expect(star(page, two.name)).toHaveAttribute('aria-pressed', 'true');
	await old.reload();
	await expect(row(old, two.name)).toContainText('Starred');

	// Taken off there, it doesn't come back with the browser that brought it. The computer's Local and Overview agree.
	await old.goto(at(one.path));
	await star(old, one.name).tap();
	await expect(star(old, one.name)).toHaveAttribute('aria-pressed', 'false');
	await old.reload();
	await expect(star(old, one.name)).toHaveAttribute('aria-pressed', 'false');
	await onComputer(page, async () => {
		await page.goto('/local');
		await expect(star(page, two.name)).toHaveAttribute('aria-pressed', 'true');
		await expect(star(page, one.name)).toHaveAttribute('aria-pressed', 'false');
		await page.goto('/overview');
		const starred = page.getByRole('region', { name: 'Starred repositories' });
		await expect(starred).toContainText(two.name);
		await expect(starred).not.toContainText(one.name);
	});
	await old.context().close();
});

test('Local lists repositories and opens one', async ({ page }) => {
	const one = await added(page);
	const two = await added(page);
	writeFileSync(join(one.side, 'notes.txt'), 'x\n');
	await ok(page, 'IssueService/CreateIssue', { cwd: one.path, type: 'work', title: 'Sort the notes', body: 'x' });
	await page.goto('/more');
	await page.getByRole('link', { name: /^Local/ }).tap();
	await expect(title(page)).toHaveText('Local');
	await expect(page.locator('header')).toContainText('2 repositories · 0 sessions');
	await expect(row(page, one.name)).toContainText('2 branches · 1 open issue');
	await expect(row(page, one.name)).toContainText('1 uncommitted in side');
	await expect(row(page, two.name)).toContainText('2 branches · 0 open issues');
	await expect(row(page, two.name)).toContainText('Nothing uncommitted');
	await fits(page, 'Local');

	// Fetch and refresh reads the folders again, and says what couldn't be fetched.
	writeFileSync(join(two.path, 'more.txt'), 'x\n');
	git(two.path, 'remote', 'add', 'gone', '/nowhere/at/all');
	await button(page, 'Fetch and refresh').tap();
	await expect(row(page, two.name)).toContainText('1 uncommitted in main');
	await expect(row(page, two.name)).toContainText('Fetch failed');

	await row(page, one.name).tap();
	await expect(page).toHaveURL(at(one.path));
	await expect(title(page)).toHaveText(one.name);
	await expect(page.locator('header')).toContainText(one.path);
	await expect(page.getByRole('link', { name: '1 open issue' })).toBeVisible();
	await back(page).tap();
	await expect(page).toHaveURL('/local');
	await back(page).tap();
	await expect(page).toHaveURL('/more');

	// One Anvil doesn't have.
	await page.goto(at('/nowhere/at/all'));
	await expect(page.getByText("This repository isn't in Anvil")).toBeVisible();
});

test('a branch opens its uncommitted changes', async ({ page }) => {
	const { path, side } = await added(page);
	writeFileSync(join(side, 'notes.txt'), 'x\n');
	// A detached worktree is always folded; a locked one says so.
	const loose = `${path}-loose`;
	git(path, 'worktree', 'add', '-q', '--detach', loose);
	git(path, 'worktree', 'lock', side);
	await page.goto(at(path));
	const tree = (name: string) => page.getByTestId('worktree').filter({ hasText: name });
	await expect(tree(basename(side))).toContainText(/locked · .*1 uncommitted · \d+ min ago/);
	await expect(tree(basename(loose))).toBeHidden();
	await page.getByText('1 more', { exact: true }).tap();
	await expect(tree(basename(loose))).toContainText('detached');
	await fits(page, 'a repository');

	await tree(basename(side)).tap();
	await expect(page).toHaveURL(/\/local\/review\?path=/);
	await expect(page.getByText('notes.txt').first()).toBeVisible();
	await back(page).tap();
	await expect(page).toHaveURL(at(path));
});

test('a session, an issue and a Local pull request start from a repository', async ({ page }) => {
	test.setTimeout(120_000);
	await added(page);
	const { path, name, side } = await added(page);
	writeFileSync(join(side, 'notes.txt'), 'x\n');
	git(side, 'add', '.');
	git(side, 'commit', '-qm', 'notes');
	await agents(page);
	const form = sheet(page, 'New session');
	const press = (what: string) => form.getByRole('button', { name: what, exact: true }).tap();
	const field = (what: string) => form.getByLabel(what, { exact: true });
	const session = async () => {
		await page.goto(at(path));
		await button(page, 'Session').tap();
		await expect(field('Repository').locator('option:checked')).toHaveText(name);
	};
	const opened = async (text: string | RegExp) => {
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		await expect(screen(page)).toContainText(text);
	};

	// Claude Code in a worktree, with a first prompt.
	await session();
	await field('Worktree').selectOption({ label: 'side' });
	await field('First prompt').fill('sort-the-notes');
	await fits(page, "a repository's New session");
	await press('Start');
	await opened(/argv:.*sort-the-notes/);
	await expect(page.locator('header')).toContainText(basename(side));
	// pi on its model, in the repository.
	await session();
	await press('pi');
	await field('pi model').selectOption('local/fast');
	await press('Start');
	await opened(/--model\|local\/fast\|/);
	// A conversation by its id.
	await session();
	await press('Resume by id…');
	await field('Resume a conversation').fill('conv-42');
	await press('Start');
	await opened(/--resume\|conv-42/);
	// A shell.
	await session();
	await press('Shell');
	await press('Start a shell');
	await opened(/\S/);

	// An issue: the form is this repository's.
	const issue = async () => {
		await page.goto(at(path));
		await page.getByRole('link', { name: 'Issue', exact: true }).tap();
		await expect(page.getByLabel('Repository', { exact: true }).locator('option:checked')).toHaveText(name);
	};
	await issue();
	await page.getByRole('textbox', { name: 'The problem' }).fill('Print the notes');
	await button(page, 'Save as written').tap();
	await expect(page.getByRole('status')).toContainText('Saved: Print the notes');
	const { issues } = await ok(page, 'IssueService/ListIssues', {});
	expect(issues.filter((i: { cwd: string }) => i.cwd === path).map((i: { title: string }) => i.title)).toEqual(['Print the notes']);

	// Pair and Quiet: a shell, an issue as written and a Local pull request, as on the desktop.
	for (const mode of ['MODE_PAIR', 'MODE_QUIET']) {
		await ok(page, 'SettingsService/SetMode', { mode });
		await session();
		await expect(form.getByRole('button', { name: 'Start a shell' })).toBeVisible();
		for (const what of ['Claude Code', 'pi', 'Resume by id…']) await expect(form.getByRole('button', { name: what, exact: true }), `${what} in ${mode}`).toHaveCount(0);
		await expect(form.getByRole('region', { name: 'Repository session' })).toHaveCount(0);
		await issue();
		await expect(button(page, 'Save as written')).toBeVisible();
		await expect(button(page, 'Write it up')).toHaveCount(0);
	}

	// The Local pull request, still in Quiet mode: the branch with a worktree into the default one.
	await page.goto(at(path));
	await button(page, 'More actions').tap();
	await fits(page, "a repository's actions");
	await page.getByRole('button', { name: 'Open a Local pull request' }).tap();
	const pull = sheet(page, 'Open a Local pull request');
	await expect(pull.getByLabel('Head branch')).toHaveValue('side');
	await expect(pull.getByLabel('Base branch')).toHaveValue('main');
	await expect(pull.getByRole('button', { name: 'Open PR' })).toBeDisabled();
	await pull.getByLabel('Title').fill('The notes');
	await pull.getByLabel('Description').fill('Sorted.');
	await fits(page, 'Open a Local pull request');
	// Refused: it says why, and keeps what was typed.
	await pull.getByLabel('Head branch').fill('nowhere');
	await pull.getByRole('button', { name: 'Open PR' }).tap();
	await expect(pull.getByRole('alert')).toBeVisible();
	await expect(pull.getByLabel('Title')).toHaveValue('The notes');
	await pull.getByLabel('Head branch').fill('side');
	await pull.getByRole('button', { name: 'Open PR' }).tap();
	await expect(page).toHaveURL(/\/local\/pr\?path=.*&n=1$/);
	await expect(title(page)).toHaveText('The notes · #1');
	await expect(page.getByTestId('description')).toContainText('Sorted.');

	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	await api(page, 'TerminalService/StopAllTerminals', {});
});

test('a repository is added by its path and removed', async ({ page }) => {
	const dir = repo();
	await page.goto('/local');
	await expect(page.getByText('No repositories yet')).toBeVisible();
	await button(page, 'Add a repository').tap();
	const form = sheet(page, 'Add a repository');
	const folder = form.getByLabel('Repository folder');
	await expect(folder).toHaveAttribute('autocapitalize', 'off');
	await expect(form.getByRole('button', { name: /Choose/ })).toHaveCount(0);
	await fits(page, 'Add a repository');
	await folder.fill('/nowhere/at/all');
	await form.getByRole('button', { name: 'Add', exact: true }).tap();
	await expect(form.getByRole('alert')).toBeVisible();
	await expect(folder).toHaveValue('/nowhere/at/all');
	// The computer's window has the same form, with what was typed in it.
	await onComputer(page, () => expect(page.getByLabel('Repository folder')).toHaveValue('/nowhere/at/all'));
	await folder.fill(dir);
	await folder.press('Enter');
	await expect(form).toBeHidden();
	await expect(row(page, basename(dir))).toBeVisible();

	// Removed only after the question; its folder stays.
	await row(page, basename(dir)).tap();
	const ask = async () => {
		await button(page, 'More actions').tap();
		await page.getByRole('button', { name: 'Remove from Anvil' }).tap();
	};
	const question = sheet(page, `Remove ${basename(dir)} from Anvil?`);
	await ask();
	await expect(question).toContainText('Its folder stays');
	await fits(page, 'removing a repository');
	await question.getByRole('button', { name: 'Cancel' }).tap();
	await expect(question).toBeHidden();
	expect((await ok(page, 'LocalService/GetLocal', {})).repos).toHaveLength(1);
	await ask();
	await question.getByRole('button', { name: 'Remove', exact: true }).tap();
	await expect(page).toHaveURL('/local');
	await expect(page.getByText('No repositories yet')).toBeVisible();
	expect(git(dir, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe('main');
});

test('a repository is pushed and set to always sync', async ({ page }) => {
	const { path } = await added(page);
	const bare = (name: string) => {
		const b = scratch(`${name}-`);
		git(b, 'init', '-q', '--bare');
		git(path, 'remote', 'add', name, b);
		return b;
	};
	// Nothing to push to yet.
	await page.goto(at(path));
	await expect(page.getByTestId('remotes')).toContainText('Local only');
	await expect(page.getByRole('switch', { name: 'Always sync' })).toHaveCount(0);
	await expect(button(page, /^Push/)).toHaveCount(0);

	const one = bare('one');
	const two = bare('two');
	await page.reload();
	await fits(page, 'a repository with two remotes');
	await button(page, 'Push to one').tap();
	await expect(page.getByText('Pushed to one')).toBeVisible();
	await expect(page.getByText('Pushed to two')).toHaveCount(0);
	expect(git(one, 'rev-parse', 'main')).toBe(git(path, 'rev-parse', 'main'));
	expect(git(two, 'for-each-ref')).toBe('');

	// All of them, one gone: each says what became of it.
	rmSync(two, { recursive: true });
	await button(page, 'Push to all remotes').tap();
	await expect(page.getByRole('alert')).toContainText(/^two: \S/);
	await expect(page.getByText('Pushed to one')).toBeVisible();
	await fits(page, 'a push that failed');

	// Always sync is kept; refused, the switch goes back and says why.
	const sync = page.getByRole('switch', { name: 'Always sync' });
	await expect(sync).not.toBeChecked();
	await sync.tap();
	await expect(sync).toBeEnabled();
	await page.reload();
	await expect(sync).toBeChecked();
	// So is the push that failed.
	await expect(page.getByRole('alert')).toContainText("main didn't reach two");
	await page.route('**/anvil.v1.LocalService/SetAlwaysSync', (r) => r.fulfill({ status: 500, json: { code: 'internal', message: 'The disk is full.' } }));
	await sync.tap();
	await expect(page.getByRole('alert').filter({ hasText: 'The disk is full.' })).toBeVisible();
	await expect(sync).toBeChecked();
	// The star is this page's too.
	await star(page, basename(path)).tap();
	await expect.poll(() => stars(page)).toContain(path);
});

test('a comment on a local review is posted to the inbox', async ({ page }) => {
	const { side } = await added(page);
	await agents(page);
	writeFileSync(join(side, 'a.txt'), 'b\n');
	writeFileSync(join(side, 'notes.txt'), 'x\n');
	const session = await start(page, side, { prompt: 'phone-local' });
	const pr = { local: { path: side, mode: 'uncommitted', base: '' } };
	const comment = (path: string, body: string) => ok(page, 'PrService/SaveDraft', { pr, draft: { path, side: 'after', line: 1, body } });
	await comment('a.txt', 'Why b?');
	await comment('notes.txt', 'Whose notes?');
	// This one's line leaves the diff.
	rmSync(join(side, 'notes.txt'));
	const review = `/local/review?path=${encodeURIComponent(side)}&mode=uncommitted`;
	const posted = page.getByTestId('posted');
	const post = button(page, 'Post to inbox');

	await page.goto(review);
	await button(page, 'Comments not on this diff (1)').tap();
	await post.tap();
	await expect(posted).toContainText('Posted to the inbox for phone-local');
	await expect(page.getByTestId('unsent')).toHaveCount(0);

	await page.getByTestId('file-list').getByText('a.txt').tap();
	// On its way, it can't be pressed again.
	let go = () => {};
	await page.route('**/*PrService/PostDraftToInbox', async (route) => {
		await new Promise<void>((done) => (go = done));
		await route.continue();
	});
	await expect(page.getByTestId('unsent')).toContainText('Why b?');
	await fits(page, 'a local comment');
	await post.tap();
	await expect(button(page, 'Posting…')).toBeDisabled();
	go();
	await expect(page.getByTestId('line-comments').getByTestId('posted')).toContainText('Posted to the inbox for phone-local');
	await expect(page.getByTestId('unsent')).toHaveCount(0);
	await fits(page, 'a posted comment');
	await posted.getByRole('link', { name: 'Open the thread' }).tap();
	await expect(page).toHaveURL(/\/inbox\?thread=/);
	await expect(page.getByText('Why b?')).toBeVisible();
	await ok(page, 'TerminalService/StopTerminal', { id: session });
});
