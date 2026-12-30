// Coming back to files read before: only what changed since shows, and one line says how many files that is. Each test has
// a Local PR of its own, whose branch gets a second commit after the files were read.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

/** Four functions of 60 lines, far enough apart for a hunk each; the ones named are changed. */
const app = (changed: Record<number, string>) =>
	[0, 1, 2, 3]
		.map((f) => [`export function part${f}(): void {`, ...Array.from({ length: 58 }, (_, i) => (i === 28 && changed[f] ? `  log('${changed[f]}');` : `  log(${f * 100 + i});`)), '}', ''].join('\n'))
		.join('');
const text = (changed: Record<number, string> = {}) => Array.from({ length: 80 }, (_, i) => `${changed[i + 1] ?? `line ${i + 1}`}\n`).join('');

type Files = Record<string, string | undefined>;
const base: Files = { 'app.ts': app({}), 'back.txt': text(), 'old.txt': text(), 'same.txt': text(), 'unread.txt': text() };
/** What is read, all but unread.txt. */
const first: Files = {
	'app.ts': app({ 0: 'zero', 2: 'two', 3: 'three' }),
	'back.txt': text({ 10: 'kept', 60: 'taken back' }),
	'old.txt': text({ 10: 'renamed later' }),
	'same.txt': text({ 10: 'stays' }),
	'unread.txt': text({ 10: 'never read' })
};
/** What comes after. */
const second: Files = {
	'app.ts': app({ 0: 'zero', 1: 'one', 2: 'two', 3: 'three' }),
	'back.txt': text({ 10: 'kept' }),
	'old.txt': undefined,
	'new-name.txt': text({ 10: 'renamed later' }),
	'added.txt': 'a new file\n'
};

/** A Local PR with the first change: its Changes tab's address, and what pushes the second. */
async function localPr(page: Page) {
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	const commit = (files: Files, message: string) => {
		for (const [path, body] of Object.entries(files)) {
			if (body === undefined) rmSync(join(dir, path));
			else writeFileSync(join(dir, path), body);
		}
		git('add', '-A');
		git('commit', '-qm', message);
	};
	commit(base, 'The files');
	git('checkout', '-q', '-b', 'feature');
	commit(first, 'First');
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Two commits', body: 'Why.' });
	return {
		pr: { owner: '', repo: '', index: 1, local: { path: dir, mode: '', base: '' } },
		url: `/local/pr?path=${encodeURIComponent(dir)}&n=1&tab=changes`,
		push: () => {
			git('checkout', '-q', 'feature');
			commit(second, 'Second');
			git('checkout', '-q', 'main');
		}
	};
}

const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const line = (page: Page) => page.getByTestId('since-read');
const listed = (page: Page) => page.getByTestId('tree-file').evaluateAll((all) => all.map((e) => (e as HTMLElement).dataset.path).sort());

/** Marks files Viewed on the computer, where the page opened with none read: nothing is said and nothing folds. */
async function readFirst(page: Page, url: string) {
	await onComputer(page, async () => {
		await page.goto(url);
		await expect(page.getByTestId('changes-diff')).toHaveCount(5);
		for (const path of ['app.ts', 'back.txt', 'old.txt', 'same.txt'])
			await Promise.all([page.waitForResponse(/SetViewed/), page.getByRole('checkbox', { name: `Viewed ${path}` }).click()]);
		await expect(page.locator('[data-testid="changes-diff"][data-structured]')).toHaveCount(1);
		await expect(line(page)).toHaveCount(0);
		await expect(page.getByTestId('read-before')).toHaveCount(0);
	});
}

test('a file read before shows only what changed since, on a computer and a phone', async ({ page }) => {
	test.setTimeout(90_000);
	const { pr, url, push } = await localPr(page);
	await readFirst(page, url);
	push();

	/** One file as each layout draws it: its diff, and a line of its code. */
	const drawn = (path: string) => page.locator(`[data-testid="changes-diff"][data-path="${path}"]`);
	const code = (path: string, says: string) => drawn(path).locator('[data-line]').filter({ hasText: says });
	/** What app.ts and the others show, whichever the layout; `open` brings a file on screen. */
	const reads = async (open: (path: string) => Promise<unknown>) => {
		await open('app.ts');
		const bars = drawn('app.ts').getByTestId('read-before');
		await expect(bars).toHaveText([/1 change read before/, /2 changes read before/]);
		await expect(drawn('app.ts').getByTestId('diff-hunk')).toHaveCount(1);
		await expect(code('app.ts', "log('one')")).toHaveCount(1);
		await expect(code('app.ts', "log('zero')")).toHaveCount(0);
		await expect(code('app.ts', "log('two')")).toHaveCount(0);
		// One press opens a run, and the other stays folded.
		await bars.last().getByRole('button', { name: 'Show' }).click();
		await expect(bars).toHaveText([/1 change read before/]);
		await expect(code('app.ts', "log('two')")).toHaveCount(1);
		await expect(code('app.ts', "log('three')")).toHaveCount(1);

		// A change taken back is in no hunk: it is listed.
		await open('back.txt');
		await expect(drawn('back.txt').getByTestId('read-before')).toHaveText(/1 change read before/);
		await expect(drawn('back.txt').getByTestId('taken-back')).toHaveText(/1 line you read here taken back, 1 line put back\s*taken back/);

		// What can't be compared shows whole, and says why; what was never read shows as ever.
		await open('new-name.txt');
		await expect(drawn('new-name.txt').getByTestId('not-compared')).toContainText('The file was renamed since you read it.');
		await expect(code('new-name.txt', 'renamed later')).toHaveCount(1);
		for (const [path, says] of [['unread.txt', 'never read'], ['added.txt', 'a new file']]) {
			await open(path);
			await expect(code(path, says)).toHaveCount(1);
			await expect(drawn(path).getByTestId('read-before')).toHaveCount(0);
			await expect(drawn(path).getByTestId('not-compared')).toHaveCount(0);
		}
	};
	await onComputer(page, async () => {
		await page.goto(url);
		await reads((path) => drawn(path).scrollIntoViewIfNeeded());
	});
	const phone = (path: string) => page.goto(`${url}&file=${path}`);
	await reads(phone);

	// Nothing changed: the file is one bar, until its mark is taken back.
	await phone('same.txt');
	await expect(drawn('same.txt').getByTestId('read-before')).toHaveText(/1 change read before/);
	await expect(drawn('same.txt').getByTestId('diff-hunk')).toHaveCount(0);
	await fits(page, 'a file read before');
	await button(page, 'Diff options').tap();
	const options = page.getByRole('dialog', { name: 'Diff options' });
	await options.getByRole('switch', { name: 'Viewed' }).tap();
	await expect(code('same.txt', 'stays')).toHaveCount(1);
	await expect(drawn('same.txt').getByTestId('read-before')).toHaveCount(0);

	// A symbol in a folded hunk opens it and is marked.
	await page.goto(url);
	await button(page, 'Symbols in app.ts').tap();
	await page.getByTestId('tree-symbol').filter({ hasText: 'part0' }).getByRole('button').tap();
	await expect(code('app.ts', "log('zero')").and(page.locator('[data-here]'))).toBeInViewport();
	await expect(drawn('app.ts').getByTestId('read-before')).toHaveText([/2 changes read before/]);

	// A comment keeps its hunk open.
	const { threads } = await ok(page, 'PrService/GetThreads', { pr });
	await ok(page, 'PrService/SaveDraft', { pr, draft: { path: 'back.txt', side: 'after', line: 10, body: 'Why kept?', headSha: threads.headSha } });
	await phone('back.txt');
	await expect(page.getByTestId('line-comments')).toContainText('Why kept?');
	await expect(drawn('back.txt').getByTestId('read-before')).toHaveCount(0);

	// Marking the file being read folds nothing of it: as long as asking again would take, what is new stays.
	await phone('app.ts');
	await expect(drawn('app.ts').getByTestId('read-before')).toHaveCount(2);
	await button(page, 'Diff options').tap();
	await Promise.all([page.waitForResponse(/SetViewed/), options.getByRole('switch', { name: 'Viewed' }).tap()]);
	await page.waitForTimeout(1500);
	await expect(code('app.ts', "log('one')")).toHaveCount(1);
	await options.getByRole('button', { name: 'Close' }).tap();
	await button(page, 'Show whole function').tap();
	await expect(code('app.ts', 'log(100)')).toHaveCount(1);
	await expect(code('app.ts', "log('one')")).toHaveCount(1);
});

test('the changes say how many files changed since they were read and list only those, on a computer and a phone', async ({ page }) => {
	test.setTimeout(90_000);
	const { url, push } = await localPr(page);
	await readFirst(page, url);
	// Back with nothing new: it says so, and there is nothing to list.
	await page.goto(url);
	await expect(line(page)).toHaveText('No files changed since you read them');
	push();

	const says = '2 files changed since you read them, 1 new file, 1 file can’t be compared with what you read';
	const all = ['added.txt', 'app.ts', 'back.txt', 'new-name.txt', 'same.txt', 'unread.txt'];
	const these = ['added.txt', 'app.ts', 'back.txt', 'new-name.txt'];
	const only = button(page, 'Show only these');
	const lists = async () => {
		await page.goto(url);
		await expect(line(page)).toContainText(says);
		await expect(only).toHaveAttribute('aria-pressed', 'false');
		expect(await listed(page)).toEqual(all);
		await only.click();
		await expect(only).toHaveAttribute('aria-pressed', 'true');
		await expect.poll(() => listed(page)).toEqual(these);
	};
	await lists();
	await fits(page, 'only what changed');
	await onComputer(page, async () => {
		await lists();
		await expect(page.getByTestId('changes-diff')).toHaveCount(these.length);
		// Marked again, a file counts no more, and stays listed until all of them are.
		await page.getByRole('checkbox', { name: 'Viewed app.ts' }).click();
		await expect(line(page)).toContainText('1 file changed since you read it, 1 new file');
		expect(await listed(page)).toEqual(these);
		await only.click();
		await expect.poll(() => listed(page)).toEqual(all);
	});

	// A phone reads on through those files alone.
	await page.goto(url);
	await only.tap();
	await page.getByTestId('tree-file').first().getByRole('button').first().tap();
	await expect(page.locator('header')).toContainText('File 1 of 3');
});
