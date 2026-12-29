// Files on a phone, in WebKit: a repository's and a worktree's folders, the search, a file read and edited, and the Mac's
// own changes never overwritten.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, readFileSync, rmSync, statSync, symlinkSync, utimesSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { expect, PASSWORD, test } from './anvil.ts';
import { api, repo } from './goal.ts';
import { back, fits, ok, onComputer, title } from './phone.ts';
import { scratch } from './scratch.ts';

test.use({ ...devices['iPhone 15'] });

/** A repository Anvil has, with these files committed, and a worktree of it. */
async function added(page: Page, files: Record<string, string> = {}) {
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	for (const [path, text] of Object.entries(files)) {
		mkdirSync(dirname(join(dir, path)), { recursive: true });
		writeFileSync(join(dir, path), text);
	}
	git('add', '.');
	git('commit', '-q', '--allow-empty', '-m', 'files');
	const side = `${dir}-side`;
	git('worktree', 'add', '-q', '-b', 'side', side);
	const { path } = await ok(page, 'LocalService/AddRepo', { path: dir });
	return { root: path as string, name: basename(dir), side };
}
const at = (root: string, rest: Record<string, string> = {}) => `/files?${new URLSearchParams({ root, ...rest })}`;
const entry = (page: Page, name: string) => page.getByTestId('entry').filter({ has: page.getByText(name, { exact: true }) });
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const box = (page: Page) => page.getByRole('textbox', { name: /^Text of/ });
const saved = (page: Page) => page.getByRole('status').filter({ hasText: 'Saved on your Mac, not committed' });
const leaving = (page: Page) => page.getByRole('dialog', { name: 'Leave without saving?' });
/** A line of the open file, by its number. */
const line = (page: Page, n: number, where = 'file') => page.getByTestId(where).locator(`[data-line="${n}"]`);

test.afterEach(async ({ page }) => {
	const { repos = [] } = await ok(page, 'LocalService/GetLocal', {});
	for (const { path } of repos) await api(page, 'LocalService/RemoveRepo', { path });
});

test('files are browsed in a repository and a worktree, never outside', async ({ page }) => {
	const { root, name, side } = await added(page, { 'src/deep/a.ts': 'one\n', 'src/b.ts': 'two\n', '.gitignore': 'out/\n' });
	const outside = scratch('outside-');
	writeFileSync(join(outside, 'secret.txt'), 'secret\n');
	symlinkSync(outside, join(root, 'away'));
	mkdirSync(join(root, 'out'));
	writeFileSync(join(root, 'out/o.js'), 'o\n');
	writeFileSync(join(root, 'new.md'), 'new\n');
	writeFileSync(join(root, 'src/b.ts'), 'three\n');
	writeFileSync(join(side, 'only-here.txt'), 'side\n');
	// The worktree is the newest, and the page still opens on the repository's own checkout.
	const later = Date.now() / 1000 + 60;
	utimesSync(join(side, 'only-here.txt'), later, later);

	await page.goto('/more');
	await page.getByRole('main').getByRole('link', { name: /^Files/ }).tap();
	await expect(page).toHaveURL('/files');
	await expect(title(page)).toHaveText('Files');
	await expect(page.locator('header')).toContainText(`${name} · main`);
	await expect(page.getByTestId('entry')).toHaveText([/^\s*out\s*Ignored\s*$/, /^\s*src\s*Changed\s*$/, /^\s*\.gitignore\s*$/, /^\s*a\.txt\s*$/, /^\s*away\s*New\s*$/, /^\s*new\.md\s*New\s*$/, /^\s*plan\.md\s*$/]);
	await fits(page, 'a folder');

	await entry(page, 'src').tap();
	await expect(title(page)).toHaveText('src');
	await expect(page.getByTestId('entry')).toHaveText([/^\s*deep\s*$/, /^\s*b\.ts\s*Changed\s*$/]);
	await entry(page, 'deep').tap();
	await entry(page, 'a.ts').tap();
	await expect(line(page, 1)).toHaveText('one');
	await expect(title(page)).toHaveText('a.ts');
	// Back goes up, a folder at a time.
	for (const up of ['deep', 'src', 'Files']) {
		await back(page).tap();
		await expect(title(page)).toHaveText(up);
	}

	// Not through a link, and not by an address.
	await entry(page, 'away').tap();
	await expect(page.getByRole('alert')).toContainText('leads outside this folder');
	for (const rest of [{ folder: '../' }, { folder: 'away' }, { file: 'away/secret.txt' }, { file: '.git/config' }] as Record<string, string>[]) {
		await page.goto(at(root, rest));
		await expect(page.getByRole('alert').first()).toContainText(/this folder/);
		await expect(page.getByText('secret', { exact: true })).toHaveCount(0);
	}
	await page.goto(at(outside));
	await expect(page.getByRole('alert')).toContainText('not a repository or worktree Anvil has');

	// The worktree has its own files; the page opens on it again.
	await page.goto('/files');
	await button(page, 'Change repository').tap();
	await fits(page, 'the repositories');
	await page.getByRole('dialog', { name: 'Repository' }).getByRole('link', { name: /side · worktree/ }).tap();
	await expect(entry(page, 'only-here.txt')).toContainText('New');
	await expect(entry(page, 'new.md')).toHaveCount(0);
	await page.goto('/files');
	await expect(entry(page, 'only-here.txt')).toBeVisible();

	// The computer has the page too, by its address alone: VS Code is its way to files, so the sidebar has no Files.
	await onComputer(page, async () => {
		await page.goto('/files');
		const rail = page.getByRole('navigation', { name: 'Anvil' });
		await expect(rail.getByRole('link', { name: 'Local', exact: true })).toBeVisible();
		await expect(rail.getByRole('link', { name: 'Files', exact: true })).toHaveCount(0);
		await entry(page, 'src').click();
		await entry(page, 'b.ts').click();
		await expect(line(page, 1)).toHaveText('two');
	});
});

test('search finds names and text and opens the line', async ({ page }) => {
	const long = Array.from({ length: 400 }, (_, n) => (n === 299 ? 'const Needle = 1;' : `const line${n + 1} = "${'x'.repeat(90)}";`)).join('\n');
	const { root } = await added(page, { 'src/long.ts': `${long}\n`, 'needle.txt': 'nothing\n', '.gitignore': '*.log\n' });
	writeFileSync(join(root, 'needle.log'), 'needle\n');
	writeFileSync(join(root, 'fresh.txt'), '  a needle, not committed\n');
	await page.goto(at(root));
	const search = page.getByRole('searchbox', { name: 'Search files and text' });
	await search.fill('needle');
	const names = page.getByRole('region', { name: 'Files' });
	await expect(names.getByRole('link')).toHaveText([/^\s*needle\.txt\s*$/]);
	const found = page.getByTestId('found-line');
	await expect(found).toHaveText([/^\s*a needle, not committed\s*fresh\.txt:1\s*$/, /^\s*const Needle = 1;\s*src\/long\.ts:300\s*$/]);
	await fits(page, 'a search');

	await found.nth(1).tap();
	await expect(title(page)).toHaveText('long.ts');
	await expect(line(page, 300)).toHaveText('const Needle = 1;');
	await expect(line(page, 300)).toBeInViewport();
	// Back is what was found.
	await back(page).tap();
	await expect(found).toHaveCount(2);
	await expect(title(page)).toHaveText('Files');
	await search.fill('no such words');
	await expect(page.getByText('Nothing found')).toBeVisible();
	await search.fill('');
	await expect(entry(page, 'needle.log')).toBeVisible();
});

test('a file is read in colour, and a picture or huge file says so', async ({ page }) => {
	const wide = `const wide = '${'w'.repeat(300)}';`;
	const { root } = await added(page, { 'a.ts': `// Read me\nexport const answer = 42;\n${wide}\n` });
	writeFileSync(join(root, 'photo.png'), Buffer.concat([Buffer.from('\x89PNG\r\n\0', 'latin1'), Buffer.alloc(2_340_000)]));
	writeFileSync(join(root, 'data.bin'), Buffer.from([1, 0, 2]));
	writeFileSync(join(root, 'huge.txt'), 'a line\n'.repeat(200_000));
	writeFileSync(join(root, 'large.ts'), 'export const answer = 42;\n'.repeat(38_000));
	await page.goto(at(root, { file: 'a.ts' }));
	await expect(line(page, 2)).toHaveText('export const answer = 42;');
	// Its words have colours of their own, and each line its number (the last one is empty, as in VS Code).
	const colours = await line(page, 2).locator('span').evaluateAll((all) => new Set(all.map((e) => getComputedStyle(e).color)).size);
	expect(colours).toBeGreaterThan(2);
	await expect(page.getByTestId('file').locator('[data-column-number]')).toHaveText(['1', '2', '3', '4']);
	await fits(page, 'a file');

	// A long line wraps, or scrolls.
	const tall = async () => (await line(page, 3).boundingBox())?.height ?? Infinity;
	const wrap = button(page, 'Wrap long lines');
	await expect(wrap).toHaveAttribute('aria-pressed', 'true');
	const wrapped = await tall();
	expect(wrapped).toBeLessThan(Infinity);
	await wrap.tap();
	await expect.poll(tall).toBeLessThan(wrapped / 2);
	expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
	await page.reload();
	await expect(wrap).toHaveAttribute('aria-pressed', 'false');
	await wrap.tap();

	for (const [file, says] of [['photo.png', 'A PNG picture, 2.3 MB'], ['data.bin', 'Not a text file, 3 bytes'], ['huge.txt', 'Too large to show here, 1.4 MB']]) {
		await page.goto(at(root, { file }));
		await expect(page.getByRole('heading', { name: says, exact: true })).toBeVisible();
		await expect(button(page, 'Edit')).toHaveCount(0);
	}
	// Just under the limit: it opens at any line, and only what shows is drawn.
	await page.goto(at(root, { file: 'large.ts', line: '37000' }));
	await expect(line(page, 37_000)).toBeInViewport({ timeout: 30_000 });
	expect(await page.getByTestId('file').locator('[data-line]').count()).toBeLessThan(2000);
});

test('Markdown shows formatted, or raw when the reader says so', async ({ page }) => {
	const wide = Array.from({ length: 12 }, (_, n) => `column${n}`).join(' | ');
	const { root } = await added(page, {
		'docs/guide.md': `# The guide\n\nSee [the notes](../notes.md), [this folder](./) and [the web](https://example.com/x).\n\n![A plan](plan.png)\n\n| ${wide} |\n|${'---|'.repeat(12)}\n| ${wide} |\n\n\`\`\`\nconst long = '${'x'.repeat(200)}';\n\`\`\`\n`,
		'docs/plan.png': 'x',
		'notes.md': 'Some **bold** words\n',
		'a.ts': 'one\n'
	});
	const formatted = page.getByTestId('formatted');
	const raw = button(page, 'Raw text');
	const guide = at(root, { file: 'docs/guide.md' });
	await page.goto(guide);
	await expect(formatted.getByRole('heading', { name: 'The guide' })).toBeVisible();
	await expect(button(page, 'Wrap long lines')).toHaveCount(0);
	await fits(page, 'Markdown, formatted');
	await expect(formatted.getByRole('link', { name: 'the web' })).toHaveAttribute('target', '_blank');
	await expect(formatted.getByRole('link', { name: 'Image: A plan' })).toHaveAttribute('href', at(root, { file: 'docs/plan.png' }));
	await expect(formatted.getByRole('link', { name: 'this folder' })).toHaveAttribute('href', at(root, { folder: 'docs' }));

	// Raw, kept for the next file and visit; a file that isn't Markdown has no such choice.
	await raw.tap();
	await expect(line(page, 1)).toHaveText('# The guide');
	await expect(formatted).toHaveCount(0);
	await fits(page, 'Markdown, raw');
	await page.goto(at(root, { file: 'notes.md' }));
	await expect(line(page, 1)).toHaveText('Some **bold** words');
	await page.goto(at(root, { file: 'a.ts' }));
	await expect(line(page, 1)).toHaveText('one');
	await expect(raw).toHaveCount(0);
	await page.goto(guide);
	await raw.tap();

	// A link of the repository opens here.
	await formatted.getByRole('link', { name: 'the notes' }).tap();
	await expect(title(page)).toHaveText('notes.md');
	await expect(formatted.locator('strong')).toHaveText('bold');
	// An edit is of the text, and formatted again once saved.
	await button(page, 'Edit').tap();
	await box(page).fill('Some *other* words\n');
	await button(page, 'Save').tap();
	await expect(formatted.locator('em')).toHaveText('other');
	// A line that was asked for is one of the text; the choice stays.
	await page.goto(at(root, { file: 'notes.md', line: '1' }));
	await expect(line(page, 1)).toHaveText('Some *other* words');
	await page.goto(at(root, { file: 'notes.md' }));
	await expect(formatted).toBeVisible();

	await onComputer(page, async () => {
		await page.goto(guide);
		await expect(formatted.getByRole('heading', { name: 'The guide' })).toBeVisible();
		await raw.click();
		await expect(line(page, 1)).toHaveText('# The guide');
		await raw.click();
		await formatted.getByRole('link', { name: 'the notes' }).click();
		await expect(formatted.locator('em')).toHaveText('other');
	});
});

test("an edit is saved and keeps the file's line endings and mode", async ({ page }) => {
	const { root } = await added(page, { 'run.sh': 'one\r\ntwo\nthree\r\n' });
	const file = join(root, 'run.sh');
	chmodSync(file, 0o755);
	await page.goto(at(root, { file: 'run.sh' }));
	await button(page, 'Edit').tap();
	await expect(box(page)).toHaveValue('one\ntwo\nthree\n');
	for (const [name, value] of [['autocapitalize', 'off'], ['autocorrect', 'off'], ['spellcheck', 'false']]) await expect(box(page)).toHaveAttribute(name, value);
	await expect(button(page, 'Save')).toBeDisabled();
	await box(page).fill('one\nnew\ntwo\nthree\n');
	await fits(page, 'an edit');
	await button(page, 'Save').tap();
	await expect(saved(page)).toBeVisible();
	await expect(line(page, 2)).toHaveText('new');
	expect(readFileSync(file, 'utf8')).toBe('one\r\nnew\r\ntwo\nthree\r\n');
	expect(statSync(file).mode & 0o777).toBe(0o755);
	// Nothing changed is nothing to ask about.
	await button(page, 'Edit').tap();
	await button(page, 'Cancel').tap();
	await expect(line(page, 1)).toHaveText('one');
	await back(page).tap();
	await expect(entry(page, 'run.sh')).toContainText('Changed');
});

test('a file changed on the Mac is not overwritten', async ({ page }) => {
	const { root } = await added(page, { 'notes.txt': 'first\nsecond\n' });
	const file = join(root, 'notes.txt');
	const disk = () => readFileSync(file, 'utf8');
	const both = page.getByRole('region', { name: 'Two versions' });
	const change = async (mine: string, theirs: string) => {
		await page.goto(at(root, { file: 'notes.txt' }));
		await button(page, 'Edit').tap();
		await box(page).fill(mine);
		writeFileSync(file, theirs);
		await button(page, 'Save').tap();
		await expect(both).toContainText('This file changed on the Mac');
		expect(disk()).toBe(theirs);
	};

	await change('first\nmine\n', 'first\ntheirs\n');
	const versions = page.getByTestId('versions');
	await expect(versions).toContainText('theirs');
	await expect(versions).toContainText('mine');
	await fits(page, 'two versions');
	await button(page, 'On the Mac').tap();
	await expect(line(page, 2, 'versions')).toHaveText('theirs');
	await button(page, 'Yours').tap();
	await expect(line(page, 2, 'versions')).toHaveText('mine');
	// Go on editing changes nothing, and the next Save asks again.
	await button(page, 'Go on editing').tap();
	await expect(box(page)).toHaveValue('first\nmine\n');
	await button(page, 'Save').tap();
	await expect(both).toBeVisible();
	// Changed a third time while the reader looked: Keep mine is about the version that was shown.
	writeFileSync(file, 'first\ntheirs again\n');
	await button(page, 'Keep mine').tap();
	await button(page, 'On the Mac').tap();
	await expect(line(page, 2, 'versions')).toHaveText('theirs again');
	expect(disk()).toBe('first\ntheirs again\n');
	await button(page, 'Keep mine').tap();
	await expect(saved(page)).toBeVisible();
	expect(disk()).toBe('first\nmine\n');

	await change('other\n', 'the Mac\n');
	await button(page, 'Take the Mac’s').tap();
	await expect(line(page, 1)).toHaveText('the Mac');
	expect(disk()).toBe('the Mac\n');
	// The edit is gone with it.
	await page.reload();
	await expect(line(page, 1)).toHaveText('the Mac');

	// Deleted there: said, and written again only when asked.
	await button(page, 'Edit').tap();
	await box(page).fill('back\n');
	rmSync(file);
	await button(page, 'Save').tap();
	await expect(both).toContainText('deleted on the Mac');
	await button(page, 'Keep mine').tap();
	await expect(saved(page)).toBeVisible();
	expect(disk()).toBe('back\n');
});

test('an unsaved edit outlives a reload and a sign-in', async ({ page }) => {
	const { root } = await added(page, { 'notes.txt': 'first\n', 'other.md': 'other\n' });
	const file = join(root, 'notes.txt');
	const address = at(root, { file: 'notes.txt' });
	await page.goto(address);
	await button(page, 'Edit').tap();
	await box(page).fill('typed\n');
	// As a phone drops a page in the background: no question, and nothing lost.
	await page.reload();
	await expect(box(page)).toHaveValue('typed\n');

	// The connection is cut: Save says so and keeps it, and so does a page opened then.
	await page.route('**/anvil.v1.FilesService/*', (r) => r.abort());
	await button(page, 'Save').tap();
	await expect(page.getByRole('alert')).toContainText('Not saved');
	await page.reload();
	await expect(box(page)).toHaveValue('typed\n');
	await page.unroute('**/anvil.v1.FilesService/*');

	// Leaving asks first, by a button and by Back.
	for (const leave of [() => back(page).tap(), () => button(page, 'Cancel').tap()]) {
		await leave();
		await expect(leaving(page)).toBeVisible();
		await fits(page, 'the question');
		await leaving(page).getByRole('button', { name: 'Go on editing' }).tap();
		await expect(leaving(page)).toBeHidden();
		await expect(box(page)).toHaveValue('typed\n');
	}

	// The sign-in ends: the password page, then the file with the edit, which saves.
	await box(page).fill('typed more\n');
	await ok(page, 'AccessService/SignOutEverywhere', {});
	await expect(page).toHaveURL(/\/sign-in\?to=/, { timeout: 30_000 });
	await page.getByLabel('Password').fill(PASSWORD);
	await page.getByRole('button', { name: 'Sign in' }).tap();
	await expect(page).toHaveURL(address);
	await expect(box(page)).toHaveValue('typed more\n');
	expect(readFileSync(file, 'utf8')).toBe('first\n');
	await button(page, 'Save').tap();
	await expect(saved(page)).toBeVisible();
	expect(readFileSync(file, 'utf8')).toBe('typed more\n');

	// The answer to a save was lost: the file has the edit, so there is none left to save.
	await button(page, 'Edit').tap();
	await box(page).fill('lost\n');
	await page.route('**/anvil.v1.FilesService/SaveFile', async (r) => {
		await r.fetch();
		await r.abort();
	});
	await button(page, 'Save').tap();
	await expect(page.getByRole('alert')).toContainText('Not saved');
	await page.unroute('**/anvil.v1.FilesService/SaveFile');
	await button(page, 'Save').tap();
	await expect(saved(page)).toBeVisible();

	// Thrown away, it is gone, and the reader is where they were going. A computer's tabs ask too, and go there after.
	await button(page, 'Edit').tap();
	await box(page).fill('not this\n');
	await back(page).tap();
	await leaving(page).getByRole('button', { name: 'Throw my edit away' }).tap();
	await expect(entry(page, 'notes.txt')).toBeVisible();
	await entry(page, 'notes.txt').tap();
	await expect(line(page, 1)).toHaveText('lost');
	await onComputer(page, async () => {
		await page.goto(address);
		await button(page, 'Edit').click();
		await box(page).fill('on the computer\n');
		const tabs = page.getByRole('tablist', { name: 'Open tabs' });
		await page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Local', exact: true }).click();
		await leaving(page).getByRole('button', { name: 'Go on editing' }).click();
		await expect(tabs.getByRole('tab', { selected: true })).toContainText('notes.txt');
		await expect(box(page)).toHaveValue('on the computer\n');
		await page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Local', exact: true }).click();
		await leaving(page).getByRole('button', { name: 'Throw my edit away' }).click();
		await expect(page).toHaveURL('/local');
	});
	expect(readFileSync(file, 'utf8')).toBe('lost\n');
});
