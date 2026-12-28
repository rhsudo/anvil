// Commenting on a phone, in WebKit, against a Forgejo that keeps what is posted: a tap on a line, threads, and a review
// that is sent, or refused because the pull request moved on.
import { devices, type Locator, type Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { expect, test } from './anvil.ts';
import { fits, ok } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const TOKEN = 'e2e-phone-comments-token-19ab';
let forgejo: Server;
let base = '';
/** The second head drops `const c`, so its diff has a line fewer. */
let head = 'headq1';
let state = 'open';
type Posted = { path: string; body: string; new_position: number; old_position: number };
let posts: { body: string; event: string; comments: Posted[] }[] = [];
let given: Record<number, unknown[]> = {};

const who = (login: string) => ({ login });
const said = (id: number, review: number, by: string, position: number, body: string, diff_hunk: string) => ({ id, pull_request_review_id: review, path: 'src/app.ts', position, original_position: 0, body, user: who(by), created_at: '2026-12-01T10:00:00Z', diff_hunk });
function reset() {
	head = 'headq1';
	state = 'open';
	posts = [];
	given = {
		1: [
			said(11, 1, 'ben', 2, 'Why **three**?', '@@ -1,3 +1,4 @@\n const a = 1;\n-const b = 2;\n+const b = 3;'),
			// Its line is not in the diff.
			said(12, 1, 'ben', 90, 'This was odd.', '@@ -88,2 +88,3 @@\n const old = 1;\n+const gone = 2;')
		]
	};
}
const review = (id: number, by: string, state: string, body: string) => ({ id, state, body, user: who(by), comments_count: given[id]?.length ?? 0, submitted_at: `2026-12-01T10:00:${String(id % 60).padStart(2, '0')}Z`, commit_id: head });
const diff = () =>
	['diff --git a/src/app.ts b/src/app.ts', 'index 1111111..2222222 100644', '--- a/src/app.ts', '+++ b/src/app.ts', `@@ -1,3 +1,${head === 'headq1' ? 4 : 3} @@`, ' const a = 1;', '-const b = 2;', '+const b = 3;', ...(head === 'headq1' ? ['+const c = 4;'] : []), ' export { a };', ''].join('\n');
const pr = () => {
	const repository = { full_name: 'team/note', name: 'note', owner: who('team') };
	return {
		number: 1, html_url: `${base}/team/note/pulls/1`, title: 'A PR to note', body: '', user: who('ana'), state, merged: false, draft: false, mergeable: true,
		created_at: '2026-12-01T09:00:00Z', updated_at: '2026-12-01T10:00:00Z', labels: [], requested_reviewers: [], comments: 0, review_comments: 2, additions: 2, deletions: 1, changed_files: 1,
		base: { ref: 'main', sha: 'baseq', repo: repository }, head: { ref: 'note', sha: head, repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer(async (req, res) => {
		const [path, query = ''] = (req.url ?? '').split('?');
		const json = (body: unknown, status = 200) => {
			res.statusCode = status;
			res.setHeader('content-type', 'application/json');
			if (Array.isArray(body)) res.setHeader('x-total-count', String(body.length));
			res.end(JSON.stringify(body));
		};
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (req.headers.authorization !== `token ${TOKEN}`) return json({ message: 'user does not exist' }, 401);
		const one = '/api/v1/repos/team/note/pulls/1';
		if (path === '/api/v1/user') return json(who('me'));
		if (path === one) return json(pr());
		if (path === `${one}.diff`) return res.end(diff());
		if (path.includes('/raw/')) return res.end(query.includes('baseq') ? 'const a = 1;\nconst b = 2;\nexport { a };\n' : `const a = 1;\nconst b = 3;\n${head === 'headq1' ? 'const c = 4;\n' : ''}export { a };\n`);
		if (path === `${one}/reviews` && req.method === 'POST') {
			let raw = '';
			for await (const c of req) raw += c;
			const body = JSON.parse(raw) as (typeof posts)[number];
			posts.push(body);
			const id = 100 + posts.length;
			given[id] = body.comments.map((c, i) => said(id * 10 + i, id, 'me', c.new_position, c.body, ''));
			return json({ id, html_url: `${base}/team/note/pulls/1#issuecomment-${id}` });
		}
		if (path === `${one}/reviews`) return json([review(1, 'ben', 'COMMENT', ''), ...posts.map((p, i) => review(101 + i, 'me', p.event, p.body))]);
		const listed = /\/pulls\/1\/reviews\/(\d+)\/comments$/.exec(path);
		if (listed) return json(given[Number(listed[1])] ?? []);
		if (/\/(timeline|comments|commits|search)$/.test(path)) return json([]);
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

/** The pull request's page, on `at` of it. */
async function open(page: Page, at: string) {
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
	// The drafts the test before left.
	const ref = { owner: 'team', repo: 'note', index: 1 };
	await page.goto('/queue');
	// Refused until the queue has been read once after signing in.
	await expect(async () => {
		const { threads } = await ok(page, 'PrService/GetThreads', { pr: ref });
		for (const d of threads.drafts ?? []) await ok(page, 'PrService/DeleteDraft', { pr: ref, id: d.id });
	}).toPass();
	await page.goto(`/pr/team/note/1${at}`);
}
const FILE = `?tab=changes&file=${encodeURIComponent('src/app.ts')}`;
const button = (on: Page | Locator, name: string | RegExp) => on.getByRole('button', { name, exact: true });
const line = (page: Page, text: string) => page.locator('[data-testid="diff-scroller"] [data-line]').filter({ hasText: text });
const sheet = (page: Page, name: string | RegExp) => page.getByRole('dialog', { name });
const under = (page: Page, spot: string) => page.locator(`[data-testid="line-comments"][data-spot="${spot}"]`);
const unsent = (page: Page) => page.getByTestId('unsent');
/** Writes in the sheet that is open. */
async function write(on: Locator, label: string, text: string, press: string) {
	await on.getByRole('textbox', { name: label }).fill(text);
	await button(on, press).tap();
	await expect(on).toBeHidden();
}

test('a tap on a line adds a private comment that can be edited and deleted', async ({ page }) => {
	reset();
	await open(page, FILE);
	await expect(under(page, 'after:2')).toContainText('Why three?');
	const drawn = line(page, 'const c = 4;');
	await drawn.evaluate((el) => el.setAttribute('data-first-drawing', ''));
	await drawn.tap();
	const on3 = sheet(page, 'Comment on line 3');
	await expect(on3.getByTestId('quoted')).toHaveText('const c = 4;');
	await expect(button(on3, 'Add to review')).toBeDisabled();
	await fits(page, 'the comment sheet');
	// The code behind the sheet is not drawn again for it.
	await expect(drawn).toHaveAttribute('data-first-drawing');
	await write(on3, 'Comment', 'Is c needed?', 'Add to review');
	await expect(under(page, 'after:3')).toContainText('not sent yet');
	await expect(under(page, 'after:3')).toContainText('Is c needed?');
	await fits(page, 'a comment under its line');

	// The server has it, and the forge doesn't.
	await page.reload();
	await expect(under(page, 'after:3')).toContainText('Is c needed?');
	expect(posts).toHaveLength(0);
	await button(unsent(page), 'Edit').tap();
	await expect(sheet(page, 'Edit comment').getByRole('textbox')).toHaveValue('Is c needed?');
	await write(sheet(page, 'Edit comment'), 'Comment', 'Is c needed here?', 'Save');
	await expect(unsent(page)).toContainText('Is c needed here?');
	// A delete that fails says so.
	await page.route('**/*PrService/DeleteDraft', (route) => route.abort(), { times: 1 });
	await button(unsent(page), 'Delete').tap();
	await expect(unsent(page).getByRole('alert')).toBeVisible();
	await button(unsent(page), 'Delete').tap();
	await expect(unsent(page)).toHaveCount(0);

	// A removed line is the old file's; "Comment now" posts one alone.
	await line(page, 'const b = 2;').tap();
	await write(sheet(page, 'Comment on line 2 (old)'), 'Comment', 'Two was fine.', 'Comment now');
	await expect.poll(() => posts.length).toBe(1);
	expect(posts[0]).toMatchObject({ event: 'COMMENT', comments: [{ path: 'src/app.ts', body: 'Two was fine.', new_position: 0, old_position: 2 }] });
	await expect(unsent(page)).toHaveCount(0);
});

test('a line outside the diff says it takes no comment', async ({ page }) => {
	reset();
	await open(page, FILE);
	// As the server answers when none of the file's lines is in the diff any more.
	await page.route('**/*PrService/GetThreads', async (route) => {
		const answer = await route.fetch();
		const body = await answer.json();
		await route.fulfill({ response: answer, json: { threads: { ...body.threads, lines: {} } } });
	});
	await page.reload();
	await line(page, 'const c = 4;').tap();
	const on3 = sheet(page, 'Comment on line 3');
	await expect(on3.getByRole('status')).toContainText('This line takes no comment');
	await expect(on3.getByRole('textbox')).toHaveCount(0);
	await button(on3, 'Close').tap();
	await expect(on3).toBeHidden();
});

test('finishing sends the comments with a verdict, and a refused review keeps them', async ({ page }) => {
	reset();
	await open(page, FILE);
	const add = async (code: string, n: number, text: string) => {
		await line(page, code).tap();
		await write(sheet(page, `Comment on line ${n}`), 'Comment', text, 'Add to review');
		await expect(unsent(page).filter({ hasText: text })).toBeVisible();
	};
	await add('export { a };', 4, 'Is c exported?');

	// The pull request moved on: the review is refused, with the reason, and all of it is still there.
	head = 'headq2';
	await button(page, 'Viewed, finish review…').tap();
	const finish = sheet(page, 'Finish review');
	await finish.getByRole('textbox', { name: 'Review summary' }).fill('Please look again.');
	await finish.getByRole('radio', { name: /^Request changes/ }).tap();
	await button(finish, 'Submit review').tap();
	await expect(finish.getByRole('alert')).toHaveText('This PR changed since it was loaded. Reload before posting. Your drafts are kept.');
	expect(posts).toHaveLength(0);
	await expect(finish.getByRole('textbox', { name: 'Review summary' })).toHaveValue('Please look again.');
	await fits(page, 'a refused review');

	// Loaded again, the diff is the new one. The comment's line is not in it: it is listed apart, and goes in the review's text.
	await button(finish, 'Load the pull request again').tap();
	await expect(finish).toBeHidden();
	await expect(line(page, 'const c = 4;')).toHaveCount(0);
	await expect(unsent(page)).toHaveCount(0);
	await add('const b = 3;', 2, 'And three?');
	await page.getByTestId('open-file').tap();
	await button(page, 'Comments not on this diff (2)').tap();
	const away = page.getByTestId('outdated-threads').getByTestId('unsent');
	await expect(away).toHaveCount(1);
	await expect(away).toContainText('Goes into the review’s text');
	await expect(away).toContainText('src/app.ts:4');
	await expect(away).toContainText('Is c exported?');
	await button(page, 'Finish review…').tap();
	await expect(finish).toContainText('Sends 2 drafts. One goes into the review’s text');
	await expect(finish.getByRole('textbox', { name: 'Review summary' })).toHaveValue('Please look again.');
	await expect(finish.getByRole('radio', { name: /^Request changes/ })).toHaveAttribute('aria-checked', 'true');
	await button(finish, 'Submit review').tap();
	await expect(page.getByTestId('files')).toContainText('Review posted. 1 comment not on the diff went into its text.');
	expect(posts).toHaveLength(1);
	expect(posts[0].event).toBe('REQUEST_CHANGES');
	expect(posts[0].comments).toMatchObject([{ path: 'src/app.ts', body: 'And three?', new_position: 2 }]);
	expect(posts[0].body).toMatch(/^Please look again\.[^]*src\/app\.ts:4\*\* — Is c exported\?/);
	await expect(page.getByTestId('viewed-count')).not.toContainText('unsent');
});

test('a review of a pull request closed meanwhile is refused, and loading it again says it is closed', async ({ page }) => {
	reset();
	await open(page, '?tab=changes');
	await button(page, 'Finish review…').tap();
	const finish = sheet(page, 'Finish review');
	state = 'closed';
	await finish.getByRole('radio', { name: /^Approve/ }).tap();
	await button(finish, 'Submit review').tap();
	await expect(finish.getByRole('alert')).toHaveText('This PR is no longer open for review.');
	await button(finish, 'Load the pull request again').tap();
	await expect(finish).toBeHidden();
	await expect(page.locator('header')).toContainText('closed');
	await expect(button(page, 'Finish review…')).toHaveCount(0);
	expect(posts).toHaveLength(0);
});

test('threads are answered and resolved, and those off the diff are listed', async ({ page }) => {
	reset();
	await open(page, '');
	// In Summary, a thread opens at its line.
	const talk = page.getByRole('list', { name: 'Timeline' }).getByRole('listitem').filter({ hasText: 'src/app.ts:2' });
	await expect(talk).toContainText('Why three?');
	await fits(page, 'a thread in Summary');
	await button(talk, 'Reply').tap();
	await write(sheet(page, 'Reply'), 'Reply', 'Three is the count.', 'Add to review');
	await expect(talk.getByTestId('unsent')).toContainText('Three is the count.');
	await button(talk, 'Open in Changes').tap();
	const thread = under(page, 'after:2');
	await expect(thread).toBeInViewport();
	await expect(page.locator('[data-line="2"][data-here]').first()).toBeInViewport();

	// The same thread and answer, under the line: sent alone, then resolved.
	await button(thread.getByTestId('unsent'), 'Delete').tap();
	await expect(thread.getByTestId('unsent')).toHaveCount(0);
	await button(thread, 'Reply').tap();
	await write(sheet(page, 'Reply'), 'Reply', 'It is the count.', 'Reply now');
	await expect(thread).toContainText('It is the count.');
	expect(posts[0].comments[0]).toMatchObject({ path: 'src/app.ts', new_position: 2 });
	await button(thread, 'Resolve (local)').tap();
	await expect(thread).toContainText('Resolved (local)');
	await expect(button(thread, 'Reply')).toHaveCount(0);
	await page.reload();
	await expect(thread).toContainText('Resolved (local)');
	await button(thread, 'Show 2 comments').tap();
	await button(thread, 'Unresolve (local)').tap();
	await expect(thread).not.toContainText('Resolved (local)');

	// The one whose line left the diff is in a list of its own, and takes an answer too.
	await page.getByTestId('open-file').tap();
	await button(page, 'Comments not on this diff (1)').tap();
	const away = page.getByTestId('outdated-threads');
	await expect(away).toContainText('src/app.ts:90');
	await fits(page, 'the threads off the diff');
	await button(away, 'Reply').tap();
	await write(sheet(page, 'Reply'), 'Reply', 'Gone now.', 'Reply now');
	await expect.poll(() => posts.length).toBe(2);
	expect(posts[1].comments[0]).toMatchObject({ path: 'src/app.ts', new_position: 90 });
	await button(away, 'Resolve (local)').tap();
	await expect(away).toContainText('Resolved (local)');
});
