import { editor, typeIn } from './editor.ts';
import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// Comments and reviews (G10) against a Forgejo that keeps what is posted: a thread from ben on line 3, a comment
// written as a draft from the gutter, kept over a reload, a reply, an approval carrying the draft, and a thread
// resolved in Anvil only. Code threads also show on Summary.
const TOKEN = 'e2e-comments-token-3f7b';
const HEAD = 'headc1';

let forgejo: Server;
let base = '';
type Review = { id: number; state: string; body: string; user: { login: string }; comments_count: number; submitted_at: string; commit_id: string };
let reviews: Review[] = [];
let codeComments: Record<number, unknown[]> = {};
let posts: { body: string; event: string; comments: { path: string; body: string; new_position: number; old_position: number }[] }[] = [];

function reset() {
	posts = [];
	reviews = [{ id: 1, state: 'COMMENT', body: '', user: { login: 'ben' }, comments_count: 1, submitted_at: '2026-12-01T10:00:00Z', commit_id: HEAD }];
	codeComments = {
		1: [
			{
				id: 11,
				pull_request_review_id: 1,
				path: 'src/app.ts',
				position: 3,
				original_position: 0,
				body: 'Why **three**?',
				user: { login: 'ben' },
				created_at: '2026-12-01T10:00:00Z',
				diff_hunk: '@@ -1,3 +1,4 @@\n const a = 1;\n-const b = 2;\n+const b = 3;\n+const c = 4;'
			}
		]
	};
}

const pr = () => {
	const repository = { full_name: 'team/talk', name: 'talk', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/talk/pulls/1`,
		title: 'A PR to talk about',
		body: '',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: '2026-12-01T09:00:00Z',
		updated_at: '2026-12-01T10:00:00Z',
		labels: [],
		requested_reviewers: [],
		comments: 0,
		review_comments: 1,
		additions: 2,
		deletions: 1,
		changed_files: 1,
		base: { ref: 'main', sha: 'basec', repo: repository },
		head: { ref: 'talk', sha: HEAD, repo: repository }
	};
};

const diff = [
	'diff --git a/src/app.ts b/src/app.ts',
	'index 1111111..2222222 100644',
	'--- a/src/app.ts',
	'+++ b/src/app.ts',
	'@@ -1,3 +1,4 @@',
	' const a = 1;',
	'-const b = 2;',
	'+const b = 3;',
	'+const c = 4;',
	' export { a };',
	'@@ -40,2 +41,3 @@',
	' const y = 1;',
	'+const z = 2;',
	' export { y };',
	''
].join('\n');

test.beforeAll(async () => {
	reset();
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? '';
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
		if (path === '/api/v1/repos/team/talk/pulls/1') return json(pr());
		if (path === '/api/v1/repos/team/talk/pulls/1.diff') return res.end(diff);
		if (path === '/api/v1/repos/team/talk/pulls/1/reviews' && req.method === 'POST') {
			let raw = '';
			req.on('data', (c) => (raw += c));
			req.on('end', () => {
				const body = JSON.parse(raw);
				posts.push(body);
				const id = 100 + posts.length;
				const at = `2026-12-01T11:00:${String(posts.length).padStart(2, '0')}Z`;
				reviews.push({ id, state: body.event, body: body.body, user: { login: 'me' }, comments_count: body.comments.length, submitted_at: at, commit_id: HEAD });
				codeComments[id] = body.comments.map((c: { path: string; body: string; new_position: number; old_position: number }, i: number) => ({
					id: id * 10 + i,
					pull_request_review_id: id,
					path: c.path,
					position: c.new_position,
					original_position: c.old_position,
					body: c.body,
					user: { login: 'me' },
					created_at: at,
					diff_hunk: ''
				}));
				json({ id, html_url: `${base}/team/talk/pulls/1#issuecomment-${id}` });
			});
			return;
		}
		if (path === '/api/v1/repos/team/talk/pulls/1/reviews') return json(reviews, reviews.length);
		const listed = /\/pulls\/1\/reviews\/(\d+)\/comments$/.exec(path);
		if (listed) return json(codeComments[Number(listed[1])] ?? []);
		if (/\/(timeline|comments|commits)$/.test(path)) return json([], 0);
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

const changes = (page: Page) => page.goto('/pr/team/talk/1?tab=changes');

test('a draft from the gutter survives a reload, and an approval sends it', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	const diffBox = page.getByTestId('changes-diff');
	// ben's thread sits under new line 3.
	await expect(diffBox.getByTestId('thread')).toContainText('Why three?');

	// The "+" in the gutter of new line 4.
	await diffBox.locator('[data-line="4"]').first().hover();
	await diffBox.locator('[data-utility-button]').first().click();
	await typeIn(page, page, 'Comment', 'Is c needed?');
	await page.getByRole('button', { name: 'Add to review' }).click();
	await expect(diffBox.getByTestId('draft')).toContainText('Is c needed?');
	expect(posts).toHaveLength(0);

	await page.reload();
	await expect(page.getByTestId('changes-diff').getByTestId('draft')).toContainText('Is c needed?');
	await expect(page.getByTestId('review-button')).toHaveText('Review · 1 draft');

	await page.getByTestId('review-button').click();
	await page.getByRole('radio', { name: /Approve/ }).check();
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();
	expect(posts).toHaveLength(1);
	expect(posts[0].event).toBe('APPROVED');
	expect(posts[0].comments).toEqual([{ path: 'src/app.ts', body: 'Is c needed?', new_position: 4, old_position: 0, extra_lines_count: null }]);
	// Posted: a thread of its own now, and no draft left.
	await expect(page.getByTestId('changes-diff').getByTestId('draft')).toHaveCount(0);
	await expect(page.getByTestId('changes-diff').getByTestId('thread')).toHaveCount(2);
});

test('a comment widened to several lines marks them and is sent with its range', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	const diffBox = page.getByTestId('changes-diff');
	const marked = diffBox.locator('[data-line][data-draft-range]');
	const box = page.getByTestId('comment-composer');
	const on = box.getByTestId('composer-lines');
	const [above, below] = ['+ line above', '+ line below'].map((name) => box.getByRole('button', { name }));

	// On the old side: a removed line, and the one above it, which both sides have.
	await diffBox.locator('[data-line-type*="deletion"][data-line="2"]').first().hover();
	await diffBox.locator('[data-utility-button]').first().click();
	await expect(on).toHaveText('On line 2 (old)');
	await expect(marked).toHaveCount(0);
	await above.click();
	await expect(on).toHaveText('On lines 1–2 (old)');
	await expect(marked).toHaveCount(2);
	await expect(above).toBeDisabled();
	await typeIn(page, page, 'Comment', 'Was fine.');
	// On its way, the editor takes no more typing.
	let answer = () => {};
	await page.route('**/*PrService/PostComment', async (route) => {
		await new Promise<void>((go) => (answer = go));
		await route.continue();
	});
	await page.getByRole('button', { name: 'Comment now' }).click();
	await expect(page.getByRole('button', { name: 'Comment now' })).toBeDisabled();
	await editor(page, 'Comment').locator('.monaco-editor').click();
	await page.keyboard.insertText(' And more');
	await page.waitForTimeout(300);
	await expect(editor(page, 'Comment')).not.toContainText('more');
	answer();
	await expect.poll(() => posts.length).toBe(1);
	expect(posts[0].comments).toMatchObject([{ body: 'Lines 1–2: Was fine.', new_position: 0, old_position: 2 }]);
	await expect(marked).toHaveCount(0);

	await diffBox.locator('[data-line-type*="addition"][data-line="3"]').first().hover();
	await diffBox.locator('[data-utility-button]').first().click();
	await expect(on).toHaveText('On line 3');
	await typeIn(page, page, 'Comment', 'These belong together.');
	await below.click();
	await expect(on).toHaveText('On lines 3–4');
	await expect(marked).toHaveCount(2);
	// Line 5 is in the gap between the two hunks.
	await expect(below).toBeDisabled();
	await above.click();
	await expect(marked).toHaveCount(3);
	await expect(editor(page, 'Comment')).toContainText('These belong together.');
	await page.getByRole('button', { name: 'Add to review' }).click();
	await expect(diffBox.locator('[data-spot="after:4"]').getByTestId('draft-range')).toHaveText('Lines 2–4');
	await expect(marked).toHaveCount(3);
	// Edited, it covers one more.
	await diffBox.getByTestId('draft').getByRole('button', { name: 'Edit' }).click();
	await above.click();
	await expect(on).toHaveText('On lines 1–4');
	await page.getByRole('button', { name: 'Save draft' }).click();
	await expect(diffBox.getByTestId('draft-range')).toHaveText('Lines 1–4');

	await page.getByTestId('review-button').click();
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();
	expect(posts[1].comments).toMatchObject([{ path: 'src/app.ts', body: 'Lines 1–4: These belong together.', new_position: 4, old_position: 0 }]);
});

test('text closed with Escape is listed and comes back after a reload; Cancel drops it', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	const diffBox = page.getByTestId('changes-diff');
	await diffBox.locator('[data-line="42"]').first().hover();
	await diffBox.locator('[data-utility-button]').last().click();
	await typeIn(page, page, 'Comment', 'Half a tho');
	// Open, it comes back open, in a file that opens folded too.
	const viewed = page.getByRole('checkbox', { name: 'Viewed src/app.ts' });
	await viewed.click();
	await expect(diffBox).toHaveCount(0);
	await page.reload();
	await expect(editor(page, 'Comment')).toContainText('Half a tho');
	await page.keyboard.press('Escape');
	const left = page.getByTestId('unfinished').getByRole('button', { name: 'Comment on app.ts, line 42' });
	await expect(left).toBeVisible();
	await expect(editor(page, 'Comment')).toHaveCount(0);
	await page.reload();
	await left.click();
	await expect(editor(page, 'Comment')).toContainText('Half a tho');
	await expect(left).toHaveCount(0);
	await page.getByRole('button', { name: 'Cancel' }).click();
	await expect(editor(page, 'Comment')).toHaveCount(0);
	await expect(page.getByTestId('unfinished')).toHaveCount(0);
	expect(await page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith('anvil.unsent.')))).toEqual([]);
	// The tests after it read this file too.
	await viewed.click();
	await expect(viewed).not.toBeChecked();
	await expect.poll(async () => (await (await page.request.post('/api/anvil.v1.PrService/GetPr', { data: { pr: { owner: 'team', repo: 'talk', index: 1 } } })).json()).files[0].viewed ?? false).toBe(false);
});

// Redrawing every hunk of a long file for one comment held a large PR for seconds.
test('opening a comment redraws the code it sits in, not the rest of the file', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	const hunks = page.getByTestId('changes-diff').getByTestId('diff-hunk');
	const line = (hunk: number, n: number) => hunks.nth(hunk).locator(`[data-line="${n}"]`).first();
	await expect(line(0, 4)).toBeVisible();
	await expect(line(1, 42)).toBeVisible();
	await expect(hunks.first().getByTestId('thread')).toBeVisible();
	for (const row of [line(0, 4), line(1, 42)]) await row.evaluate((el) => el.setAttribute('data-first-drawing', ''));

	await line(0, 4).hover();
	await hunks.first().locator('[data-utility-button]').first().click();
	await expect(page.getByRole('textbox', { name: 'Comment' })).toBeFocused();
	await expect(line(0, 4)).not.toHaveAttribute('data-first-drawing');
	await expect(page.locator('[data-pending]')).toHaveCount(0);
	await expect(line(1, 42)).toHaveAttribute('data-first-drawing');
});

test('a reply joins its thread, and a thread resolved in Anvil says so and stays resolved', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	const thread = page.getByTestId('changes-diff').getByTestId('thread');
	await thread.getByRole('button', { name: 'Reply' }).click();
	await typeIn(page, page, 'Reply', 'Three is the count.');
	await page.getByRole('button', { name: 'Reply now' }).click();
	// The composer (an editor inside the thread) shows the words too: wait for it to close on the sent reply.
	await expect(editor(page, 'Reply')).toHaveCount(0);
	await expect(thread).toContainText('Three is the count.');
	await expect.poll(() => posts.length).toBe(1);
	expect(posts[0].comments[0]).toMatchObject({ path: 'src/app.ts', new_position: 3 });
	// Forgejo's API cannot join a conversation: the reply quotes ben's comment.
	expect(posts[0].comments[0].body).toMatch(/^> \*\*@ben\*\* \[wrote\]\(.*#issuecomment-11\):\n> Why \*\*three\*\*\?\n\nThree is the count\.$/);

	await thread.getByRole('button', { name: 'Resolve (local)' }).click();
	await expect(thread.getByTestId('thread-status')).toHaveText('Resolved (local)');
	await page.reload();
	const again = page.getByTestId('changes-diff').getByTestId('thread');
	await expect(again.getByTestId('thread-status')).toHaveText('Resolved (local)');
	expect(posts).toHaveLength(1);
	// Folded; opened, it unresolves.
	await again.getByRole('button', { name: 'Show' }).click();
	await again.getByRole('button', { name: 'Unresolve (local)' }).click();
	await expect(again.getByTestId('thread-status')).toHaveCount(0);
});

test('Summary shows a code thread in the timeline, and opens it in Changes', async ({ page }) => {
	reset();
	await signIn(page);
	await page.goto('/pr/team/talk/1');
	const thread = page.getByRole('list', { name: 'Timeline' }).getByTestId('thread');
	await expect(thread).toContainText('src/app.ts:3');
	await expect(thread).toContainText('Why three?');
	await thread.getByRole('button', { name: 'Open in Changes' }).click();
	await expect(page.getByRole('link', { name: /Changes/ })).toHaveAttribute('aria-current', 'page');
	await expect(page.getByTestId('changes-diff').getByTestId('thread')).toBeVisible();
});

test('a local review opened after a PR shows none of its threads, and keeps drafts it never sends', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	await expect(page.getByTestId('changes-diff').getByTestId('thread')).toContainText('Why three?');

	// A checkout with the same file, reached without a page load: the PR's threads must not follow.
	const dir = scratch('repo-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('commit', '-q', '--allow-empty', '-m', 'base');
	git('checkout', '-qb', 'threads');
	mkdirSync(join(dir, 'src'));
	writeFileSync(join(dir, 'src/app.ts'), 'a\nb\nc\nd\n');
	await page.getByRole('link', { name: 'Local' }).click();
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await page.getByTestId('worktree').filter({ hasText: 'threads' }).click();
	// The Workbench opens first: Changes is a sub-tab away.
	await page.getByRole('link', { name: /^Changes/ }).click();
	const diffBox = page.getByTestId('changes-diff');
	await expect(diffBox.locator('[data-line="3"]').first()).toBeVisible();
	await expect(diffBox.getByTestId('thread')).toHaveCount(0);
	// G14b: a local draft is kept, never sent. The row can redraw under the pointer while drafts load: hover again.
	await expect(async () => {
		await diffBox.locator('[data-line="4"]').first().hover();
		await diffBox.locator('[data-utility-button]').first().click({ timeout: 1000 });
		await expect(editor(page, 'Comment')).toBeVisible({ timeout: 1000 });
	}).toPass();
	await expect(page.getByRole('button', { name: 'Comment now' })).toHaveCount(0);
	await expect(page.getByTestId('review-button')).toHaveCount(0);
	// Later specs add their own checkout.
	await page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Local', exact: true }).click();
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Remove' }).click();
	await expect(page.getByRole('region', { name: basename(dir), exact: true })).toHaveCount(0);
});

test('an AI review of a PR puts a finding under its line, and a review sends the rest in its text', async ({ page }) => {
	reset();
	await signIn(page);
	await page.goto('/pr/team/talk/1?tab=review');
	// No added checkout points at team/talk: pi sees only the diff.
	await expect(page.getByText(/pi sees only the diff/)).toBeVisible();
	await page.getByRole('button', { name: 'Run review' }).click();
	await expect(page.getByTestId('verdict')).toContainText('Issues Found');
	// a.txt is not in this PR: its findings, the whole-file one and the general one are not on a diff line.
	await expect(page.getByTestId('unplaced-finding')).toHaveCount(4);
	await page.getByTestId('finding').filter({ hasText: 'This line reads oddly.' }).click();
	const diffBox = page.getByTestId('changes-diff');
	await expect(diffBox.getByTestId('draft').filter({ hasText: 'This line reads oddly.' })).toContainText('AI review');

	await page.getByTestId('review-button').click();
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();
	expect(posts).toHaveLength(1);
	expect(posts[0].comments).toEqual([{ path: 'src/app.ts', body: 'This line reads oddly.', new_position: 4, old_position: 0, extra_lines_count: null }]);
	expect(posts[0].body).toContain('The repo has no tests.');
});

// comment-editor and inspection-hardening (donor browser checks): ⌘↩ while an input method is composing does not save;
// review-entry-points: Request changes sends that verdict.
test('⌘↩ during input composition keeps the comment open; Request changes sends that verdict', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	const diffBox = page.getByTestId('changes-diff');
	await diffBox.locator('[data-line="4"]').first().hover();
	await diffBox.locator('[data-utility-button]').first().click();
	await typeIn(page, page, 'Comment', '仕様は');
	// The editor's input: Monaco takes the keys there, and leaves an Enter that ends a composition alone.
	const box = editor(page, 'Comment').locator('textarea, .native-edit-context').first();
	await box.dispatchEvent('keydown', { key: 'Enter', code: 'Enter', metaKey: true, isComposing: true, bubbles: true });
	// Nothing to wait for when nothing happens: give a save the time it would take, then look.
	await page.waitForTimeout(500);
	await expect(page.getByTestId('comment-composer')).toBeVisible();
	await expect(diffBox.getByTestId('draft')).toHaveCount(0);
	await page.keyboard.press('ControlOrMeta+Enter');
	await expect(diffBox.getByTestId('draft')).toContainText('仕様は');

	await page.getByTestId('review-button').click();
	await page.getByRole('radio', { name: /Request changes/ }).check();
	await typeIn(page, page, 'Review summary', 'Please split this.');
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();
	expect(posts.at(-1)?.event).toBe('REQUEST_CHANGES');
});

// review-entry-points (donor browser check): a review from a head the PR has moved past is refused and its drafts stay.
test('a review sent from an older head is refused and keeps its drafts', async ({ page }) => {
	reset();
	await signIn(page);
	await changes(page);
	const diffBox = page.getByTestId('changes-diff');
	await diffBox.locator('[data-line="4"]').first().hover();
	await diffBox.locator('[data-utility-button]').first().click();
	await typeIn(page, page, 'Comment', 'Kept?');
	await page.getByRole('button', { name: 'Add to review' }).click();
	await expect(diffBox.getByTestId('draft')).toContainText('Kept?');

	// The page sends the head it showed; here, one the PR has since moved past.
	await page.route('**/api/anvil.v1.PrService/SubmitReview', (route) =>
		route.continue({ postData: JSON.stringify({ ...route.request().postDataJSON(), headSha: 'older0' }) })
	);
	await page.getByTestId('review-button').click();
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByTestId('review-panel').getByRole('alert')).toHaveText('This PR changed since it was loaded. Reload before posting. Your drafts are kept.');
	expect(posts).toHaveLength(0);
	await expect(diffBox.getByTestId('draft')).toContainText('Kept?');

	// Sent from the current head, it goes.
	await page.unroute('**/api/anvil.v1.PrService/SubmitReview');
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();
	expect(posts).toHaveLength(1);
});
