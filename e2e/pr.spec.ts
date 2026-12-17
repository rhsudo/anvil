import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
// The donor's frozen fixture, used as is: `src/gaps.ts` (two hunks, three gaps) and `zz/huge.ts` (3,000 added lines).
import { diffGapFiles, diffGapsAfter } from '../tests/fixtures/diff-gaps';

const TOKEN = 'e2e-pr-token-5c1d';

// A Forgejo with one PR, whose diff is the donor's diff-gaps fixture. The Anvil server calls it, not the browser.
let forgejo: Server;
let base = '';
let head = 'head1';
/** A code thread on src/gaps.ts line 50, served only while the late-threads test runs. */
let thread = false;

// A TypeScript file for code structure: short() is changed near its top, close enough to its end to show whole; a
// change deep in the 40-line Store.save() keeps its context and names its place.
const scopeAfter = [
	"import { a } from './a';",
	'',
	'export function short(): number {',
	'  const n = a;',
	'  return n + 1;',
	...Array.from({ length: 9 }, (_, i) => `  void ${i};`),
	'}',
	'',
	...Array.from({ length: 20 }, (_, i) => `export const c${i} = ${i};`),
	'',
	'export class Store {',
	'  save(): number {',
	...Array.from({ length: 40 }, (_, i) => `    let t${i} = ${i === 20 ? 'a' : i};`),
	'    return 0;',
	'  }',
	'}'
];
/** One-line replacements at these 1-based lines, as hunks with three lines of context. */
const scopeBefore = (line: number) => (line === 5 ? '  return n;' : '    let t20 = 20;');
const scopePatch = () =>
	[5, 60]
		.map((line) => {
			const from = Math.max(1, line - 3);
			const to = Math.min(scopeAfter.length, line + 3);
			const rows = scopeAfter
				.slice(from - 1, to)
				.flatMap((text, i) => (from + i === line ? [`-${scopeBefore(line)}`, `+${text}`] : [` ${text}`]));
			return [`@@ -${from},${to - from + 1} +${from},${to - from + 1} @@`, ...rows].join('\n');
		})
		.join('\n');

const wholeDiff = () =>
	[
		'diff --git a/src/gaps.ts b/src/gaps.ts',
		'index 1111111..2222222 100644',
		'--- a/src/gaps.ts',
		'+++ b/src/gaps.ts',
		diffGapFiles[0].patch,
		'diff --git a/zz/huge.ts b/zz/huge.ts',
		'new file mode 100644',
		'index 0000000..3333333',
		'--- /dev/null',
		'+++ b/zz/huge.ts',
		diffGapFiles[1].patch,
		// A second modified file, below the huge one, so it starts off-screen.
		'diff --git a/src/last.ts b/src/last.ts',
		'index 4444444..5555555 100644',
		'--- a/src/last.ts',
		'+++ b/src/last.ts',
		'@@ -1,2 +1,2 @@',
		' export const a = 1;',
		'-export const b = 2;',
		'+export const b = 3;',
		'diff --git a/src/scope.ts b/src/scope.ts',
		'index 6666666..7777777 100644',
		'--- a/src/scope.ts',
		'+++ b/src/scope.ts',
		scopePatch(),
		''
	].join('\n');

const pr = () => {
	const repository = { full_name: 'team/app', name: 'app', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/app/pulls/1`,
		title: 'Gaps and a huge file',
		body: '',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: new Date(Date.now() - 86_400_000).toISOString(),
		updated_at: new Date(Date.now() - (head === 'head1' ? 3_600_000 : 60_000)).toISOString(),
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 3006,
		deletions: 5,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: 'gaps', sha: head, repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? ''; // forgejo-api always appends '?'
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
		if (path === '/api/v1/repos/issues/search') {
			const p = pr();
			const hits = req.url?.includes('review_requested=true')
				? [{ number: 1, updated_at: p.updated_at, repository: { full_name: 'team/app' } }]
				: [];
			return json(hits, hits.length);
		}
		if (path === '/api/v1/repos/team/app/pulls/1') return json(pr());
		if (path === '/api/v1/repos/team/app/pulls/1.diff') return res.end(wholeDiff());
		if (decodeURIComponent(path) === '/api/v1/repos/team/app/raw/src/gaps.ts') return res.end(diffGapsAfter);
		if (decodeURIComponent(path) === '/api/v1/repos/team/app/raw/src/scope.ts') return res.end(`${scopeAfter.join('\n')}\n`);
		if (thread && path === '/api/v1/repos/team/app/pulls/1/reviews')
			return json([{ id: 1, state: 'COMMENT', body: '', user: { login: 'ben' }, comments_count: 1, submitted_at: '2026-12-01T10:00:00Z', commit_id: head }], 1);
		if (thread && path === '/api/v1/repos/team/app/pulls/1/reviews/1/comments')
			return json([{ id: 11, pull_request_review_id: 1, path: 'src/gaps.ts', position: 50, original_position: 0, body: 'Is this needed?', user: { login: 'ben' }, created_at: '2026-12-01T10:00:00Z' }]);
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

const gapsFile = (page: Page) => page.getByRole('region', { name: 'src/gaps.ts' });

test('a PR opens from the queue, shows its diff with gaps to reveal, and is read once opened', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	const row = page.getByTestId('queue-row');
	await expect(row).toHaveCount(1);
	// Specs share one database, so whether the PR starts unread depends on which ran first: open it to start read.
	await row.getByRole('link', { name: 'Gaps and a huge file' }).click();
	await expect(page).toHaveURL(/\/pr\/team\/app\/1$/);
	await expect(page.getByRole('heading', { name: 'Gaps and a huge file' })).toBeVisible();
	await expect(page.getByTestId('pr-state')).toHaveText('open');
	// The header says when it last changed, in the server's words, with the exact time on hover.
	await expect(page.getByText(/^updated (just now|\d+ [mhdw] ago)$/)).toHaveAttribute('title', /\d/);
	await expect(page.getByRole('link', { name: 'Open in Forgejo ↗' })).toHaveAttribute('href', /\/team\/app\/pulls\/1$/);
	// A PR opens on Summary, as the donor's; the diff is on Changes.
	await expect(page.getByRole('link', { name: 'Summary' })).toHaveAttribute('aria-current', 'page');
	await page.getByRole('link', { name: /^Changes/ }).click();
	await expect(page).toHaveURL(/\/pr\/team\/app\/1\?tab=changes$/);
	// A tab switch keeps the focus on the tab, rather than resetting it to the page.
	await expect(page.getByRole('link', { name: /^Changes/ })).toBeFocused();
	// Find a file narrows the tree and the diffs; nothing matching says so.
	const find = page.getByLabel('Find a file', { exact: true });
	const filesTitle = page.getByRole('complementary', { name: 'Files' }).getByText('Files', { exact: true }).locator('..');
	await expect(filesTitle).toHaveText(/^\s*Files\s*4\s*$/);
	await find.fill('last');
	await expect(filesTitle).toHaveText(/^\s*Files\s*1\/4\s*$/);
	await expect(page.getByTestId('diff-scroller').locator('section')).toHaveCount(1);
	await expect(page.getByRole('tree', { name: 'Changed files' })).not.toContainText('gaps.ts');
	await find.fill('no-such-file');
	await expect(page.getByText('No files match.')).toBeVisible();
	await find.fill('');
	// The files as a tree: folders, then the files in each.
	const treeFiles = page.getByTestId('tree-file');
	await expect(treeFiles).toHaveCount(4);
	expect(await treeFiles.evaluateAll((rows) => rows.map((r) => r.getAttribute('data-path')))).toEqual([
		'src/gaps.ts',
		'src/last.ts',
		'src/scope.ts',
		'zz/huge.ts'
	]);

	// The hunk headers name their new lines, as the core test asserts; the patch alone shows three gaps.
	const ranges = gapsFile(page).getByTestId('hunk-range');
	await expect(ranges).toHaveText(['L47–54', 'L148–154']);
	await expect(gapsFile(page).getByTestId('gap-bar')).toHaveCount(3);
	await expect(gapsFile(page).locator('[data-line]', { hasText: 'export const g50b = 501;' })).toHaveCount(1);

	// ↓ reveals 20 lines below the first hunk, from the file at the PR's head.
	await gapsFile(page).getByRole('button', { name: 'Show 20 lines below the change above' }).first().click();
	await expect(ranges).toHaveText(['L47–74', 'L148–154']);
	// New line 74 is old line 73: the first change added a line.
	await expect(gapsFile(page).locator('[data-line]', { hasText: 'export const g73 = 73;' })).toHaveCount(1);
	await expect(gapsFile(page).getByTestId('gap-bar').nth(1)).toContainText('73 hidden');

	// The 3,000-line added file renders in 200-row slices of one hunk; its patch is all of it, so no gap bar.
	const huge = page.getByRole('region', { name: 'zz/huge.ts' });
	await expect(huge.getByTestId('hunk-range')).toHaveText('L1–3000');
	await expect(huge.getByTestId('gap-bar')).toHaveCount(0);

	// Split layout reaches every modified file and is kept across a reload; an added file has one side, so it stays full width.
	const lastFile = page.getByRole('region', { name: 'src/last.ts' });
	await expect(lastFile.locator('pre[data-diff-type="single"]')).toBeAttached();
	await page.getByRole('button', { name: 'Split' }).click();
	// Every modified file follows the toggle, not only the first. The toggle redraws every slice of every file (the
	// 3,000-line one too), a 50 ms turn at a time: on a 6x slower CPU that took 5–20 s, so CI's runner can pass 5 s.
	const redraw = { timeout: 30_000 };
	await expect(gapsFile(page).locator('pre[data-diff-type="split"]').first()).toBeAttached(redraw);
	await expect(lastFile.locator('pre[data-diff-type="split"]')).toBeAttached(redraw);
	await expect(lastFile.locator('pre[data-diff-type="single"]')).toHaveCount(0);
	await page.reload();
	await expect(page.getByRole('button', { name: 'Split' })).toHaveAttribute('aria-pressed', 'true');
	await expect(gapsFile(page).locator('pre[data-diff-type="split"]').first()).toBeAttached();
	await expect(huge.locator('pre[data-diff-type="single"]').first()).toBeAttached();
	await expect(huge.locator('pre[data-diff-type="split"]')).toHaveCount(0);
	await page.getByRole('button', { name: 'Unified' }).click();

	// Opened, so read. Someone pushes: unread, until it is opened again.
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await expect(row).toHaveCount(1);
	await expect(row.getByTestId('unread')).toHaveCount(0);
	head = 'head2';
	await page.getByRole('button', { name: 'Refresh' }).click();
	await expect(row.getByTestId('unread')).toHaveAttribute('title', 'New commits since your last visit');
	await row.getByRole('link', { name: 'Gaps and a huge file' }).click();
	await expect(page.getByRole('heading', { name: 'Gaps and a huge file' })).toBeVisible();
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await expect(row).toHaveCount(1);
	await expect(row.getByTestId('unread')).toHaveCount(0);
});

/** The file's structure request has answered. They queue two at a time, so on a slow runner this can take a while. */
const structured = (page: Page, path: string) =>
	expect(page.locator(`[data-testid=changes-diff][data-path="${path}"]`)).toHaveAttribute('data-structured', 'true', { timeout: 30_000 });

test('hunks name the code around them; a crumb shows its definition and marks it, and a short one collapses', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/app/1?tab=changes');
	await structured(page, 'src/scope.ts');
	const file = page.getByRole('region', { name: 'src/scope.ts' });
	const hunks = file.getByTestId('diff-hunk');
	await expect(hunks).toHaveCount(2);

	// short() is 13 lines and the change is near its top: it shows whole, and offers to collapse.
	const first = hunks.nth(0);
	await expect(first.getByTestId('hunk-crumbs')).toContainText('short');
	await expect(first.getByTestId('hunk-range')).toHaveText('L2–15');
	await first.getByTestId('collapse-scope').click();
	await expect(first.getByTestId('hunk-range')).toHaveText('L2–8');
	await expect(first.getByTestId('show-definition')).toHaveText('Show whole function');

	// The change deep in save() names class Store › save; its crumb shows the method whole and marks it.
	const second = hunks.nth(1);
	const crumbs = second.getByTestId('hunk-crumb');
	await expect(crumbs).toHaveCount(2);
	await expect(crumbs.nth(0)).toContainText('Store');
	await expect(crumbs.nth(1)).toContainText('save');
	await expect(second.getByTestId('hunk-range')).toHaveText('L57–63');
	await crumbs.nth(1).click();
	await expect(second.getByTestId('hunk-range')).toHaveText('L39–81');
	const marked = file.locator('[data-line][data-here]').first();
	await expect(marked).toBeAttached();

	// Jumping again within the band's 2 s switches to the other copy of its keyframes, so it plays from the start.
	const copy = await marked.getAttribute('data-here');
	const other = copy === 'a' ? 'b' : 'a';
	await crumbs.nth(1).click();
	await expect(marked).toHaveAttribute('data-here', other);
	expect(await marked.evaluate((el) => getComputedStyle(el, '::after').animationName)).toBe(`anvil-here-band-${other}`);
});

test('the tree lists changed symbols to jump to; v marks a file viewed and folds it; a folder marks viewed; both survive a reload', async ({
	page
}) => {
	await signIn(page);
	await page.goto('/pr/team/app/1?tab=changes');
	await structured(page, 'src/scope.ts');
	const scopeFile = page.locator('[data-testid=tree-file][data-path="src/scope.ts"]');
	const symbol = (name: string) => scopeFile.getByTestId('tree-symbol').filter({ hasText: name });
	// Symbols start collapsed: only the files show. Expand all symbols opens them; Collapse closes them again.
	await expect(page.getByTestId('tree-file')).toHaveCount(4);
	await expect(page.getByTestId('tree-symbol')).toHaveCount(0);
	await expect(page.getByTestId('toggle-symbols')).toHaveText('Expand all symbols');
	await page.getByTestId('toggle-symbols').click();
	await expect(symbol('short')).toHaveCount(1);
	await expect(symbol('save')).toHaveCount(1);
	await page.getByTestId('toggle-symbols').click();
	await expect(page.getByTestId('tree-symbol')).toHaveCount(0);
	await page.getByTestId('toggle-symbols').click();
	await expect(symbol('short')).toHaveCount(1);
	// The outline under the file header names the same symbols, and stays in view while the file scrolls.
	const scope = page.getByRole('region', { name: 'src/scope.ts' });
	const outline = scope.getByTestId('outline');
	await expect(outline).toContainText('short');
	await expect(outline).toHaveCSS('position', 'sticky');
	// A long hunk renders in slices of 200 rows; where two meet, neither keeps its padding, so no band splits the hunk.
	const slices = page.getByRole('region', { name: 'zz/huge.ts' }).locator('[data-testid=changes-diff] [style*=contain-intrinsic]');
	await expect(slices.nth(0).locator('[data-code]').first()).toHaveCSS('padding-bottom', '0px');
	await expect(slices.nth(1).locator('[data-code]').first()).toHaveCSS('padding-top', '0px');
	await expect(slices.nth(0).locator('[data-code]').first()).toHaveCSS('scrollbar-width', 'none');
	await expect(slices.last().locator('[data-code]').first()).toHaveCSS('scrollbar-width', 'thin');
	// They scroll sideways as one: a narrow window makes the lines overflow; scrolling one slice moves the next.
	await page.setViewportSize({ width: 700, height: 900 });
	await slices.nth(1).scrollIntoViewIfNeeded();
	const first = slices.nth(0).locator('[data-code]').first();
	const second = slices.nth(1).locator('[data-code]').first();
	await expect.poll(() => second.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
	await first.evaluate((el) => (el.scrollLeft = 120));
	await expect.poll(() => second.evaluate((el) => el.scrollLeft)).toBe(120);
	await page.setViewportSize({ width: 1280, height: 720 });

	// A file with symbols collapses in the tree.
	await scopeFile.getByRole('button', { name: 'Collapse src/scope.ts' }).click();
	await expect(symbol('short')).toHaveCount(0);
	await scopeFile.getByRole('button', { name: 'Expand src/scope.ts' }).click();
	await expect(symbol('short')).toHaveCount(1);

	// A tick that fails puts the fold back: the diff is there again.
	await page.route('**/SetViewed', (route) => route.abort());
	// A click, not check(): the failed tick may undo itself before check() can see the box ticked.
	await scope.getByTestId('file-viewed').click();
	await expect(page.getByRole('alert').filter({ hasText: 'Viewed not saved' })).toBeVisible();
	await expect(scope.getByTestId('changes-diff')).toHaveCount(1);
	await expect(scope.getByTestId('file-viewed')).not.toBeChecked();
	await page.unroute('**/SetViewed');

	// Going to short() and pressing v marks its file viewed: it folds to its header and is struck through in the tree.
	await symbol('short').getByRole('button').click();
	await Promise.all([page.waitForResponse(/SetViewed/), page.keyboard.press('v')]);
	await expect(scopeFile).toHaveAttribute('data-viewed', 'true');
	await expect(scope.getByTestId('changes-diff')).toHaveCount(0);
	await expect(scope.getByTestId('file-viewed')).toBeChecked();

	// Mark folder viewed ticks every file under it, and folds them.
	const zz = page.locator('[data-testid=tree-folder][data-path="zz"]');
	// A reload drops a tick still waiting in the browser's queue, so wait for it to land.
	await Promise.all([
		page.waitForResponse(/SetViewed/),
		zz.getByRole('button', { name: 'Mark folder zz as viewed' }).click()
	]);
	const huge = page.locator('[data-testid=tree-file][data-path="zz/huge.ts"]');
	await expect(huge).toHaveAttribute('data-viewed', 'true');
	await expect(page.getByRole('region', { name: 'zz/huge.ts' }).getByTestId('changes-diff')).toHaveCount(0);

	// Both stay viewed, and folded, across a reload.
	await page.reload();
	await expect(huge).toHaveAttribute('data-viewed', 'true');
	await expect(scopeFile).toHaveAttribute('data-viewed', 'true');
	await expect(scope.getByTestId('changes-diff')).toHaveCount(0);

	// Unticking opens the diff again. Both are unticked, so the database the specs share starts clean.
	await scope.getByTestId('file-viewed').uncheck();
	await expect(scope.getByTestId('changes-diff')).toHaveCount(1);
	await zz.getByRole('button', { name: 'Mark folder zz as unviewed' }).click();
	await expect(huge).toHaveAttribute('data-viewed', 'false');
});

// comment-editor / inspection hardening (donor browser checks): a gap read that fails says so, and a second click reads it.
test('a gap read that fails says so, and clicking again reveals the lines', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/app/1?tab=changes');
	const ranges = gapsFile(page).getByTestId('hunk-range');
	await expect(ranges).toHaveText(['L47–54', 'L148–154']);
	await page.route('**/api/anvil.v1.PrService/GetFileParts', (route) =>
		route.fulfill({ status: 503, json: { code: 'unavailable', message: 'Forgejo did not answer' } })
	);
	const below = gapsFile(page).getByRole('button', { name: 'Show 20 lines below the change above' }).first();
	await below.click();
	await expect(gapsFile(page).getByRole('alert')).toContainText('Forgejo did not answer');
	await page.unroute('**/api/anvil.v1.PrService/GetFileParts');
	await below.click();
	await expect(gapsFile(page).getByRole('alert')).toHaveCount(0);
	await expect(ranges.first()).not.toHaveText('L47–54');
	await expect(gapsFile(page).locator('[data-line]', { hasText: 'export const g73 = 73;' })).toHaveCount(1);
});

// inspection-scroll (donor browser check): threads that arrive after the reader has scrolled do not move what they read.
test('a thread that loads late above the reader does not move what they are reading', async ({ page }) => {
	thread = true;
	try {
		await signIn(page);
		// The threads' answer waits until the reader has scrolled.
		let release = () => {};
		const held = new Promise<void>((r) => (release = r));
		await page.route('**/api/anvil.v1.PrService/GetThreads', async (route) => {
			await held;
			await route.continue();
		});
		await page.goto('/pr/team/app/1?tab=changes');
		await expect(gapsFile(page).getByTestId('hunk-range')).toHaveText(['L47–54', 'L148–154']);
		// Every slice drawn first: a slice still drawing settles to its real height, a few pixels off its estimate, and
		// one between the reader and src/last.ts would move it with no thread involved (1 run in 20).
		await expect(page.getByTestId('diff-scroller').locator('[data-pending]')).toHaveCount(0, { timeout: 30_000 });
		const last = page.getByRole('region', { name: 'src/last.ts' });
		await last.scrollIntoViewIfNeeded();
		await expect(last).toBeInViewport();
		const before = (await last.boundingBox())?.y;
		release();
		await expect(gapsFile(page).getByTestId('thread')).toContainText('Is this needed?');
		await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
		const after = (await last.boundingBox())?.y;
		expect(Math.abs((after ?? 0) - (before ?? 0)), `src/last.ts moved from ${before} to ${after}`).toBeLessThanOrEqual(2);
	} finally {
		thread = false;
	}
});
