// Commenting on a phone, in WebKit, against a Forgejo that keeps what is posted: a tap on a line, threads, and a review
// that is sent, or refused because the pull request moved on. What is typed stays on the phone, and what is added shows on a
// computer too.
import { devices, type Locator, type Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { PASSWORD, expect, test } from './anvil.ts';
import { typeIn } from './editor.ts';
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

const REF = { owner: 'team', repo: 'note', index: 1 };
/** The pull request's page, on `at` of it. */
async function open(page: Page, at: string) {
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
	// The drafts, the marks and the resolved threads the test before left.
	await page.goto('/queue');
	// Refused until the queue has been read once after signing in.
	await expect(async () => {
		const { threads } = await ok(page, 'PrService/GetThreads', { pr: REF });
		for (const d of threads.drafts ?? []) await ok(page, 'PrService/DeleteDraft', { pr: REF, id: d.id });
		for (const t of threads.threads ?? []) if (t.localResolved) await ok(page, 'PrService/SetThreadResolved', { pr: REF, threadId: t.id, resolved: false });
		await ok(page, 'PrService/SetViewed', { pr: REF, paths: ['src/app.ts'], viewed: false });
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

/** The reader comes back to the page: it shows again. */
const comeBack = (page: Page) => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
/** Closes a sheet, and waits until it is gone. */
async function shut(on: Locator) {
	await button(on, 'Close').tap();
	await expect(on).toBeHidden();
}
const text = (on: Locator) => on.getByRole('textbox');

test('a mark and a comment made on the desktop show when the phone comes back', async ({ page, browser, baseURL }) => {
	reset();
	await open(page, FILE);
	await line(page, 'const c = 4;').tap();
	const mine = sheet(page, 'Comment on line 3');
	await text(mine).fill('Half a tho');

	const computer = await browser.newContext({ baseURL, viewport: { width: 1280, height: 720 }, isMobile: false, hasTouch: false });
	const desk = await computer.newPage();
	await desk.goto('/pr/team/note/1?tab=changes');
	const code = desk.getByTestId('changes-diff');
	const viewed = desk.getByRole('checkbox', { name: 'Viewed src/app.ts' });
	await code.locator('[data-line="4"]').first().hover();
	await code.locator('[data-utility-button]').first().click();
	await typeIn(desk, desk, 'Comment', 'Is a exported?');
	await desk.getByRole('button', { name: 'Add to review' }).click();
	await expect(code.getByTestId('draft')).toContainText('Is a exported?');
	await viewed.click();
	await expect(code).toHaveCount(0);

	// Until the reader comes back, the phone's page is as it was. Then it has both, and the text being typed is as it was.
	await expect(unsent(page)).toHaveCount(0);
	await comeBack(page);
	await expect(under(page, 'after:4')).toContainText('Is a exported?');
	await expect(text(mine)).toHaveValue('Half a tho');
	await button(mine, 'Discard').tap();
	await expect(line(page, 'const c = 4;')).toBeVisible();
	await page.getByTestId('open-file').tap();
	const row = page.getByTestId('tree-file');
	await expect(row).toHaveAttribute('data-viewed', 'true');

	// And the other way. A file being read there takes its mark, and stays open.
	await button(page, 'Mark folder src as unviewed').tap();
	await expect(row).toHaveAttribute('data-viewed', 'false');
	await desk.reload();
	await expect(viewed).not.toBeChecked();
	await expect(code.locator('[data-line="4"]').first()).toBeVisible();
	await button(page, 'Mark folder src as viewed').tap();
	await expect(row).toHaveAttribute('data-viewed', 'true');
	await expect.poll(async () => (await ok(page, 'PrService/GetPr', { pr: REF })).files[0].viewed).toBe(true);
	await desk.evaluate(() => window.dispatchEvent(new Event('focus')));
	await expect(viewed).toBeChecked();
	await expect(code.locator('[data-line="4"]').first()).toBeVisible();
	await computer.close();
});

test('typed text survives leaving, a reload, a lost connection and signing in', async ({ page, context }) => {
	test.setTimeout(90_000);
	reset();
	await open(page, FILE);
	// A comment on two lines, closed; the review's own text; and an answer, open.
	await line(page, 'const c = 4;').tap();
	await button(sheet(page, 'Comment on line 3'), '+ line above').tap();
	const comment = sheet(page, 'Comment on lines 2–3');
	await expect(comment.getByTestId('quoted')).toHaveText('const b = 3;\nconst c = 4;');
	await expect(page.locator('[data-line][data-draft-range]')).toHaveCount(2);
	await text(comment).fill('Both of the');
	await fits(page, 'a comment on two lines');
	await shut(comment);
	await page.getByTestId('open-file').tap();
	const finish = sheet(page, 'Finish review');
	await button(page, 'Finish review…').tap();
	await text(finish).fill('All in all,');
	await shut(finish);
	await button(page, 'Comments not on this diff (1)').tap();
	await button(page.getByTestId('outdated-threads'), 'Reply').tap();
	const reply = sheet(page, 'Reply');
	await text(reply).fill('Odd, but');

	const left = page.getByTestId('unfinished');
	/** The answer is open as it was left, and the other two are where they were. */
	async function there() {
		await expect(text(reply)).toHaveValue('Odd, but');
		await shut(reply);
		await expect(left).toHaveCount(2);
		await left.filter({ hasText: 'Comment on app.ts, lines 2–3' }).tap();
		await expect(text(comment)).toHaveValue('Both of the');
		await shut(comment);
		await button(page, 'Finish review…').tap();
		await expect(text(finish)).toHaveValue('All in all,');
		await shut(finish);
		await left.filter({ hasText: 'Reply on app.ts, line 90' }).tap();
		await expect(text(reply)).toHaveValue('Odd, but');
	}
	await page.goto('/queue');
	await page.goto('/pr/team/note/1?tab=changes');
	await there();
	await page.reload();
	await there();
	await context.setOffline(true);
	await button(reply, 'Add to review').tap();
	await expect(reply.getByRole('alert')).toBeVisible();
	await context.setOffline(false);
	await there();
	await page.reload();
	await there();
	await ok(page, 'AccessService/SignOutEverywhere', {});
	await comeBack(page);
	await expect(page).toHaveURL(/\/sign-in\?to=/, { timeout: 30_000 });
	await page.getByLabel('Password').fill(PASSWORD);
	await button(page, 'Sign in').tap();
	await there();

	// Discarded, added and sent, each is gone for good.
	await fits(page, 'an answer being written');
	await button(reply, 'Discard').tap();
	await expect(left).toHaveCount(1);
	await fits(page, 'an unfinished comment in the list');
	await left.tap();
	await text(comment).fill('Both of these.');
	await button(comment, 'Add to review').tap();
	await expect(left).toHaveCount(0);
	await button(page, 'Finish review…').tap();
	await button(finish, 'Submit review').tap();
	await expect.poll(() => posts.length).toBe(1);
	expect(posts[0]).toMatchObject({ body: 'All in all,', comments: [{ body: 'Lines 2–3: Both of these.', new_position: 3 }] });
	await expect(finish).toBeHidden();
	expect(await page.evaluate(() => Object.keys(localStorage).filter((k) => k.startsWith('anvil.unsent.')))).toEqual([]);
	await page.reload();
	await expect(page.getByTestId('file-list')).toBeVisible();
	await expect(left).toHaveCount(0);
	await expect(page.getByRole('dialog')).toHaveCount(0);
});

test('a comment changed or deleted elsewhere while it is edited keeps the text typed here', async ({ page }) => {
	reset();
	await open(page, FILE);
	await line(page, 'const c = 4;').tap();
	await write(sheet(page, 'Comment on line 3'), 'Comment', 'First', 'Add to review');
	const { id } = (await ok(page, 'PrService/GetThreads', { pr: REF })).threads.drafts[0];
	const editing = sheet(page, 'Edit comment');
	await button(unsent(page), 'Edit').tap();
	await text(editing).fill('Mine');
	await ok(page, 'PrService/SaveDraft', { pr: REF, draft: { id, path: 'src/app.ts', side: 'after', line: 3, body: 'Theirs' } });
	await comeBack(page);
	await expect(editing.getByTestId('elsewhere')).toContainText('Theirs');
	await expect(text(editing)).toHaveValue('Mine');
	await fits(page, 'a comment changed elsewhere');
	await button(editing, 'Save').tap();
	await expect(unsent(page)).toContainText('Mine');

	await button(unsent(page), 'Edit').tap();
	await text(editing).fill('Mine again');
	await ok(page, 'PrService/DeleteDraft', { pr: REF, id });
	await comeBack(page);
	const again = sheet(page, 'Comment on line 3');
	await expect(again.getByRole('status')).toContainText('sent or deleted');
	await expect(text(again)).toHaveValue('Mine again');
	await button(again, 'Add to review').tap();
	await expect(unsent(page)).toContainText('Mine again');
});

test('a push while a comment is typed: the page shows the new code, and the comment keeps its text and its own commit', async ({ page }) => {
	reset();
	await open(page, FILE);
	await line(page, 'const c = 4;').tap();
	const on3 = sheet(page, 'Comment on line 3');
	await text(on3).fill('Is c needed?');
	head = 'headq2';
	await comeBack(page);
	await expect(line(page, 'const c = 4;')).toHaveCount(0);
	await expect(text(on3)).toHaveValue('Is c needed?');
	// Line 3 is other code now: it takes no more lines there, and goes in the review's text.
	await expect(button(on3, '+ line above')).toBeDisabled();
	await button(on3, 'Add to review').tap();
	await expect(unsent(page)).toContainText('Goes into the review’s text');
	await expect(unsent(page)).toContainText('Is c needed?');
});

test('a text on its way takes no more typing, and one that is refused does again', async ({ page }) => {
	reset();
	await open(page, FILE);
	let answer = () => {};
	const held = (method: string, end: 'continue' | 'abort') =>
		page.route(`**/*PrService/${method}`, async (route) => {
			await new Promise<void>((go) => (answer = go));
			await route[end]();
		}, { times: 1 });
	await line(page, 'const c = 4;').tap();
	const on3 = sheet(page, 'Comment on line 3');
	await text(on3).fill('Is c needed?');
	await held('SaveDraft', 'abort');
	await button(on3, 'Add to review').tap();
	await expect(text(on3)).toBeDisabled();
	await expect(button(on3, '+ line above')).toBeDisabled();
	answer();
	await expect(on3.getByRole('alert')).toBeVisible();
	await expect(text(on3)).toBeEnabled();
	await write(on3, 'Comment', 'Is c needed here?', 'Add to review');
	await expect(unsent(page)).toContainText('Is c needed here?');

	await button(page, 'Viewed, finish review…').tap();
	const finish = sheet(page, 'Finish review');
	await text(finish).fill('All in all, fine.');
	await held('SubmitReview', 'continue');
	await button(finish, 'Submit review').tap();
	await expect(text(finish)).toBeDisabled();
	answer();
	await expect(finish).toBeHidden();
	expect(posts[0].body).toBe('All in all, fine.');
});
