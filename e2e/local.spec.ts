import { choose } from './combobox.ts';
import { expect, test } from './anvil.ts';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { agents, ok, start } from './phone.ts';
import { scratch } from './scratch.ts';

// G14: a local checkout reviewed with no Forgejo sign-in. Add the repository, open its branch (All changes), switch to
// Uncommitted, mark a file viewed, see a change on disk announced, and chat with pi (the fake) beside the diff.

/** A secret-looking value, built at run time so no scanner flags this file. */
const secret = ['AK', 'IA', 'Q'.repeat(16)].join('');

function repo(): string {
	const dir = scratch('repo-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	// The reader's global ignores must not change what the test sees.
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a1\n');
	writeFileSync(join(dir, 'b.txt'), 'b1\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	git('checkout', '-qb', 'feature');
	writeFileSync(join(dir, 'a.txt'), 'a2\n');
	git('commit', '-qam', 'feature work');
	writeFileSync(join(dir, 'b.txt'), 'b2\n');
	writeFileSync(join(dir, 'u.txt'), 'untracked\n');
	writeFileSync(join(dir, '.env'), `KEY=${secret}\n`);
	return dir;
}

test('a local checkout is reviewed without Forgejo, mode by mode', async ({ page }) => {
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const row = page.getByTestId('worktree').filter({ hasText: 'feature' });
	await expect(row).toBeVisible();

	// Choose folder… adds what the system dialog returns (stood in for here: the dialog itself is the OS's).
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Remove' }).click();
	await expect(row).toHaveCount(0);
	await page.route('**/PickFolder', (route) => route.fulfill({ json: { path: dir } }));
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByRole('button', { name: 'Choose folder…' }).click();
	await expect(row).toContainText('1 unpushed · 3 uncommitted');
	await row.click();

	await expect(page.getByTestId('local-title')).toHaveText('feature vs main');
	// Changes opens first.
	await expect(page.getByRole('link', { name: /^Changes/ })).toHaveAttribute('aria-current', 'page');
	const files = page.getByTestId('diff-scroller').locator('section');
	await expect(files).toHaveCount(4);
	for (const f of ['a.txt', 'b.txt', 'u.txt', '.env']) await expect(page.getByRole('region', { name: f, exact: true })).toBeVisible();

	await choose(page, 'Compare mode', 'Committed');
	await expect(page.getByTestId('local-title')).toHaveText('feature vs main (committed)');
	await expect(files).toHaveCount(1);
	await choose(page, 'Compare mode', 'Uncommitted');
	await expect(page.getByTestId('local-title')).toHaveText('Uncommitted on feature');
	await expect(files).toHaveCount(3);

	// The review has its own tab, named branch · folder, and the tab returns to it as it was last left (this mode).
	const tabs = page.getByRole('tablist', { name: 'Open tabs' });
	await expect(tabs.getByRole('tab', { name: `feature · ${basename(dir)}` })).toHaveCount(1);
	await page.getByRole('button', { name: 'New tab' }).click();
	await page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Local', exact: true }).click();
	await tabs.getByRole('tab', { name: `feature · ${basename(dir)}` }).click();
	await expect(page.getByTestId('local-title')).toHaveText('Uncommitted on feature');
	await expect(files).toHaveCount(3);
	await expect(page.getByRole('region', { name: 'a.txt', exact: true })).toHaveCount(0);

	// Viewed needs no account; it holds over a reload.
	await Promise.all([page.waitForResponse(/SetViewed/), page.getByLabel('Viewed b.txt').check()]);
	await page.reload();
	await expect(page.getByLabel('Viewed b.txt')).toBeChecked();

	// A change on disk is announced, not applied under the reader; Refresh reads it.
	writeFileSync(join(dir, 'c.txt'), 'new on disk\n');
	await page.evaluate(() => dispatchEvent(new Event('focus')));
	await expect(page.getByText('Files changed on disk.')).toBeVisible();
	await page.getByRole('button', { name: 'Refresh' }).click();
	await expect(files).toHaveCount(4);

	// All changes: the branch against its base, with what is uncommitted.
	await choose(page, 'Compare mode', 'All changes');
	await expect(page.getByTestId('local-title')).toHaveText('feature vs main');
	await expect(files).toHaveCount(5);
});

test("a local review's tab keeps no one-off terminal, and a review without a folder says so", async ({ page }) => {
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByRole('region', { name: basename(dir), exact: true })).toBeVisible();
	const tabs = page.getByRole('tablist', { name: 'Open tabs' });

	// The terminal page's Collapse arrives with `terminal`; the tab returns without it.
	await page.goto(`/local/review?path=${encodeURIComponent(dir)}&terminal=gone`);
	await expect(page.getByTestId('local-title')).toHaveText('feature vs main');
	await page.getByRole('button', { name: 'New tab' }).click();
	await page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Local', exact: true }).click();
	// On Local before the tab is clicked: clicked while the review still shows, it would stay at the address it has.
	await expect(page).toHaveURL(/\/local$/);
	await tabs.getByRole('tab', { name: `feature · ${basename(dir)}` }).click();
	await expect(page.getByTestId('local-title')).toHaveText('feature vs main');
	expect(new URL(page.url()).searchParams.has('terminal')).toBe(false);

	// No folder: the page says so, in the tab showing.
	await page.goto('/local/review');
	await expect(page.getByRole('alert')).toBeVisible();
	await expect(tabs.getByRole('tab', { selected: true })).toHaveText('Local review');
});

test('a comment on a local review is posted to the inbox', async ({ page }) => {
	const dir = repo();
	await agents(page);
	const session = await start(page, dir, { prompt: 'inbox-local' });
	const pr = { local: { path: dir, mode: 'uncommitted', base: '' } };
	await ok(page, 'PrService/SaveDraft', { pr, draft: { path: 'b.txt', side: 'after', line: 1, body: 'Why two?' } });
	await page.goto(`/local/review?path=${encodeURIComponent(dir)}&mode=uncommitted&tab=changes`);
	const under = page.locator('[data-testid="line-comments"][data-spot="after:1"]').filter({ hasText: /Why two|Posted/ });
	const draft = under.getByTestId('draft');
	const post = draft.getByRole('button', { name: 'Post to inbox' });

	// One that fails says so on the comment, which stays.
	await page.route('**/*PrService/PostDraftToInbox', (route) => route.abort(), { times: 1 });
	await post.click();
	await expect(draft.getByRole('alert')).toBeVisible();

	// On its way, it can't be pressed again.
	let go = () => {};
	await page.route('**/*PrService/PostDraftToInbox', async (route) => {
		await new Promise<void>((done) => (go = done));
		await route.continue();
	});
	await post.click();
	await expect(draft.getByRole('button', { name: 'Posting…' })).toBeDisabled();
	go();
	const posted = under.getByTestId('posted');
	await expect(posted).toContainText('Posted to the inbox for inbox-local');
	await expect(draft).toHaveCount(0);

	// The thread has the place, the code and the words, and tags the session.
	await posted.getByRole('link', { name: 'Open the thread' }).click();
	await expect(page).toHaveURL(/\/inbox\?thread=/);
	const main = page.getByRole('main');
	for (const text of ['Comment on b.txt:1', 'b2', 'Why two?']) await expect(main.getByText(text, { exact: true }).first()).toBeVisible();
	await expect(main).toContainText('@inbox-local');
	await ok(page, 'TerminalService/StopTerminal', { id: session });
});
