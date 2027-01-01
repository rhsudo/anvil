// With no forge set up, on a phone, in WebKit: a Local PR from the Review tab to its merge, and a local review (changes not
// in a pull request yet) without its VS Code tab. Checks run through the fake act (tests/fake-act), pi is the scripted one.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { back, fits, ok, title } from './phone.ts';
import { origin } from './remote.ts';
import { scratch } from './scratch.ts';
import { forgejoWords } from './words.ts';

test.use({ ...devices['iPhone 15'], serverEnv: { PATH: `${join(import.meta.dirname, '../tests/fake-act')}:${process.env.PATH}` } });
test.setTimeout(120_000);

const PASSES = [
	'{"job":"CI/build  ","step":"Run make","msg":"built it\\n","raw_output":true}',
	'{"job":"CI/build  ","step":"Run make","msg":"✅  Success - Run make","stepResult":"success"}',
	'{"job":"CI/build  ","msg":"🏁  Job succeeded","jobResult":"success"}'
].join('\n');

/** A repository on its branch `feature`, one commit ahead of main, with a workflow whose run says `checks`. */
function repo(checks = PASSES) {
	const dir = scratch('phone-local-');
	const git = (...args: string[]) => execFileSync('git', args, { cwd: dir, encoding: 'utf8' });
	const put = (path: string, text: string) => writeFileSync(join(dir, path), text);
	git('-c', 'init.defaultBranch=main', 'init', '-q');
	for (const [key, value] of [['core.excludesFile', '/dev/null'], ['user.name', 'T'], ['user.email', 't@example.com']]) git('config', key, value);
	put('a.txt', 'a1\n');
	put('b.txt', 'b1\nb2\nb3\n');
	mkdirSync(join(dir, 'src'));
	mkdirSync(join(dir, '.github/workflows'), { recursive: true });
	put('.github/workflows/ci.yml', 'on: pull_request\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make\n');
	put('.fake-act', checks);
	git('add', '.');
	git('commit', '-qm', 'base');
	git('checkout', '-qb', 'feature');
	put('a.txt', 'a2\n');
	git('commit', '-qam', 'feature work');
	return { dir, git, put };
}

const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const sheet = (page: Page) => page.getByRole('dialog');
const tab = (page: Page, label: string, name: string) => page.getByRole('navigation', { name: label }).getByRole('link', { name: new RegExp(`^\\s*${name}\\b`) });
const code = (page: Page, text: RegExp) => page.locator('[data-testid="diff-scroller"] [data-line]').filter({ hasText: text });

/** Adds a comment on the line of the open file with this text. */
async function comment(page: Page, on: RegExp, text: string) {
	await code(page, on).tap();
	await sheet(page).getByRole('textbox', { name: 'Comment' }).fill(text);
	await sheet(page).getByRole('button', { name: 'Add to review' }).tap();
	await expect(sheet(page)).toHaveCount(0);
	await expect(page.getByTestId('unsent')).toContainText(text);
}

test('a Local PR is read, commented on, checked and merged with no forge', async ({ page }) => {
	const { dir, git } = repo();
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Ship the feature', body: 'Why it ships.' });
	const pr = (name: string) => tab(page, 'Pull request', name);

	await page.goto('/queue');
	const row = page.getByTestId('queue-row').filter({ hasText: 'Ship the feature' });
	await expect(row).toContainText('Awaiting review');
	await row.getByRole('link', { name: /Ship the feature/ }).tap();
	await expect(title(page)).toHaveText('Ship the feature · #1');
	await expect(page.getByTestId('description')).toContainText('Why it ships.');
	// Not approved yet: nothing merges.
	const merge = button(page, 'Merge…');
	await expect(merge).toBeDisabled();

	await pr('Commits').tap();
	await expect(page.getByTestId('commits').getByRole('link')).toContainText('feature work');

	// Read, with a comment, then approved.
	await pr('Changes').tap();
	await button(page, 'Start reading').tap();
	await comment(page, /a2/, 'Two is right.');
	await button(page, 'Viewed, finish review…').tap();
	await sheet(page).getByRole('radio', { name: /^Approve/ }).tap();
	await sheet(page).getByRole('button', { name: 'Submit review' }).tap();
	await expect(page.getByText('Review posted.')).toBeVisible();
	await expect(page.getByTestId('viewed-count')).toHaveText('1 of 1 file viewed');

	// Its checks started as it was opened.
	await pr('Checks').tap();
	await expect(page.getByTestId('checks-list')).toContainText('build', { timeout: 30_000 });
	await expect(pr('Checks')).toHaveText(/1\/1/, { timeout: 30_000 });
	await page.getByTestId('checks-list').getByRole('link', { name: /build/ }).tap();
	await page.getByRole('link', { name: /make/ }).tap();
	await expect(page.getByTestId('step-log')).toContainText('built it');
	await back(page).tap();
	await back(page).tap();

	// The comment is in the conversation, and the merge is allowed.
	await pr('Summary').tap();
	await expect(page.getByRole('list', { name: 'Timeline' })).toContainText('Two is right.');
	await page.goto('/queue');
	await expect(row).toContainText('Approved');
	await row.getByRole('link', { name: /Ship the feature/ }).tap();
	await merge.tap();
	await expect(sheet(page)).toContainText('You’ve viewed every file.');
	await sheet(page).getByRole('button', { name: 'Confirm merge' }).tap();
	await expect(page.locator('header')).toContainText('merged');
	expect(git('show', 'main:a.txt')).toBe('a2\n');
});

test('a Local PR offers only what it can do', async ({ page }) => {
	const { dir, git } = repo();
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Only what works', body: 'Why it ships.' });
	const pr = (name: string) => tab(page, 'Pull request', name);
	const more = button(page, 'More actions');
	const silent = async (where: string) => expect(await forgejoWords(page.locator('body')), where).toEqual([]);
	/** The menu's actions, opened and closed again. */
	const offers = async (names: string[]) => {
		await more.tap();
		for (const name of names) await expect(button(page, name)).toBeVisible();
		await expect(sheet(page).getByText(/Update branch|Delete branch|when checks succeed/)).toHaveCount(0);
		await silent(`the menu: ${names}`);
		await sheet(page).getByRole('button', { name: 'Close', exact: true }).tap();
		await expect(sheet(page)).toHaveCount(0);
	};
	const choose = async (name: string) => {
		await more.tap();
		await sheet(page).getByRole('button', { name }).tap();
	};

	await page.goto('/queue');
	const row = page.getByTestId('queue-row').filter({ hasText: 'Only what works' });
	await expect(row).toContainText('Awaiting review');
	expect(await forgejoWords(row)).toEqual([]);
	await row.getByRole('link', { name: /Only what works/ }).tap();

	// Open: the reader is its only reviewer, and nothing it can't do is there.
	await expect(page.getByTestId('readiness')).toHaveText('Approval required');
	await expect(page.getByTestId('reviewers')).toContainText('None yet');
	await expect(page.getByTestId('reviewers').getByRole('button')).toHaveCount(0);
	for (const field of ['assignees', 'labels', 'milestone']) await expect(page.getByTestId(field)).toHaveCount(0);
	await offers(['Convert to draft', 'Close without merging…']);
	await choose('Convert to draft');
	await expect(page.getByTestId('readiness')).toHaveText('Draft PR');
	await choose('Mark ready for review');
	await expect(page.getByTestId('readiness')).toHaveText('Approval required');

	// Every tab, a commit's details, a comment's thread and the finish-review form.
	for (const name of ['Checks', 'Guide', 'Review', 'Commits']) {
		await pr(name).tap();
		if (name === 'Checks') await expect(page.getByTestId('check-commands')).toBeVisible();
		await silent(name);
	}
	await page.getByTestId('commits').getByRole('link').first().tap();
	await expect(page.locator('header')).toContainText('Commit 1 of 1');
	await silent('a commit');
	await back(page).tap();
	await pr('Changes').tap();
	await button(page, 'Start reading').tap();
	await comment(page, /a2/, 'Is a2 right?');
	await button(page, 'Viewed, finish review…').tap();
	await sheet(page).getByRole('radio', { name: /^Approve/ }).tap();
	await silent('the review form');
	await sheet(page).getByRole('button', { name: 'Submit review' }).tap();
	await expect(page.getByText('Review posted.')).toBeVisible();

	// The merge's form keeps the branch.
	await pr('Summary').tap();
	await expect(page.getByRole('list', { name: 'Timeline' })).toContainText('Is a2 right?');
	await expect(page.getByTestId('reviewers')).toContainText('approved');
	await button(page, 'Merge…').tap({ timeout: 30_000 });
	await expect(sheet(page).getByLabel('Commit title')).toHaveAttribute('placeholder', "The pull request's title");
	await expect(sheet(page).getByText('Delete the branch after')).toHaveCount(0);
	await silent('the merge form');
	await fits(page, "a Local PR's merge form");
	await sheet(page).getByRole('button', { name: 'Close', exact: true }).tap();

	// Closed without a comment, with its branch then deleted in Git.
	await choose('Close without merging…');
	await expect(sheet(page).getByLabel('Closing comment')).toHaveCount(0);
	await sheet(page).getByRole('button', { name: 'Close pull request' }).tap();
	await expect(page.getByTestId('readiness')).toHaveText('Closed');
	const head = git('rev-parse', 'feature').trim();
	git('branch', '-qD', 'feature');
	await page.reload();
	await expect(page.getByTestId('readiness')).toHaveText('Closed');
	await more.tap();
	await expect(sheet(page)).toContainText('Its branch is deleted. Restore the branch in Git first.');
	await silent('closed with its branch gone');
	git('branch', 'feature', head);
	await page.reload();
	await expect(page.getByTestId('readiness')).toHaveText('Closed');
	await choose('Reopen');
	await expect(page.getByTestId('readiness')).toHaveText('Ready to merge', { timeout: 30_000 });

	// Merged: nothing left to do, so no menu.
	await button(page, 'Merge…').tap();
	await sheet(page).getByRole('button', { name: 'Confirm merge' }).tap();
	await expect(page.locator('header')).toContainText('merged');
	await expect(more).toHaveCount(0);
	await silent('merged');
	expect(git('log', '-1', '--format=%s', 'main').trim()).toBe('Only what works');
});

test('a local review is read on the phone, without its VS Code tab', async ({ page }) => {
	const { dir, put } = repo();
	put('b.txt', 'B1\nB2\nB3\n');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const at = (name: string) => tab(page, 'Local review', name);
	const loaded: string[] = [];
	page.on('request', (r) => r.url().includes('/workbench') && loaded.push(r.url()));

	// A link to its VS Code tab opens Changes, and no tab leads there.
	await page.goto(`/local/review?path=${encodeURIComponent(dir)}&tab=workbench`);
	await expect(title(page)).toHaveText('feature vs main');
	await expect(page.locator('header')).toContainText(`${basename(dir)} · All changes · +4 −4 · 2 files`);
	await expect(page.getByRole('navigation', { name: 'Local review' }).getByRole('link')).toHaveText([/Changes\s+2/, /Commits\s+1/, /Checks/, /Guide/, /Review/]);
	await expect(page.getByTestId('tree-file')).toHaveCount(2);
	await fits(page, "a local review's changes");

	// What it compares, and against what.
	await button(page, 'What it compares').tap();
	await expect(sheet(page).getByLabel('Against')).toHaveValue('');
	await fits(page, 'what it compares');
	await sheet(page).getByLabel('Compare').selectOption({ label: 'Uncommitted' });
	await expect(sheet(page).getByLabel('Against')).toHaveCount(0);
	await sheet(page).getByRole('button', { name: 'Close' }).tap();
	await expect(title(page)).toHaveText('Uncommitted on feature');
	await expect(page.getByTestId('tree-file')).toHaveCount(1);

	// Its comments are kept, never sent: there is no review to finish.
	await button(page, 'Start reading').tap();
	await comment(page, /B2/, 'Is two enough?');
	await expect(page.getByTestId('unsent')).toContainText('Kept with this review');
	await expect(button(page, 'Viewed, done')).toBeVisible();

	// A change on disk is announced over the open file, and read when asked.
	put('src/retry.ts', 'export const tries = 3;\n');
	await page.evaluate(() => dispatchEvent(new Event('focus')));
	await expect(page.getByText('Files changed on disk.')).toBeVisible();
	await fits(page, 'files changed on disk');
	await expect(page.locator('header')).toContainText('File 1 of 1');
	await button(page, 'Refresh').tap();
	await expect(page.getByText('Files changed on disk.')).toHaveCount(0);
	await expect(page.locator('header')).toContainText('File 2 of 2');
	await expect(page.getByTestId('unsent')).toContainText('Is two enough?');
	await back(page).tap();
	await expect(page.getByTestId('tree-file')).toHaveCount(2);

	// Commits, one read on its own.
	await at('Commits').tap();
	await page.getByTestId('commits').getByRole('link', { name: /feature work/ }).tap();
	await expect(page.locator('header')).toContainText('Commit 1 of 1');
	await expect(page.getByTestId('tree-file')).toHaveCount(1);
	await back(page).tap();

	// Checks run on the files as they are, when asked.
	await at('Checks').tap();
	await expect(page.getByText(/No checks have run on these files yet/)).toBeVisible();
	await fits(page, "a local review's checks");
	await button(page, 'Run checks').tap();
	await expect(page.getByTestId('checks-list')).toContainText('build', { timeout: 30_000 });
	await expect(at('Checks')).toHaveText(/1\/1/, { timeout: 30_000 });

	// Its guide and AI review.
	await at('Guide').tap();
	const setup = page.getByRole('form', { name: 'Guide setup' });
	await setup.getByLabel('Model').selectOption('local/fast');
	await setup.getByRole('button', { name: 'Generate' }).tap();
	const sections = page.getByRole('list', { name: 'Sections' });
	await expect(sections.getByRole('link').first()).toBeVisible({ timeout: 30_000 });
	await sections.getByRole('link').first().tap();
	await expect(page.getByTestId('guide-section')).toBeVisible();
	await back(page).tap();
	await at('Review').tap();
	const run = page.getByRole('form', { name: 'AI review setup' });
	await run.getByLabel('Model').selectOption('local/fast');
	await run.getByRole('button', { name: 'Run review' }).tap();
	await expect(page.getByTestId('verdict')).toBeVisible({ timeout: 30_000 });
	await page.getByTestId('finding').first().tap();
	await expect(page.getByTestId('open-file')).toBeVisible();
	await back(page).tap();
	await expect(page.getByTestId('verdict')).toBeVisible();

	// In Quiet mode neither is there.
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' });
	try {
		await expect(at('Guide')).toHaveCount(0);
		await expect(at('Review')).toHaveCount(0);
		await expect(page.getByTestId('files')).toBeVisible();
	} finally {
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
	expect(loaded, 'no VS Code').toEqual([]);

	// No folder: the page says so.
	await page.goto('/local/review');
	await expect(page.getByRole('alert')).toBeVisible();
	await fits(page, 'a review without a folder');
});

test('merge anyway: a Local PR whose job has no image here merges with the reason kept', async ({ page }) => {
	const { dir, git } = repo('{"job":"CI/mac","level":"info","msg":"🚧  Skipping unsupported platform -- Try running with `-P macos-14=...`"}');
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const { number } = await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Ship the feature', body: '' });
	const headSha = git('rev-parse', 'feature').trim();
	await ok(page, 'PrService/SubmitReview', { pr: { local: { path: dir }, index: number }, event: 'approve', body: '', headSha });

	await page.goto('/queue');
	await page.getByTestId('queue-row').getByRole('link', { name: /Ship the feature/ }).tap();
	await expect(page.getByTestId('merge-foot')).toContainText('a job needs runs-on macos-14', { timeout: 30_000 });
	await expect(button(page, 'Merge…')).toBeDisabled();
	await button(page, 'More actions').tap();
	await sheet(page).getByRole('button', { name: 'Merge anyway…' }).tap();
	await expect(sheet(page)).toContainText('Only the checks hold it: a job needs runs-on macos-14, which has no image here.');
	await fits(page, 'the merge anyway sheet');
	const confirm = sheet(page).getByRole('button', { name: 'Merge anyway' });
	await expect(confirm).toBeDisabled();
	await sheet(page).getByLabel('Why merge without them').fill('It passed on my Mac.');
	await confirm.tap();
	await expect(page.locator('header')).toContainText('merged');
	expect(git('show', 'main:a.txt')).toBe('a2\n');
	const timeline = page.getByRole('list', { name: 'Timeline' });
	await expect(timeline).toContainText('a job needs runs-on macos-14');
	await expect(timeline).toContainText('It passed on my Mac.');
});

test('a failed sync shows on the merged PR and Push again clears it', async ({ page }) => {
	const { dir, git } = repo();
	git('checkout', '-q', 'main');
	const remote = origin(dir);
	remote.refuse('closed for today');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const { path, number } = await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Ship it to origin', body: '' });
	const href = `/local/pr?${new URLSearchParams({ path, n: String(number) })}`;
	await ok(page, 'LocalService/SetAlwaysSync', { path, always: true });
	await ok(page, 'PrService/SubmitReview', { pr: { local: { path }, index: number }, event: 'approve', body: '', headSha: git('rev-parse', 'feature').trim() });

	// The merge stands, and the page says what didn't arrive, after a reload too.
	await page.goto(href);
	const merge = button(page, 'Merge…');
	await expect(merge).toBeEnabled({ timeout: 30_000 });
	await merge.tap();
	await sheet(page).getByRole('button', { name: 'Confirm merge' }).tap();
	await expect(page.locator('header')).toContainText('merged');
	const failed = page.getByTestId('failed-push');
	await expect(failed).toContainText("main didn't reach origin");
	await expect(failed).toContainText('closed for today');
	await fits(page, 'a failed push');
	await page.reload();
	await expect(failed).toContainText('closed for today');

	// The Local page says it beside the remote.
	const local = `/local?${new URLSearchParams({ repo: path })}`;
	await page.goto(local);
	const goes = page.getByTestId('remotes');
	await expect(goes.getByText(/main didn't reach origin: .*closed for today/)).toBeVisible();

	// Refused again, the new reason shows; taken, it goes.
	await page.goto(href);
	remote.refuse('still closed');
	await failed.getByRole('button', { name: 'Push again to origin' }).tap();
	await expect(failed).toContainText('still closed');
	expect(remote.head('main')).toBe('');
	remote.refuse('');
	await failed.getByRole('button', { name: 'Push again to origin' }).tap();
	await expect(failed).toHaveCount(0);
	expect(remote.head('main')).toBe(git('rev-parse', 'main').trim());
	await page.goto(local);
	await expect(goes).toBeVisible();
	await expect(goes.getByText(/didn't reach/)).toHaveCount(0);
});
