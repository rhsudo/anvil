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
	''
].join('\n');

/** Each file's text at the head (`head1`) and at the merge base. */
const texts: Record<string, [string, string]> = {
	'src/fmt.ts': [fmtAfter, fmtBefore],
	'src/from.ts': [keepA, fromBefore],
	'src/to.ts': [toAfter, keepB]
};

const pr = () => {
	const repository = { full_name: 'team/quiet', name: 'quiet', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/quiet/pulls/1`,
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
		head: { ref: 'quiet', sha: 'head1', repo: repository }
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
	await expect(chip).toHaveText(/Quiet · 4 lines/);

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
