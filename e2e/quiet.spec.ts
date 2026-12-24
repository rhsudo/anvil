import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

// Quiet changes and moved code: a PR whose src/fmt.ts only changes spacing, and whose totalPrice() moves from
// src/from.ts to src/to.ts.
const TOKEN = 'e2e-quiet-token-8a2f';
let forgejo: Server;
let base = '';

const fmtBefore = 'export function sum(a: number, b: number) {\n  return a+b;\n}\n\nexport const zero = sum(0,0);\n';
const fmtAfter = 'export function sum(a: number, b: number) {\n  return a + b;\n}\n\nexport const zero = sum(0, 0);\n';
const moved =
	`export function totalPrice(items: { price: number; count: number }[], tax: number) {\n  let total = 0; // ${'a long comment that runs past the edge of the diff '.repeat(6)}\n  for (const item of items) {\n    total += item.price * item.count;\n  }\n  return Math.round(total * (1 + tax) * 100) / 100;\n}\n`;
const keepA = 'export const a = 1;\n';
const keepB = 'export const b = 2;\n';
const fromBefore = `${keepA}\n${moved}`;
const toAfter = `${keepB}\n${moved}`;
const movedRows = moved.trimEnd().split('\n');

// One quiet change of each other kind, a file each.
const quoteBefore = "export const q = 'x';\n";
const quoteAfter = 'export const q = "x";\n';
const noteBefore = '// one\nexport const c = 1;\n';
const noteAfter = '// two\nexport const c = 1;\n';
const useBefore = "import { a } from './x';\n\na();\n";
const useAfter = "import { a } from './x';\nimport { b } from './x';\n\na();\n";

const diff = [
	'diff --git a/src/fmt.ts b/src/fmt.ts',
	'index 1111111..2222222 100644',
	'--- a/src/fmt.ts',
	'+++ b/src/fmt.ts',
	'@@ -1,5 +1,5 @@',
	' export function sum(a: number, b: number) {',
	'-  return a+b;',
	'+  return a + b;',
	' }',
	' ',
	'-export const zero = sum(0,0);',
	'+export const zero = sum(0, 0);',
	'diff --git a/src/from.ts b/src/from.ts',
	'index 3333333..4444444 100644',
	'--- a/src/from.ts',
	'+++ b/src/from.ts',
	`@@ -1,${movedRows.length + 2} +1,1 @@`,
	' export const a = 1;',
	'-',
	...movedRows.map((r) => `-${r}`),
	'diff --git a/src/to.ts b/src/to.ts',
	'index 5555555..6666666 100644',
	'--- a/src/to.ts',
	'+++ b/src/to.ts',
	`@@ -1,1 +1,${movedRows.length + 2} @@`,
	' export const b = 2;',
	'+',
	...movedRows.map((r) => `+${r}`),
	'diff --git a/src/quote.ts b/src/quote.ts',
	'--- a/src/quote.ts',
	'+++ b/src/quote.ts',
	'@@ -1,1 +1,1 @@',
	"-export const q = 'x';",
	'+export const q = "x";',
	'diff --git a/src/note.ts b/src/note.ts',
	'--- a/src/note.ts',
	'+++ b/src/note.ts',
	'@@ -1,2 +1,2 @@',
	'-// one',
	'+// two',
	' export const c = 1;',
	'diff --git a/src/use.ts b/src/use.ts',
	'--- a/src/use.ts',
	'+++ b/src/use.ts',
	'@@ -1,3 +1,4 @@',
	" import { a } from './x';",
	"+import { b } from './x';",
	' ',
	' a();',
	''
].join('\n');

/** Each file's text at the head (`head1`) and at the merge base. */
const texts: Record<string, [string, string]> = {
	'src/fmt.ts': [fmtAfter, fmtBefore],
	'src/from.ts': [keepA, fromBefore],
	'src/to.ts': [toAfter, keepB],
	'src/quote.ts': [quoteAfter, quoteBefore],
	'src/note.ts': [noteAfter, noteBefore],
	'src/use.ts': [useAfter, useBefore]
};

// A second PR of many files, the last one only respaced: what the reader has on screen while the rest still load.
const MANY = Array.from({ length: 40 }, (_, i) => `src/many/${String(i).padStart(2, '0')}.ts`);
const LAST = 'src/respaced.ts';
for (const path of MANY) texts[path] = ['export const n = 2;\n', 'export const n = 1;\n'];
texts[LAST] = ['export const sum = 1 + 1;\n', 'export const sum = 1+1;\n'];
const manyDiff = [...MANY, LAST]
	.map((path) => {
		const [after, before] = texts[path];
		return `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1,1 +1,1 @@\n-${before}+${after}`;
	})
	.join('');

const pr = (number = 1) => {
	const repository = { full_name: 'team/quiet', name: 'quiet', owner: { login: 'team' } };
	return {
		number,
		html_url: `${base}/team/quiet/pulls/${number}`,
		title: 'Quiet and moved',
		body: '',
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
		additions: 12,
		deletions: 12,
		merge_base: 'mb',
		base: { ref: 'main', sha: 'mb', repo: repository },
		head: { ref: 'quiet', sha: `head${number}`, repo: repository }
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
		if (path === '/api/v1/repos/team/quiet/pulls/2') return json(pr(2));
		if (path === '/api/v1/repos/team/quiet/pulls/2.diff') return res.end(manyDiff);
		const raw = decodeURIComponent(path).match(/^\/api\/v1\/repos\/team\/quiet\/raw\/(.+)$/);
		if (raw && texts[raw[1]]) return res.end(texts[raw[1]][new URLSearchParams(query).get('ref')?.startsWith('head') ? 0 : 1]);
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [] });
		if (path.includes('/git/commits/')) return json({ author: { login: 'ana' }, committer: { login: 'ana' }, commit: {} });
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
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

test('quiet changes hide behind a bar, w shows them, the choice survives a reload, and a move note jumps', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/quiet/1?tab=changes');
	const fmt = page.getByRole('region', { name: 'src/fmt.ts' });
	const chip = page.getByTestId('quiet-chip').locator('summary');

	// By default whitespace is hidden: the respaced file is one bar, its header says so, and the tree has a word.
	await expect(fmt.getByTestId('quiet-file')).toContainText('Whitespace only');
	await expect(fmt.getByTestId('quiet-label')).toHaveText('Whitespace only');
	await expect(page.locator('[data-testid=tree-file][data-path="src/fmt.ts"]')).toContainText('Spaces');
	await expect(chip).toHaveText(/Quiet · 6 lines/);

	// `w` shows every change; the choice is kept across a reload.
	await page.keyboard.press('w');
	await expect(chip).toHaveText(/Quiet · off/);
	await expect(fmt.getByTestId('quiet-file')).toHaveCount(0);
	await expect(fmt.getByTestId('diff-hunk')).toHaveCount(1);
	await page.reload();
	await expect(page.getByTestId('quiet-chip').locator('summary')).toHaveText(/Quiet · off/);
	await expect(page.getByRole('region', { name: 'src/fmt.ts' }).getByTestId('diff-hunk')).toHaveCount(1);
	await page.keyboard.press('w');
	await expect(page.getByRole('region', { name: 'src/fmt.ts' }).getByTestId('quiet-file')).toBeVisible();

	// The moved function: a note at its new copy names where it came from, and jumps there.
	const note = page.getByRole('region', { name: 'src/to.ts' }).getByTestId('move-note');
	await expect(note).toContainText('Moved from src/from.ts:3');
	await note.getByRole('button').click();
	await expect(page.getByRole('region', { name: 'src/from.ts' }).getByTestId('move-note')).toBeInViewport();
});

test('each quiet option by itself changes the diff, and w works right after a click on a switch', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/quiet/1?tab=changes');
	const chip = page.getByTestId('quiet-chip');
	/** The files the diff shows as one quiet bar. */
	const bars = async (...paths: string[]) => {
		for (const path of ['src/fmt.ts', 'src/quote.ts', 'src/note.ts', 'src/use.ts']) {
			const file = page.getByRole('region', { name: path });
			await expect(file.getByTestId('quiet-file'), path).toHaveCount(paths.includes(path) ? 1 : 0);
			await expect(file.getByTestId('diff-hunk'), path).toHaveCount(paths.includes(path) ? 0 : 1);
		}
	};
	const set = (kind: string) => chip.getByText(`Hide ${kind}-only changes`).click();
	await bars('src/fmt.ts', 'src/quote.ts');
	await chip.locator('summary').click();
	await set('formatting');
	await bars('src/fmt.ts');
	await set('whitespace');
	await bars();
	await set('comment');
	await bars('src/note.ts');
	await set('comment');
	await set('import');
	await bars('src/use.ts');
	// The switch just clicked has the focus: the key still works, both ways.
	await page.keyboard.press('w');
	await bars();
	await page.keyboard.press('w');
	await bars('src/use.ts');
});

test('while a big diff loads, a toggle changes the file on screen without waiting for the others', async ({ page }) => {
	await signIn(page);
	// Each answer takes half a second: two at a time, the 41 files take over 10s in order.
	await page.route('**/*PrService/GetFileParts', async (route) => {
		await new Promise((r) => setTimeout(r, 500));
		await route.continue();
	});
	await page.goto('/pr/team/quiet/2?tab=changes');
	const file = page.getByRole('region', { name: LAST });
	await page.locator(`[data-testid=tree-file][data-path="${LAST}"]`).getByRole('button', { name: 'respaced.ts', exact: true }).click();
	await expect(file).toBeInViewport();
	await expect(file.getByTestId('quiet-file')).toBeVisible({ timeout: 4000 });
	await page.keyboard.press('w');
	await expect(file.getByTestId('quiet-file')).toHaveCount(0, { timeout: 3000 });
	await expect(file.getByTestId('diff-hunk')).toHaveCount(1);
	await page.keyboard.press('w');
	await expect(file.getByTestId('quiet-file')).toBeVisible({ timeout: 3000 });
	// The others were still loading all along, and are not forgotten.
	const waiting = page.getByTestId('diff-scroller').locator('[data-testid=changes-diff]:not([data-structured])');
	expect(await waiting.count()).toBeGreaterThan(10);
	await expect(waiting).toHaveCount(0, { timeout: 25_000 });
});

test('jumping to a symbol in split view scrolls down to it, not sideways', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/quiet/1?tab=changes');
	await page.getByRole('button', { name: 'Split' }).click();
	const tree = page.locator('[data-testid=tree-file][data-path="src/to.ts"]');
	await page.getByTestId('toggle-symbols').click();
	await tree.getByTestId('tree-symbol').filter({ hasText: 'totalPrice' }).getByRole('button').first().click();
	const lefts = () =>
		page.getByRole('region', { name: 'src/to.ts' }).evaluate((section) =>
			[...section.querySelectorAll('diffs-container')].flatMap((c) => [...(c.shadowRoot?.querySelectorAll('[data-code]') ?? [])].map((code) => code.scrollLeft))
		);
	await expect.poll(lefts).not.toHaveLength(0);
	expect(await lefts()).toEqual((await lefts()).map(() => 0));
});
