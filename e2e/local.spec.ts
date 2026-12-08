import { expect, test } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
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

test('a local checkout is reviewed without Forgejo, mode by mode, with its chat beside the diff', async ({ page }) => {
	const dir = repo();
	await page.goto('/local');
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const row = page.getByTestId('worktree').filter({ hasText: 'feature' });
	await expect(row).toBeVisible();

	// Choose folder… adds what the system dialog returns (stood in for here: the dialog itself is the OS's).
	await page.getByRole('button', { name: 'Remove' }).click();
	await expect(row).toHaveCount(0);
	await page.route('**/PickFolder', (route) => route.fulfill({ json: { path: dir } }));
	await page.getByRole('button', { name: 'Choose folder…' }).click();
	await expect(row).toContainText('1 unpushed · 3 uncommitted');
	await row.click();

	await expect(page.getByTestId('local-title')).toHaveText('feature vs main');
	const files = page.getByTestId('diff-scroller').locator('section');
	await expect(files).toHaveCount(4);
	for (const f of ['a.txt', 'b.txt', 'u.txt', '.env']) await expect(page.getByRole('region', { name: f, exact: true })).toBeVisible();

	await page.getByLabel('Compare mode').selectOption('committed');
	await expect(page.getByTestId('local-title')).toHaveText('feature vs main (committed)');
	await expect(files).toHaveCount(1);
	await page.getByLabel('Compare mode').selectOption('uncommitted');
	await expect(page.getByTestId('local-title')).toHaveText('Uncommitted on feature');
	await expect(files).toHaveCount(3);

	// The review has its own tab, named branch · folder, and the tab returns to it as it was last left (this mode).
	const tabs = page.getByRole('tablist', { name: 'Open tabs' });
	await expect(tabs.getByRole('tab', { name: `feature · ${basename(dir)}` })).toHaveCount(1);
	await page.getByRole('link', { name: 'Local', exact: true }).click();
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

	// The worktree's chat, beside the diff: it says what pi knows, never the secret file.
	await page.getByRole('button', { name: 'Chat' }).click();
	const panel = page.getByTestId('side-panel');
	await expect(panel.getByTestId('chat-knows')).toHaveText('Knows: Uncommitted vs HEAD · 3 files · .env left out');
	await expect(page.getByTestId('diff-scroller')).toBeVisible();
	await panel.getByLabel('Message').fill('What changed?');
	await panel.getByLabel('Message').press('Enter');
	await expect(panel.getByTestId('turn').nth(1)).toHaveAttribute('data-state', 'done');

	// Another mode moves the review on: the chat offers to catch up.
	await page.getByLabel('Compare mode').selectOption('all');
	await expect(panel.getByRole('button', { name: 'Update chat context' })).toBeVisible();
	await panel.getByRole('button', { name: 'Update chat context' }).click();
	await expect(panel.getByTestId('chat-knows')).toHaveText('Knows: All changes vs main · 4 files · .env left out');
	await expect(panel.getByRole('button', { name: 'Update chat context' })).toHaveCount(0);
});

test("a local review's tab keeps no one-off terminal and needs a folder", async ({ page }) => {
	const dir = repo();
	await page.goto('/local');
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await expect(page.getByRole('region', { name: basename(dir), exact: true })).toBeVisible();
	const tabs = page.getByRole('tablist', { name: 'Open tabs' });

	// The terminal page's Collapse arrives with `terminal`; the tab returns without it.
	await page.goto(`/local/review?path=${encodeURIComponent(dir)}&terminal=gone`);
	await expect(page.getByTestId('local-title')).toHaveText('feature vs main');
	await page.getByRole('link', { name: 'Local', exact: true }).click();
	await tabs.getByRole('tab', { name: `feature · ${basename(dir)}` }).click();
	await expect(page.getByTestId('local-title')).toHaveText('feature vs main');
	expect(new URL(page.url()).searchParams.has('terminal')).toBe(false);

	// No folder, no tab.
	await page.goto('/local/review');
	await expect(page.getByRole('alert')).toBeVisible();
	await expect(tabs.getByRole('tab')).toHaveCount(1);
});
