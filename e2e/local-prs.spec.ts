import { expect, test } from './anvil.ts';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { scratch } from './scratch.ts';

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
