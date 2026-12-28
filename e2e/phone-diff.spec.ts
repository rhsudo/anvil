// Reading a pull request's changes on a phone, in WebKit: the list of files, one file at a time, and what a diff hides.
// Each test has a Local PR of its own, from a scratch repository.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { back, fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const price = `export function totalPrice(items: { price: number; count: number }[], tax: number) {\n  let total = 0; // ${'a long comment that runs past the edge of the screen '.repeat(6)}\n  for (const item of items) {\n    total += item.price * item.count;\n  }\n  return Math.round(total * (1 + tax) * 100) / 100;\n}\n`;
/** Four functions of 60 lines; line 90 is in the second. */
const deep = (changed: string) =>
	[0, 1, 2, 3].map((f) => [`export function part${f}(): void {`, ...Array.from({ length: 58 }, (_, i) => (f === 1 && i === 28 ? `  log('${changed}');` : `  log(${f * 100 + i});`)), '}', ''].join('\n')).join('');
const guide = `# Guide\n\n${Array.from({ length: 12 }, (_, i) => `Line ${i} of the guide.`).join('\n')}\n`;
const files: Record<string, [string?, string?]> = {
	'old/guide.md': [guide],
	'docs/guide.md': [undefined, guide],
	'package-lock.json': ['{ "name": "app", "version": "1.0.0" }\n', '{ "name": "app", "version": "1.0.1" }\n'],
	'src/fmt.ts': ['export function sum(a: number, b: number) {\n  return a+b;\n}\n', 'export function sum(a: number, b: number) {\n  return a + b;\n}\n'],
	'src/from.ts': [`export const a = 1;\n\n${price}`, 'export const a = 1;\n'],
	'src/lib/deep.ts': [deep('before'), deep('after')],
	'src/to.ts': ['export const b = 2;\n', `export const b = 2;\n\n${price}`]
};
/** The files in the order the list has them: a folder's folders, then its files. */
const ORDER = ['docs/guide.md', 'src/lib/deep.ts', 'src/fmt.ts', 'src/from.ts', 'src/to.ts', 'package-lock.json'];

/** A new Local PR with those files: its folder, and its page's address. `later`: files a second commit writes. */
async function localPr(page: Page, later?: Record<string, string>) {
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	const write = (side: 0 | 1) => {
		for (const [path, sides] of Object.entries(files)) {
			mkdirSync(dirname(join(dir, path)), { recursive: true });
			if (sides[side] === undefined) rmSync(join(dir, path), { force: true });
			else writeFileSync(join(dir, path), sides[side]);
		}
		git('add', '-A');
		git('commit', '-qm', side ? 'Move the price' : 'The files');
	};
	write(0);
	git('checkout', '-q', '-b', 'feature');
	write(1);
	if (later) {
		for (const [path, text] of Object.entries(later)) writeFileSync(join(dir, path), text);
		git('add', '-A');
		git('commit', '-qm', 'Say what b is\n\nIt was never written down.');
	}
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Move the price', body: 'Why.' });
	return { dir, url: `/local/pr?path=${encodeURIComponent(dir)}&n=1&tab=changes` };
}

const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const file = (page: Page, path: string) => page.locator(`[data-testid="tree-file"][data-path="${path}"]`);
const folder = (page: Page, path: string) => page.locator(`[data-testid="tree-folder"][data-path="${path}"]`);
/** The list's row that opens a file. */
const row = (page: Page, path: string) => file(page, path).getByRole('button', { name: new RegExp(`^${path.split('/').pop()!.replace('.', '\\.')}`) });
const viewed = (page: Page) => page.getByTestId('viewed-count');
const code = (page: Page) => page.locator('[data-testid="diff-scroller"] [data-line]');

/** Waits until `path` is the open file, the only one drawn, with its structure read. */
async function reads(page: Page, path: string) {
	const drawn = page.getByTestId('changes-diff');
	await expect(drawn).toHaveCount(1);
	await expect(drawn).toHaveAttribute('data-path', path);
	await expect(page.locator('header')).toContainText(`File ${ORDER.indexOf(path) + 1} of ${ORDER.length}`);
}

test('the file list shows what is viewed and opens the first file that is not', async ({ page }) => {
	const { url } = await localPr(page);
	await page.goto(url);
	await expect(page.getByTestId('tree-file')).toHaveCount(ORDER.length);
	expect(await page.getByTestId('tree-file').evaluateAll((all) => all.map((e) => (e as HTMLElement).dataset.path))).toEqual(ORDER);
	await expect(viewed(page)).toHaveText(`0 of ${ORDER.length} files viewed`);
	await expect(row(page, 'src/lib/deep.ts')).toContainText('+1 −1');
	await fits(page, 'the file list');

	// A search leaves the files it matches.
	await page.getByRole('searchbox', { name: 'Find a file' }).fill('DEEP');
	await expect(page.getByTestId('tree-file')).toHaveCount(1);
	await page.getByRole('searchbox', { name: 'Find a file' }).fill('nothing like it');
	await expect(page.getByText('No files match.')).toBeVisible();
	await page.getByRole('searchbox', { name: 'Find a file' }).fill('');

	// A folder folds, and is marked whole.
	await folder(page, 'src').getByRole('button', { name: /^src/ }).tap();
	await expect(page.getByTestId('tree-file')).toHaveCount(2);
	await folder(page, 'src').getByRole('button', { name: /^src/ }).tap();
	await button(page, 'Mark folder docs as viewed').tap();
	await expect(viewed(page)).toHaveText(`1 of ${ORDER.length} files viewed`);
	await expect(row(page, 'docs/guide.md')).toContainText('Viewed');
	await button(page, 'Mark folder docs as unviewed').tap();
	await expect(viewed(page)).toHaveText(`0 of ${ORDER.length} files viewed`);
	await button(page, 'Mark folder docs as viewed').tap();

	// A file's symbols are read when it unfolds, before it was ever opened.
	await button(page, 'Symbols in to.ts').tap();
	await expect(file(page, 'src/to.ts').getByTestId('tree-symbol')).toContainText(['totalPrice']);
	await fits(page, "a file's symbols");

	// The mark is the server's: a reload has it, and the button goes to the first file without one.
	await expect(async () => {
		await page.reload();
		await expect(viewed(page)).toHaveText(`1 of ${ORDER.length} files viewed`, { timeout: 2000 });
	}).toPass();
	await button(page, 'Continue reading').tap();
	await reads(page, 'src/lib/deep.ts');
	await page.reload();
	await reads(page, 'src/lib/deep.ts');
	await back(page).tap();
	await expect(viewed(page)).toBeVisible();
});

test('Viewed, next file walks the files, and the list jumps to any of them', async ({ page }) => {
	const { dir, url } = await localPr(page);
	const pr = { owner: '', repo: '', index: 1, local: { path: dir, mode: '', base: '' } };
	const { threads } = await ok(page, 'PrService/GetThreads', { pr });
	await ok(page, 'PrService/SaveDraft', { pr, draft: { path: 'src/lib/deep.ts', side: 'after', line: 90, body: 'Say why.', headSha: threads.headSha } });
	const asked = new Set<string>();
	page.on('request', (r) => {
		if (r.url().endsWith('PrService/GetFileParts')) asked.add(r.postDataJSON().path);
	});
	await page.goto(url);
	await expect(viewed(page)).toHaveText(`0 of ${ORDER.length} files viewed · 1 unsent comment`);
	await button(page, 'Start reading').tap();
	await reads(page, 'docs/guide.md');
	await button(page, 'Viewed, next file').tap();
	await reads(page, 'src/lib/deep.ts');
	// Only what was opened was asked for.
	await expect(code(page).first()).toBeVisible();
	expect([...asked]).toEqual(['docs/guide.md', 'src/lib/deep.ts']);
	// The reader's comment shows under its line, to read.
	await expect(page.getByTestId('line-comments')).toContainText('Say why.');
	await fits(page, 'an open file');

	// The mark is taken back, and its file is there again.
	await button(page, /^Undo/).tap();
	await reads(page, 'docs/guide.md');
	await expect(page.getByTestId('open-file')).toHaveAttribute('data-viewed', 'false');
	await expect(button(page, /^Undo/)).toHaveCount(0);

	// Without a mark: forward and back.
	await button(page, 'Next file, without a mark').tap();
	await reads(page, 'src/lib/deep.ts');
	await button(page, 'Previous file').tap();
	await reads(page, 'docs/guide.md');

	// The list opens from the file, and jumps to a symbol of any other.
	await page.getByTestId('open-file').tap();
	await button(page, 'Symbols in to.ts').tap();
	await file(page, 'src/to.ts').getByTestId('tree-symbol').filter({ hasText: 'totalPrice' }).getByRole('button').tap();
	await reads(page, 'src/to.ts');
	await expect(page.locator('[data-line][data-here]').first()).toBeInViewport();

	// From there the walk goes on to the files not viewed, round to those before; the last one ends in the review.
	await button(page, 'Viewed, next file').tap();
	await reads(page, 'package-lock.json');
	for (const next of ['docs/guide.md', 'src/lib/deep.ts', 'src/fmt.ts', 'src/from.ts']) {
		await button(page, 'Viewed, next file').tap();
		await reads(page, next);
	}
	await button(page, 'Viewed, finish review…').tap();
	const sheet = page.getByRole('dialog', { name: 'Finish review' });
	await expect(sheet).toContainText(`${ORDER.length} of ${ORDER.length} files viewed. Sends 1 draft.`);
	await fits(page, 'the review sheet');
	await sheet.getByRole('textbox', { name: 'Review summary' }).fill('One question.');
	await sheet.getByRole('radio', { name: /^Comment/ }).tap();
	await sheet.getByRole('button', { name: 'Submit review' }).tap();
	await expect(sheet).toBeHidden();
	await expect(page.getByTestId('files')).toContainText('Review posted.');
	await expect(viewed(page)).toHaveText(`${ORDER.length} of ${ORDER.length} files viewed`);

	// Back from a file leads to the list, not through the files read.
	await row(page, 'src/lib/deep.ts').tap();
	await expect(page.getByTestId('line-comments')).toContainText('Say why.');
	await expect(button(page, 'Finish review…')).toBeVisible();
	await button(page, 'Next file, without a mark').tap();
	await reads(page, 'src/fmt.ts');
	await page.goBack();
	await expect(viewed(page)).toBeVisible();
});

test("long lines wrap until switched, and the desktop's setting stays", async ({ page }) => {
	const { url } = await localPr(page);
	const at = `${url}&file=${encodeURIComponent('src/to.ts')}`;
	/** How far the code goes past the screen. */
	const past = () => page.locator('[data-testid="diff-scroller"] [data-code]').first().evaluate((el) => el.scrollWidth - el.clientWidth);
	const wrap = button(page, 'Wrap long lines');
	await page.goto(at);
	await expect(code(page).first()).toBeVisible();
	await expect(wrap).toHaveAttribute('aria-pressed', 'true');
	expect(await past()).toBeLessThanOrEqual(1);

	await wrap.tap();
	await expect(wrap).toHaveAttribute('aria-pressed', 'false');
	await expect.poll(past).toBeGreaterThan(500);
	await fits(page, 'long lines that scroll');
	await page.reload();
	await expect(wrap).toHaveAttribute('aria-pressed', 'false');
	await expect.poll(past).toBeGreaterThan(500);

	// The desktop, in the same browser: its own setting, whichever way either changes.
	const desktop = button(page, 'Wrap');
	await wrap.tap();
	await onComputer(page, async () => {
		await expect(desktop).toHaveAttribute('aria-pressed', 'false');
		await desktop.click();
		await expect(desktop).toHaveAttribute('aria-pressed', 'true');
	});
	await wrap.tap();
	await onComputer(page, async () => {
		await page.reload();
		await expect(desktop).toHaveAttribute('aria-pressed', 'true');
	});
	await expect(wrap).toHaveAttribute('aria-pressed', 'false');
});

test('hidden lines, quiet changes, moves and lock files open as on the desktop', async ({ page }) => {
	const { url } = await localPr(page);
	const open = async (path: string) => {
		await page.goto(`${url}&file=${encodeURIComponent(path)}`);
		await reads(page, path);
	};
	const line = (n: number) => page.locator(`[data-testid="diff-scroller"] [data-line="${n}"]`);

	// Unchanged lines: a few, then all. The names around the change lead to their code.
	await open('src/lib/deep.ts');
	const gap = page.getByTestId('gap-bar');
	await expect(page.getByTestId('hunk-crumb')).toContainText(['part1']);
	const last = gap.last();
	await expect(last).toContainText('hidden');
	await expect(line(90).first()).toBeVisible();
	await expect(page.locator('[data-pending]')).toHaveCount(0);
	const before = await code(page).count();
	await last.getByRole('button', { name: 'Show 20 lines below the change above' }).tap();
	await expect.poll(() => code(page).count()).toBe(before + 20);
	await fits(page, 'hidden lines');
	await gap.last().getByRole('button', { name: 'Show all' }).tap();
	await expect(line(240)).toHaveCount(1);
	await page.getByTestId('hunk-crumb').filter({ hasText: 'part1' }).tap();
	await expect(page.locator('[data-line="61"][data-here]')).toBeInViewport();

	// Spaces alone: one bar, opened for this visit, or shown by the phone's own choice of what to hide.
	await open('src/fmt.ts');
	await expect(page.getByTestId('quiet-file')).toBeVisible();
	await expect(code(page)).toHaveCount(0);
	await fits(page, 'a quiet file');
	await page.getByTestId('quiet-file').getByRole('button', { name: 'Show changes' }).tap();
	await expect(code(page).first()).toBeVisible();
	await page.reload();
	await expect(page.getByTestId('quiet-file')).toBeVisible();
	await button(page, 'Diff options').tap();
	const options = page.getByRole('dialog', { name: 'Diff options' });
	await expect(options.getByRole('switch')).toHaveCount(5);
	await fits(page, 'the diff options');
	await options.getByRole('switch', { name: 'Hide formatting-only changes' }).tap();
	await options.getByRole('switch', { name: 'Hide whitespace-only changes' }).tap();
	await options.getByRole('button', { name: 'Close' }).tap();
	await expect(page.getByTestId('quiet-file')).toHaveCount(0);
	await expect(code(page).first()).toBeVisible();
	await onComputer(page, () => expect(page.getByRole('region', { name: 'src/fmt.ts' }).getByTestId('quiet-file')).toBeVisible());

	// A lock file is a bar until asked for; so is a file that only moved.
	await open('package-lock.json');
	await expect(code(page)).toHaveCount(0);
	await page.getByTestId('quiet-lock').getByRole('button', { name: 'Show changes' }).tap();
	await expect(code(page).first()).toBeVisible();
	await open('docs/guide.md');
	await expect(page.getByTestId('changes-diff')).toContainText('Renamed from old/guide.md; its contents are unchanged.');
	await button(page, 'Show file').tap();
	await expect(code(page).first()).toBeVisible();

	// Moved code says where it came from, and leads there.
	await open('src/to.ts');
	const note = page.getByTestId('move-note').getByRole('button').first();
	await expect(note).toContainText('Moved from src/from.ts');
	await fits(page, 'moved code');
	await note.tap();
	await reads(page, 'src/from.ts');
});

test('a commit is read on its own with its own marks', async ({ page }) => {
	test.setTimeout(60_000);
	const { url } = await localPr(page, { 'src/to.ts': `/** Two. */\nexport const b = 2;\n\n${price}`, 'src/zed.ts': 'export function zed() {\n  return 26;\n}\n' });
	const commits = page.getByTestId('commits').getByRole('link');
	const header = page.locator('header');
	await page.goto(url);
	await page.getByRole('link', { name: /^Commits/ }).tap();
	await expect(commits).toHaveText([/Say what b is\s*Not read yet/, /Move the price\s*Not read yet/]);
	await fits(page, 'the list of commits');

	// A commit that can't be read says why, and is asked for again.
	await page.route('**/*PrService/GetCommit', (route) => route.abort(), { times: 1 });
	await commits.first().tap();
	await button(page, 'Retry').tap();
	await expect(header).toContainText('Commit 1 of 2');
	const about = page.getByRole('region', { name: 'Commit' });
	await expect(about).toContainText('It was never written down.');
	await expect(about).toContainText(/Parent [0-9a-f]{7} → [0-9a-f]{7}/);
	await about.getByText('Full details').tap();
	await expect(about).toContainText('Committed by');
	await expect(viewed(page)).toHaveText('0 of 2 files viewed');
	await button(page, 'Symbols in zed.ts').tap();
	await expect(file(page, 'src/zed.ts').getByTestId('tree-symbol')).toContainText(['zed']);
	await fits(page, 'a commit');

	// File by file, each as this commit changed it.
	await button(page, 'Start reading').tap();
	await expect(page.getByTestId('changes-diff')).toHaveAttribute('data-path', 'src/to.ts');
	await expect(header).toContainText('File 1 of 2');
	await expect(code(page).filter({ hasText: 'Two.' })).toHaveCount(1);
	await expect(page.locator('[data-testid="diff-scroller"] [data-line-type="change-addition"][data-line]')).toHaveCount(1);
	await button(page, 'Viewed, next file').tap();
	await expect(page.getByTestId('changes-diff')).toHaveAttribute('data-path', 'src/zed.ts');
	await fits(page, "a commit's file");

	// A mark that isn't saved says so, and is taken back.
	await page.route('**/*PrService/SetViewed', (route) => route.abort(), { times: 1 });
	await back(page).tap();
	await button(page, 'Mark folder src as viewed').tap();
	await expect(page.getByRole('alert').first()).toContainText('Viewed not saved');
	await expect(viewed(page)).toHaveText('1 of 2 files viewed');

	// The last file leads to the next commit, whose own files are not viewed though the first has one of them; Back is the list.
	await button(page, 'Continue reading').tap();
	await button(page, 'Viewed, next commit').tap();
	await expect(header).toContainText('Commit 2 of 2');
	await expect(about).toContainText('Move the price');
	await expect(viewed(page)).toHaveText(`0 of ${ORDER.length} files viewed`);
	await expect(button(page, 'Next commit')).toHaveCount(0);
	await back(page).tap();
	await expect(commits).toHaveText([/Say what b is\s*Read/, /Move the price\s*Not read yet/]);

	// The marks are the server's, and the pull request has none of them.
	await commits.first().tap();
	await expect(header).toContainText('Commit 1 of 2');
	await page.reload();
	await expect(viewed(page)).toHaveText('2 of 2 files viewed');
	await button(page, 'Next commit').tap();
	await expect(header).toContainText('Commit 2 of 2');
	await page.goBack();
	await expect(commits).toHaveCount(2);
	await page.goto(url);
	await expect(viewed(page)).toHaveText(`0 of ${ORDER.length + 1} files viewed`);
	await expect(file(page, 'src/to.ts')).toHaveAttribute('data-viewed', 'false');
});
