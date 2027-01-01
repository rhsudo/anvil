import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import type { Page } from '@playwright/test';
import { expect, test } from './anvil.ts';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { typeIn } from './editor.ts';
import { settingsSaved } from './goal.ts';
import { ok } from './phone.ts';
import { origin } from './remote.ts';
import { scratch } from './scratch.ts';
import { forgejoWords } from './words.ts';

// A Local PR with no forge and no sign-in: open it from the Local page, find it in the queue, approve it, squash-merge
// it, and see the squash commit on the base branch.

function repo(): { dir: string; git: (...args: string[]) => string } {
	const dir = scratch('local-pr-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir }).toString();
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	// The squash commit is the reader's, by the repository's identity.
	git('config', 'user.name', 'T');
	git('config', 'user.email', 't@example.com');
	writeFileSync(join(dir, 'a.txt'), 'a1\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	git('checkout', '-qb', 'feature');
	writeFileSync(join(dir, 'a.txt'), 'a2\n');
	git('commit', '-qam', 'feature one');
	writeFileSync(join(dir, 'b.txt'), 'b\n');
	git('add', '.');
	git('commit', '-qm', 'feature two');
	return { dir, git };
}

test('a Local PR is opened, queued, approved and squash-merged with no forge', async ({ page }) => {
	const { dir, git } = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByTestId('worktree').filter({ hasText: 'feature' })).toBeVisible();

	await page.getByRole('button', { name: /^Open PR in / }).click();
	const form = page.getByRole('form', { name: /^Open a Local PR/ });
	await form.getByLabel('Head branch').fill('feature');
	await expect(form.getByLabel('Base branch')).toHaveValue('main');
	await form.getByLabel('Title').fill('Ship the feature');
	await form.getByRole('button', { name: 'Open PR' }).click();
	await expect(page.getByRole('heading', { level: 1 })).toHaveText('Ship the feature');
	await expect(page.getByRole('main')).toContainText(/\+2\s*−1/);
	// A Local PR has no web page to open.
	await expect(page.getByRole('link', { name: 'Open in Forgejo ↗' })).toHaveCount(0);

	// The queue lists it with no sign-in.
	await page.goto('/queue');
	const row = page.getByTestId('queue-row').filter({ hasText: 'Ship the feature' });
	await expect(row).toBeVisible();
	await row.getByRole('link', { name: 'Ship the feature' }).click();
	await expect(page.getByRole('heading', { level: 1 })).toHaveText('Ship the feature');

	// Not approved: Merge is held.
	const side = page.getByTestId('pr-sidebar');
	await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeDisabled();
	await page.getByRole('link', { name: /^Changes/ }).click();
	await page.getByTestId('review-button').click();
	await page.getByRole('radio', { name: /Approve/ }).check();
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();
	await page.getByRole('link', { name: 'Summary' }).click();

	await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeEnabled({ timeout: 10_000 });
	await side.getByRole('button', { name: 'Merge', exact: true }).click();
	await page.getByRole('dialog', { name: 'Merge #1' }).getByRole('button', { name: 'Confirm merge' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('merged');

	// One squash commit on main, titled by the PR, with the feature's tree.
	expect(git('log', '--format=%s', 'main').trim().split('\n')).toEqual(['Ship the feature', 'base']);
	expect(git('rev-parse', 'main^{tree}')).toBe(git('rev-parse', 'feature^{tree}'));
});

test('a merged PR stays merged when a read sent before the merge answers after it', async ({ page }) => {
	const { dir } = repo();
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Late answer', body: '' });
	await page.goto(`/local/pr?${new URLSearchParams({ path: dir, n: '1', tab: 'changes' })}`);
	await page.getByTestId('review-button').click();
	await page.getByRole('radio', { name: /Approve/ }).check();

	await page.getByRole('button', { name: 'Submit review' }).click();
	await page.getByRole('link', { name: 'Summary' }).click();
	const merge = page.getByTestId('pr-sidebar').getByRole('button', { name: 'Merge', exact: true });
	await expect(merge).toBeEnabled({ timeout: 10_000 });
	await merge.click();

	// Back at the window, the page reads the PR again: that answer, from before the merge, is held until after it.
	const late: (() => Promise<void>)[] = [];
	let hold = true;
	await page.route('**/anvil.v1.PrService/GetPr', async (route) => {
		if (!hold) return route.continue();
		const response = await route.fetch();
		late.push(() => route.fulfill({ response }));
	});
	await page.evaluate(() => window.dispatchEvent(new Event('focus')));
	await expect.poll(() => late.length).toBeGreaterThan(0);
	hold = false;
	await page.getByRole('dialog', { name: 'Merge #1' }).getByRole('button', { name: 'Confirm merge' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('merged');
	const answered = page.waitForResponse(/PrService\/GetPr$/);
	for (const answer of late) await answer();
	await answered;
	// As long as the page would take to show it.
	await page.waitForTimeout(500);
	await expect(page.getByTestId('pr-state')).toHaveText('merged');
});

/** Opens a Local PR of `dir`'s feature branch; its page's address. */
async function opened(page: Page, dir: string, title: string) {
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const { path, number } = await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title, body: 'Why it ships.' });
	return { path: path as string, number: number as number, href: `/local/pr?${new URLSearchParams({ path, n: String(number) })}` };
}

test("Forgejo's own folders are not a mention of Forgejo", async ({ page }) => {
	await page.setContent('<p>Add .forgejo/workflows or a .forgejo/Dockerfile.</p><p title="Open in Forgejo">.forgejo/workflows runs on Forgejo</p><p>.forgejo/token</p>');
	expect(await forgejoWords(page.locator('body'))).toEqual(['Open in Forgejo', '.forgejo/workflows runs on Forgejo', '.forgejo/token']);
});

test('a Local PR offers only what it can do', async ({ page }) => {
	test.setTimeout(120_000);
	const { dir, git } = repo();
	git('checkout', '-q', 'main');
	const { href } = await opened(page, dir, 'Only what works');
	const side = page.getByTestId('pr-sidebar');
	const main = page.getByRole('main');
	const dialog = page.getByRole('dialog');
	const offers = (names: string[]) => expect(side.getByRole('button')).toHaveText(names);
	const silent = async (where: string, within = main) => expect(await forgejoWords(within), where).toEqual([]);

	// The queue's row says where it stands.
	await page.goto('/queue');
	const row = page.getByTestId('queue-row').filter({ hasText: 'Only what works' });
	await expect(row).toContainText('Awaiting review');
	await silent('the queue row', row);

	// Open: nothing a Local PR can't do, and no people but the reader.
	await page.goto(href);
	await offers(['Merge', 'Convert to draft', 'Close']);
	await expect(side.getByTestId('readiness')).toHaveText('Approval required');
	await expect(side.getByTestId('reviewers')).toContainText('None yet');
	for (const field of ['assignees', 'labels', 'milestone']) await expect(side.getByTestId(field)).toHaveCount(0);
	await side.getByRole('button', { name: 'Convert to draft' }).click();
	await offers(['Merge', 'Mark ready for review', 'Close']);
	await expect(side.getByTestId('readiness')).toHaveText('Draft PR');
	await silent('a draft');
	await side.getByRole('button', { name: 'Mark ready for review' }).click();
	await offers(['Merge', 'Convert to draft', 'Close']);

	// Every tab, a commit's details, a comment's thread and the finish-review form.
	await page.getByRole('link', { name: /^Commits/ }).click();
	await page.getByTestId('commit-row').first().click();
	await page.getByText('Commit metadata').click();
	await expect(page.getByText(/Committed by T/)).toBeVisible();
	await silent('a commit');
	for (const tab of [/^Checks/, /^Guide/, /^Review/]) {
		await page.getByRole('link', { name: tab }).click();
		await expect(page).toHaveURL(/tab=/);
		if (tab.source === '^Checks') await expect(page.getByTestId('check-commands')).toBeVisible();
		await silent(String(tab));
	}
	await page.getByRole('link', { name: /^Changes/ }).click();
	// The Commits tab keeps its own diff, out of sight.
	const diff = page.getByTestId('changes-diff').filter({ visible: true }).first();
	await diff.locator('[data-line-type*="addition"][data-line="1"]').first().hover();
	await diff.locator('[data-utility-button]').first().click();
	const composer = page.getByTestId('comment-composer');
	await typeIn(page, composer, 'Comment', 'Is a2 right?');
	await composer.getByRole('button', { name: 'Comment now' }).click();
	await expect(diff.getByTestId('thread')).toContainText('Is a2 right?');
	await expect(diff.getByRole('button', { name: 'Resolve (local)' })).toHaveAttribute('title', 'Your own mark, kept in Anvil.');
	await page.getByTestId('review-button').click();
	await expect(page.getByRole('radio', { name: /Approve/ })).toBeVisible();
	await silent('the thread and the review form', page.locator('body'));
	await page.getByRole('radio', { name: /Approve/ }).check();
	await page.getByRole('button', { name: 'Submit review' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();

	// The merge's form keeps the branch, and says what an empty title becomes.
	await page.getByRole('link', { name: 'Summary' }).click();
	await expect(side.getByTestId('readiness')).toHaveText('Ready to merge');
	await expect(side.getByTestId('reviewers').getByLabel('Approved')).toBeVisible();
	await side.getByRole('button', { name: 'Merge', exact: true }).click();
	await dialog.getByText('Edit commit message').click();
	await expect(dialog.getByLabel('Commit title')).toHaveAttribute('placeholder', "The pull request's title");
	await expect(dialog.getByRole('checkbox')).toHaveCount(0);
	await silent('the merge form', dialog);
	await dialog.getByRole('button', { name: 'Cancel' }).click();

	// Closed without a comment, and opened again.
	const close = async () => {
		await side.getByRole('button', { name: 'Close', exact: true }).click();
		await expect(side.getByLabel('Closing comment')).toHaveCount(0);
		await side.getByRole('button', { name: 'Close PR' }).click();
		await offers(['Reopen']);
	};
	await close();
	await silent('closed');
	await side.getByRole('button', { name: 'Reopen' }).click();
	await offers(['Merge', 'Convert to draft', 'Close']);

	// Closed, and its branch then deleted in Git.
	await close();
	const head = git('rev-parse', 'feature').trim();
	git('branch', '-qD', 'feature');
	await page.reload();
	await expect(side.getByRole('button', { name: 'Reopen' })).toBeDisabled();
	await expect(side).toContainText('Its branch is deleted. Restore the branch in Git first.');
	await silent('closed with its branch gone');
	git('branch', 'feature', head);
	await page.reload();
	await side.getByRole('button', { name: 'Reopen' }).click();

	// Merged: nothing left to do.
	await side.getByRole('button', { name: 'Merge', exact: true }).click();
	await dialog.getByRole('button', { name: 'Confirm merge' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('merged');
	await expect(side.getByTestId('readiness')).toHaveText('Merged');
	await offers([]);
	await expect(side.getByRole('heading', { name: 'Actions' })).toHaveCount(0);
	await silent('merged');
	expect(git('log', '-1', '--format=%B', 'main').trim()).toBe('Only what works\n\nWhy it ships.');

	// The Overview's Ready lane has the reader's own PRs: its commits are by the account signed in to a Forgejo.
	const forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0];
		const body = path === '/api/v1/version' ? { version: '15.0.11' } : path === '/api/v1/user' ? { login: 'ana' } : path === '/api/v1/repos/issues/search' ? [] : undefined;
		res.writeHead(body ? 200 : 404, { 'content-type': 'application/json', 'x-total-count': '0' }).end(JSON.stringify(body ?? { message: 'not found' }));
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	try {
		await page.goto('/?section=forgejo');
		await page.getByLabel('Forgejo base URL').fill(`http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`);
		await settingsSaved(page);
		await page.getByLabel(/access token/).fill('a-token');
		await page.getByRole('button', { name: 'Sign in' }).click();
		await expect(page.getByTestId('auth')).toContainText('Signed in as ana');
		const mine = repo();
		mine.git('commit', '-q', '--amend', '--no-edit', '--author', 'ana <ana@example.com>');
		mine.git('checkout', '-q', 'main');
		const { path, number } = await opened(page, mine.dir, 'Merged from the Overview');
		await ok(page, 'PrService/SubmitReview', { pr: { local: { path }, index: number }, event: 'approve', body: '', headSha: mine.git('rev-parse', 'feature').trim() });
		await page.goto('/overview');
		const ready = page.getByRole('row').filter({ hasText: 'Merged from the Overview' });
		await ready.getByRole('button', { name: 'Merge', exact: true }).click();
		await dialog.getByRole('button', { name: 'Confirm merge' }).click();
		await expect.poll(() => mine.git('log', '-1', '--format=%s', 'main').trim()).toBe('Merged from the Overview');
	} finally {
		forgejo.closeAllConnections();
		forgejo.close();
	}
});

test('a failed sync shows on the merged PR and Push again clears it', async ({ page }) => {
	const { dir, git } = repo();
	git('checkout', '-q', 'main');
	const remote = origin(dir);
	remote.refuse('closed for today');
	const { path, number, href } = await opened(page, dir, 'Ship it to origin');
	await ok(page, 'LocalService/SetAlwaysSync', { path, always: true });
	await ok(page, 'PrService/SubmitReview', { pr: { local: { path }, index: number }, event: 'approve', body: '', headSha: git('rev-parse', 'feature').trim() });

	// The merge stands, and the page says what didn't arrive, after a reload too.
	await page.goto(href);
	const side = page.getByTestId('pr-sidebar');
	await side.getByRole('button', { name: 'Merge', exact: true }).click();
	await page.getByRole('dialog').getByRole('button', { name: 'Confirm merge' }).click();
	await expect(page.getByTestId('pr-state')).toHaveText('merged');
	const failed = side.getByTestId('failed-push');
	await expect(failed).toContainText("main didn't reach origin");
	await expect(failed).toContainText('closed for today');
	await page.reload();
	await expect(failed).toContainText('closed for today');

	// The Local page says it beside the remote.
	await page.goto('/local');
	const region = page.getByRole('region', { name: basename(dir) });
	await expect(region.getByText(/main didn't reach origin: .*closed for today/)).toBeVisible();

	// Refused again, the new reason shows; taken, it goes.
	await page.goto(href);
	remote.refuse('still closed');
	await failed.getByRole('button', { name: 'Push again to origin' }).click();
	await expect(failed).toContainText('still closed');
	expect(remote.head('main')).toBe('');
	remote.refuse('');
	await failed.getByRole('button', { name: 'Push again to origin' }).click();
	await expect(failed).toHaveCount(0);
	expect(remote.head('main')).toBe(git('rev-parse', 'main').trim());
	await page.goto('/local');
	await expect(region).toBeVisible();
	await expect(region.getByText(/didn't reach/)).toHaveCount(0);
});
