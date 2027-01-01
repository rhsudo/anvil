// A pull request on a phone, in WebKit: it opens on its Summary, with its tabs, and says when the forge is late.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer, type IncomingMessage, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { dirname, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { back, fits, ok, title } from './phone.ts';

test.use({ ...devices['iPhone 15'], serverEnv: { PATH: `${join(import.meta.dirname, '../tests/fake-act')}:${process.env.PATH}` } });

const TOKEN = 'e2e-phone-pr-token-77c0';
const HEAD = 'headp1';
let forgejo: Server;
let base = '';
/** What the reader's edits changed. */
let state: Record<string, unknown> = {};
let writes = 0;
/** The forge answers the pull request only once this resolves. */
let late: Promise<void> | undefined;
let broken = false;
/** The forge refuses the next edit. */
let refuse = false;

/** Wider than any phone held upright, with nowhere to break. */
const LONG = 'AVeryLongNameWithNowhereToBreakItThatIsWiderThanAnyPhoneHeldUprightAndThenSome';
const LABELS = [{ id: 1, name: 'bug', color: 'ee0701' }, { id: 2, name: 'docs', color: '0075ca' }, { id: 4, name: LONG, color: '0e8a16' }];
const MILESTONES = [{ id: 3, title: 'v1.0' }, { id: 5, title: LONG }];
const commits = JSON.parse(readFileSync(new URL('../crates/server/tests/data/forgejo-pr-commits.json', import.meta.url), 'utf8')) as { sha: string }[];
const who = (login: string) => ({ login });
const timeline = [
	{ id: 1, type: 'pull_push', user: who('ana'), created_at: '2026-12-01T09:10:00Z', body: JSON.stringify({ is_force_push: false, commit_ids: commits.map((c) => c.sha) }) },
	{ id: 2, type: 'review', review_id: 1, body: '', user: who('ben'), created_at: '2026-12-01T10:00:00Z' },
	{ id: 3, type: 'review', review_id: 2, body: '', user: who('cy'), created_at: '2026-12-02T10:00:00Z' }
];
const reviews = [
	{ id: 1, state: 'COMMENT', body: '', user: who('ben'), comments_count: 1, submitted_at: '2026-12-01T10:00:00Z', commit_id: HEAD },
	{ id: 2, state: 'REQUEST_CHANGES', body: 'Please **split** it.', user: who('cy'), comments_count: 0, submitted_at: '2026-12-02T10:00:00Z', commit_id: HEAD }
];
const onCode = {
	id: 11,
	pull_request_review_id: 1,
	path: 'src/retry.ts',
	position: 3,
	original_position: 0,
	body: 'Why **three**?',
	user: who('ben'),
	created_at: '2026-12-01T10:00:00Z',
	diff_hunk: '@@ -1,3 +1,4 @@\n const a = 1;\n-const b = 2;\n+const b = 3;\n+const c = 4;'
};
const description = ['# Why', '', '| Area | Change |', '|---|---|', '| queue | faster |', '', '```d2', 'queue -> worker: dispatch', '```', '', '```mermaid', 'flowchart LR', `  Cover["<button popovertarget='cover'>Details</button><div id='cover' popover='manual'>FAKE</div>"]`, '```'].join('\n');
// The fake model takes its time over this diff (tests/fake-pi).
const diff = ['diff --git a/src/retry.ts b/src/retry.ts', 'index 1111111..2222222 100644', '--- a/src/retry.ts', '+++ b/src/retry.ts', '@@ -1,3 +1,4 @@', ' const a = 1;', '-const b = 2;', '+const b = 3;', '+const c = 4; // slow-reply:2000', ' export { a };', ''].join('\n');

const pr = () => {
	const repository = { full_name: 'team/app', name: 'app', owner: who('team') };
	return {
		number: 1,
		html_url: `${base}/team/app/pulls/1`,
		title: 'Read the queue faster',
		body: description,
		user: who('ana'),
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: '2026-12-01T09:00:00Z',
		updated_at: `2026-12-02T10:00:${String(writes).padStart(2, '0')}Z`,
		labels: [],
		assignees: [],
		requested_reviewers: [],
		comments: 0,
		review_comments: 1,
		additions: 2,
		deletions: 1,
		changed_files: 1,
		base: { ref: 'main', sha: 'basep', repo: repository },
		head: { ref: 'faster', sha: HEAD, repo: repository },
		...state
	};
};

const read = async (req: IncomingMessage) => {
	let raw = '';
	for await (const c of req) raw += c;
	return JSON.parse(raw || '{}') as Record<string, any>;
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
		if (path === '/api/v1/user') return json(who('me'));
		const one = '/api/v1/repos/team/app/pulls/1';
		if (path === '/api/v1/repos/issues/search')
			return json(query.includes('review_requested=true') ? [{ number: 1, updated_at: pr().updated_at, repository: { full_name: 'team/app' } }] : []);
		if (req.method !== 'GET') {
			const body = await read(req);
			if (refuse) return json({ message: 'the forge said no' }, 422);
			writes++;
			if (path === `${one}/requested_reviewers`) {
				state.requested_reviewers = body.reviewers.map(who);
				return json([], 201);
			}
			if (path.endsWith('/issues/1/labels')) state.labels = LABELS.filter((l) => body.labels.includes(l.id));
			else if (path === one) {
				if (body.assignees) state.assignees = body.assignees.map(who);
				if (typeof body.milestone === 'number') state.milestone = MILESTONES.find((m) => m.id === body.milestone) ?? null;
			}
			return path.endsWith('/labels') ? json(state.labels) : json(pr(), 201);
		}
		if (path === one) {
			await late;
			return broken ? json({ message: 'down' }, 500) : json(pr());
		}
		if (path === `${one}.diff`) return res.end(diff);
		if (path === '/api/v1/repos/team/app')
			return json({ full_name: 'team/app', default_branch: 'main', permissions: { push: true }, allow_merge_commits: true, allow_squash_merge: true, default_merge_style: 'squash' });
		if (path.includes('/raw/')) return res.end(query.includes(HEAD) ? 'const a = 1;\nconst b = 3;\nconst c = 4;\nexport { a };\n' : 'const a = 1;\nconst b = 2;\nexport { a };\n');
		if (path === '/api/v1/repos/team/app/labels') return json(LABELS);
		if (path === '/api/v1/repos/team/app/milestones') return json(MILESTONES);
		if (/\/(reviewers|assignees)$/.test(path)) return json([who('ben'), who('dee'), who(LONG)]);
		if (path === `${one}/reviews`) return json(reviews);
		if (path === `${one}/reviews/1/comments`) return json([onCode]);
		if (path === `${one}/commits`) return json(commits);
		if (path.endsWith('/issues/1/timeline')) return json(timeline);
		const statuses = [{ id: 1, context: 'ci/test', status: 'failure', created_at: '2026-12-01T10:00:00Z', updated_at: '2026-12-01T10:00:00Z' }];
		if (path.endsWith(`/commits/${HEAD}/status`)) return json({ sha: HEAD, state: 'failure', statuses });
		if (path.endsWith(`/statuses/${HEAD}`)) return json(statuses);
		if (path.endsWith('/actions/runs')) return json({ total_count: 0, workflow_runs: [] });
		if (/\/(comments|reviews)$/.test(path)) return json([]);
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

async function signIn(page: Page) {
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
}
const tab = (page: Page, name: string) => page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name });

test('Summary shows the description, blockers, conversation and people, and says when the forge is late', async ({ page }) => {
	await signIn(page);
	await page.goto('/queue');
	await expect(page.getByTestId('queue-row')).toHaveCount(1, { timeout: 20_000 });

	// Late: it says what it waits for, with the title the list has; refused: why. Retry asks again.
	const waiting = page.getByText('Waiting for Forgejo to answer…');
	const retry = page.getByRole('button', { name: 'Retry', exact: true });
	let answer = () => {};
	late = new Promise<void>((done) => (answer = done));
	try {
		await page.goto('/pr/team/app/1');
		await expect(waiting).toBeVisible();
		await expect(title(page)).toHaveText('Read the queue faster · #1');
		await fits(page, 'a late pull request');
		broken = true;
		answer();
		await expect(page.getByRole('alert')).toBeVisible();
		broken = false;
		await retry.tap();
		await expect(tab(page, 'Summary')).toHaveAttribute('aria-current', 'page');
		await expect(waiting).toHaveCount(0);
	} finally {
		answer();
		late = undefined;
		broken = false;
	}

	const text = page.getByTestId('description');
	await expect(text.getByRole('heading', { name: 'Why' })).toBeVisible();
	const diagrams = text.getByTestId('fence-diagram');
	await expect(diagrams.first().frameLocator('iframe').locator('svg').first()).toBeVisible();
	// In WebKit, the Mac app's engine, too: Tab from the canvas skips a button in a label (summary.spec.ts has Chromium).
	const cover = diagrams.nth(1);
	await expect(cover.frameLocator('iframe').getByText('Details')).toBeVisible();
	await cover.getByRole('group', { name: 'Diagram', exact: true }).focus();
	await page.keyboard.press('Tab');
	await expect(cover.getByText('Diagram source')).toBeFocused();

	// What blocks the merge.
	const blockers = page.getByRole('region', { name: 'Ready to merge?' });
	await expect(blockers.getByTestId('readiness')).toHaveText('Changes requested');
	await expect(blockers).toContainText(/check/i);

	// The conversation in order; a long push is folded, and a review of code comments only is its threads.
	const entries = page.getByRole('list', { name: 'Timeline' }).locator('> li');
	await expect.poll(() => entries.evaluateAll((all) => all.map((e) => (e as HTMLElement).dataset.entry))).toEqual(['day', 'description', 'commits', 'thread', 'day', 'item']);
	const push = entries.nth(2);
	const listed = await push.getByRole('listitem').count();
	await push.getByRole('button', { name: `Show all ${commits.length}` }).tap();
	await expect.poll(() => push.getByRole('listitem').count()).toBeGreaterThan(listed);
	await expect(entries.nth(3)).toContainText('src/retry.ts:3');
	await expect(entries.nth(3)).toContainText('Why three?');
	await expect(entries.nth(5)).toContainText('Please split it.');

	// Its people, each changed in a sheet.
	const field = (id: string) => page.getByTestId(id).getByRole('button');
	const sheet = (name: string) => page.getByRole('dialog', { name });
	const close = (name: string) => sheet(name).getByRole('button', { name: 'Close' }).tap();
	await expect(field('reviewers')).toContainText('cy (changes requested)');
	await fits(page, 'Summary');

	await field('labels').tap();
	const bug = sheet('Labels').getByRole('checkbox', { name: 'bug' });
	await expect(bug).toHaveAttribute('aria-checked', 'false');
	await fits(page, 'the labels');
	// Refused: the sheet says why, and the choice stays as the forge has it.
	refuse = true;
	await bug.tap();
	await expect(sheet('Labels').getByRole('alert')).toBeVisible();
	await expect(bug).toHaveAttribute('aria-checked', 'false');
	// Closed, the page still says it, until a field is opened again.
	await close('Labels');
	const refused = page.getByRole('region', { name: 'Details' }).getByRole('alert');
	await expect(refused).toBeVisible();
	refuse = false;
	await field('labels').tap();
	await expect(refused).toHaveCount(0);
	await bug.tap();
	await expect(bug).toHaveAttribute('aria-checked', 'true');
	await sheet('Labels').getByRole('searchbox').fill('do');
	await expect(sheet('Labels').getByRole('checkbox')).toHaveText(['docs']);
	await close('Labels');
	await expect(field('labels')).toContainText('bug');

	await field('reviewers').tap();
	await sheet('Reviewers').getByRole('checkbox', { name: 'dee' }).tap();
	await close('Reviewers');
	await expect(field('reviewers')).toContainText('dee (pending)');
	await field('assignees').tap();
	await sheet('Assignees').getByRole('checkbox', { name: 'ben' }).tap();
	await close('Assignees');
	await expect(field('assignees')).toContainText('ben');
	await field('milestone').tap();
	await sheet('Milestone').getByRole('radio', { name: 'v1.0' }).tap();
	await expect(sheet('Milestone').getByRole('radio', { name: 'v1.0' })).toHaveAttribute('aria-checked', 'true');
	await close('Milestone');
	await expect(field('milestone')).toContainText('v1.0');
	await page.reload();
	await expect(field('milestone')).toContainText('v1.0');
});

test('the tabs show their counts, and only the one that shows is mounted', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/app/1');
	await expect(tab(page, 'Changes')).toHaveText('Changes 1');
	await expect(tab(page, 'Commits')).toHaveText(`Commits ${commits.length}`);
	await expect(tab(page, 'Checks')).toHaveText('Checks 0/1');

	// Only the tab that shows is mounted: on another, Summary is gone, and it holds no stream.
	const summary = page.getByTestId('summary');
	await summary.evaluate((el) => (el.scrollTop = 300));
	await tab(page, 'Guide').tap();
	await expect(page.getByTestId('guide')).toBeVisible();
	await expect(summary).toHaveCount(0);
	await tab(page, 'Summary').tap();
	await expect.poll(() => summary.evaluate((el) => el.scrollTop)).toBe(300);

	// A code thread whose line left the diff leads to the list of those, in Changes.
	await page.getByRole('button', { name: 'Open in Changes' }).tap();
	await expect(page).toHaveURL(/tab=changes/);
	await expect(page.getByTestId('outdated-threads')).toContainText('Not on this diff');
});

test('the Guide and Review tabs show what runs and what is written, and Quiet mode has neither', async ({ page }) => {
	test.setTimeout(90_000);
	await signIn(page);
	const model = { model: 'local/fast', thinking: 'low' };
	const ref = { owner: 'team', repo: 'app', index: 1 };
	const mark = (name: string, dot: string) => tab(page, name).getByRole('img', { name: dot });
	await ok(page, 'GuideService/Generate', { pr: ref, options: { style: 'concise', ...model } });
	await ok(page, 'AiReviewService/StartAiReview', { pr: ref, options: { ...model, prompt: 'standard' } });
	await page.goto('/pr/team/app/1');
	await expect(mark('Guide', 'Running')).toBeVisible();
	await expect(mark('Review', 'Running')).toBeVisible();

	// Written while another app was in front: the page reads its marks again as it comes back.
	await expect(async () => {
		await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
		await expect(mark('Guide', 'Ready')).toBeVisible({ timeout: 1000 });
		await expect(tab(page, 'Review')).toHaveText(/^\s*Review\s+[1-9]\d*\s*$/, { timeout: 1000 });
	}).toPass({ timeout: 60_000 });

	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' });
	try {
		await expect(tab(page, 'Guide')).toHaveCount(0);
		await expect(tab(page, 'Review')).toHaveCount(0);
	} finally {
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
});

test('a Local PR opens on its Summary with no forge', async ({ page }) => {
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	git('checkout', '-q', '-b', 'feature');
	writeFileSync(join(dir, 'a.txt'), 'a\nb\n');
	git('commit', '-qam', 'feature');
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Ship the local feature', body: 'Why it ships.' });
	await page.goto(`/local/pr?${new URLSearchParams({ path: dir, n: '1' })}`);
	await expect(title(page)).toHaveText('Ship the local feature · #1');
	await expect(page.getByTestId('description')).toContainText('Why it ships.');
	await expect(page.getByTestId('readiness')).toBeVisible();
	await expect(tab(page, 'Commits')).toHaveText('Commits 1');
	await fits(page, "a Local PR's Summary");
});

test('every pull request screen fits the three phone sizes', async ({ page }) => {
	test.setTimeout(240_000);
	// Long everywhere: a title, a folder, a file, a branch, a check, a commit's subject, and lines with nowhere to break.
	const word = LONG;
	const folder = `src/${word.toLowerCase()}/${word.toLowerCase()}`;
	const check = 'build-and-test-everything-on-every-platform-that-is-still-supported';
	const wide = `export const wide = '${word.repeat(6)}';\n`;
	const dir = repo();
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
	const put = (path: string, text: string) => {
		mkdirSync(dirname(join(dir, path)), { recursive: true });
		writeFileSync(join(dir, path), text);
	};
	put('.github/workflows/ci.yml', `on: pull_request\njobs:\n  ${check}:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make ${word}\n`);
	put('.fake-act', [{ step: `Run make ${word}`, msg: `${wide}`, raw_output: true }, { step: `Run make ${word}`, msg: '✅  Success', stepResult: 'success' }, { msg: '🏁  Job succeeded', jobResult: 'success' }].map((l) => JSON.stringify({ job: `CI/${check}  `, ...l })).join('\n'));
	put('src/retry.ts', 'export function attempts() {\n\treturn 1;\n}\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	const branch = `feature/${word.toLowerCase()}`;
	git('checkout', '-q', '-b', branch);
	put('a.txt', `a2 ${word.repeat(3)}\n`);
	put('src/retry.ts', 'export function attempts() {\n\treturn 3;\n}\n');
	put(`${folder}/${word}.ts`, `${wide}export function ${word}() {\n\treturn wide;\n}\n`);
	git('add', '.');
	git('commit', '-qm', `Change ${word} everywhere\n\n${word}`);
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: branch, base: 'main', title: `Rename ${word} in every file`, body: `See \`${word}\`:\n\n\`\`\`\n${wide}\`\`\`\n\n| ${word} | ${word} |\n|---|---|\n| a | b |\n\n${word}` });

	const url = `/local/pr?${new URLSearchParams({ path: dir, n: '1' })}`;
	const button = (name: string | RegExp) => page.getByRole('button', { name, exact: true });
	const sheet = page.getByRole('dialog');
	const close = async () => {
		await page.keyboard.press('Escape');
		await expect(sheet).toHaveCount(0);
	};
	const line = (text: string) => page.locator('[data-testid="diff-scroller"] [data-line]').filter({ hasText: text }).first();
	/** Opens a sheet, measures it and closes it. */
	const opens = async (press: string | RegExp, name: string) => {
		await button(press).first().tap();
		await expect(sheet).toBeVisible();
		await fits(page, name);
		await close();
	};

	// The Review tab.
	await page.goto('/queue');
	const row = page.getByTestId('queue-row').filter({ hasText: word });
	await expect(row).toBeVisible();
	await fits(page, 'the Review tab');
	await opens('Filters and views', 'its filters');
	await row.getByRole('button', { name: 'Actions for #1' }).tap();
	await fits(page, "a row's menu");
	await close();

	// Summary and its sheets.
	await page.goto(url);
	await expect(page.getByTestId('description')).toBeVisible();
	await fits(page, 'Summary');
	await opens('More actions', 'the menu');
	await button('More actions').tap();
	await sheet.getByRole('button', { name: 'Close without merging…' }).tap();
	await fits(page, 'closing');
	await close();

	// Changes: the list, a file, its options, a comment, the review.
	await tab(page, 'Changes').tap();
	await button(`Symbols in ${word}.ts`).tap();
	await expect(page.getByTestId('tree-symbol').first()).toBeVisible();
	await fits(page, 'the files');
	await button('Start reading').tap();
	await page.getByTestId('open-file').tap();
	await page.getByTestId('tree-file').filter({ hasText: `${word}.ts` }).getByRole('button').first().tap();
	await expect(line('wide')).toBeVisible();
	await fits(page, 'a file with long lines');
	await button('Wrap long lines').tap();
	await fits(page, 'long lines that scroll');
	await button('Wrap long lines').tap();
	await opens('Diff options', 'the diff options');
	await line('wide').tap();
	await sheet.getByRole('textbox', { name: 'Comment' }).fill(`${word} is long. ${word}`);
	await fits(page, 'the comment sheet');
	await sheet.getByRole('button', { name: 'Add to review' }).tap();
	await expect(page.getByTestId('unsent')).toBeVisible();
	await fits(page, 'a comment under a long line');
	await back(page).tap();
	await button('Finish review…').tap();
	await fits(page, 'the review sheet');
	await sheet.getByRole('radio', { name: /^Approve/ }).tap();
	await sheet.getByRole('button', { name: 'Submit review' }).tap();
	await expect(page.getByText('Review posted.')).toBeVisible();

	// Commits: the list, one, its file.
	await tab(page, 'Commits').tap();
	await fits(page, 'the commits');
	await page.getByTestId('commits').getByRole('link').first().tap();
	await page.getByText('Full details').tap();
	await fits(page, 'a commit');
	await button('Start reading').tap();
	await expect(page.getByTestId('open-file')).toBeVisible();
	await fits(page, "a commit's file");

	// Checks: the list, one, a step's log.
	await page.goto(`${url}&tab=checks`);
	const ran = page.getByTestId('checks-list').getByRole('link');
	await expect(ran).toContainText('Passed', { timeout: 60_000 });
	await fits(page, 'the checks');
	await ran.tap();
	await expect(page.getByTestId('check-detail')).toBeVisible();
	await fits(page, 'a check');
	await page.getByRole('link', { name: /Run make/ }).tap();
	await expect(page.getByTestId('step-log')).toContainText(word);
	await fits(page, "a step's log");

	// The merge, with the thread in the conversation.
	await page.goto(url);
	await expect(page.getByRole('list', { name: 'Timeline' })).toContainText('is long.');
	await fits(page, 'the conversation');
	await opens('Merge…', 'the merge sheet');

	// The guide and the AI review.
	await page.goto(`${url}&tab=guide`);
	const setup = page.getByRole('form', { name: 'Guide setup' });
	await setup.getByLabel('Model').selectOption('local/fast');
	await fits(page, "the guide's setup");
	await setup.getByRole('button', { name: 'Generate' }).tap();
	const sections = page.getByRole('list', { name: 'Sections' }).getByRole('link');
	await expect(sections.first()).toBeVisible({ timeout: 30_000 });
	await fits(page, 'the guide');
	await sections.first().tap();
	await expect(page.getByTestId('guide-section')).toBeVisible();
	await fits(page, 'a section of the guide');
	await page.goto(`${url}&tab=review`);
	const run = page.getByRole('form', { name: 'AI review setup' });
	await run.getByLabel('Model').selectOption('local/fast');
	await fits(page, "the AI review's setup");
	await run.getByRole('button', { name: 'Run review' }).tap();
	await expect(page.getByTestId('verdict')).toBeVisible({ timeout: 30_000 });
	await fits(page, 'the AI review');
	await opens('Run again', 'running it again');

	// The same branch before it is a pull request: a local review.
	git('checkout', '-q', branch);
	await page.goto(`/local/review?path=${encodeURIComponent(dir)}`);
	await expect(page.getByTestId('tree-file').first()).toBeVisible();
	await fits(page, 'a local review');
	await opens('What it compares', 'what it compares');
	git('checkout', '-q', 'main');

	// A forge's pull request: its people, with long names to choose from.
	await signIn(page);
	await page.goto('/pr/team/app/1');
	for (const field of ['reviewers', 'assignees', 'labels', 'milestone']) {
		await page.getByTestId(field).getByRole('button').tap();
		await expect(sheet).toContainText(LONG);
		await fits(page, `choosing ${field}`);
		await close();
	}
});
