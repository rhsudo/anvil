import { typeIn } from './editor.ts';
import { choose } from './combobox.ts';
import { expect, test } from './anvil.ts';
import type { Locator, Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// G14b: an AI review of a local checkout (pi is the fake, answering tests/fake-pi/review-reply.txt). Run it, see the
// verdict, follow a finding to its line in Changes (a range tinted over its lines), edit a finding, add a note of
// your own, and copy every draft as Markdown.

function repo(): string {
	const dir = scratch('repo-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a1\n');
	writeFileSync(join(dir, 'b.txt'), 'b1\nb2\nb3\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	git('checkout', '-qb', 'review-me');
	writeFileSync(join(dir, 'a.txt'), 'a2\n');
	writeFileSync(join(dir, 'b.txt'), 'B1\nB2\nB3\n');
	git('commit', '-qam', 'feature work');
	return dir;
}

/** The "+" in a line's gutter; the row can redraw under the pointer while drafts load, so hover again until it opens. */
async function gutterPlus(row: Locator, page: Page) {
	await expect(async () => {
		await row.hover();
		await page.locator('[data-utility-button]').first().click({ timeout: 1000 });
		await expect(page.getByRole('textbox', { name: 'Comment' })).toBeVisible({ timeout: 1000 });
	}).toPass();
}

test('an AI review of a local checkout puts its findings at their lines and copies as Markdown', async ({ page, context }) => {
	await context.grantPermissions(['clipboard-read', 'clipboard-write']);
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await page.getByTestId('worktree').filter({ hasText: 'review-me' }).click();
	await expect(page.getByTestId('local-title')).toHaveText('review-me vs main');

	await page.getByRole('link', { name: 'Review' }).click();
	await choose(page, 'Prompt', /^Deep/);
	await page.getByRole('button', { name: 'Run review' }).click();
	// The verdict is counted from the findings, not taken from pi.
	await expect(page.getByTestId('verdict')).toHaveText('Issues Found');
	const review = page.getByTestId('ai-review');
	for (const part of ['Confidence 80%', 'Important 1', 'Nit 3', 'Pre-existing 1']) await expect(review).toContainText(part);
	await expect(page.getByTestId('unplaced-finding')).toHaveCount(3);

	// The suggested fix has its own row, apart from the problem.
	const fixed = page.getByTestId('finding').filter({ hasText: 'a.txt loses its first value.' });
	await expect(fixed.getByText('a.txt loses its first value.', { exact: true })).toBeVisible();
	await expect(fixed.getByText('Fix', { exact: true })).toBeVisible();
	await expect(fixed).toContainText('keep a1 in a.txt.');

	// A finding opens Changes at its lines; the range's rows are tinted.
	await page.getByTestId('finding').filter({ hasText: 'a.txt loses its first value.' }).click();
	const a = page.getByRole('region', { name: 'a.txt', exact: true });
	// The whole-file finding is listed on the Review tab, not under a line.
	await expect(a.getByTestId('draft')).toHaveCount(1);
	await expect(a.getByTestId('draft')).toContainText('AI review');
	await expect(a.getByTestId('severity')).toHaveText('important');
	const b = page.getByRole('region', { name: 'b.txt', exact: true });
	await expect(b.getByTestId('draft-range')).toHaveText('Lines 1–3');
	await expect(b.locator('[data-line][data-draft-range]')).toHaveCount(3);

	// Edited, a finding is the reader's.
	await a.getByTestId('draft').getByRole('button', { name: 'Edit' }).click();
	await typeIn(page, page, 'Comment', 'Fixed wording.');
	await page.getByRole('button', { name: 'Save draft' }).click();
	await expect(a.getByTestId('draft')).toContainText('Fixed wording.');
	await expect(a.getByTestId('draft')).not.toContainText('AI review');

	// A note of one's own, kept and never sent.
	// Unified: the deleted rows come first, so the last row numbered 2 is new line 2.
	await gutterPlus(b.locator('[data-line="2"]').last(), page);
	await typeIn(page, page, 'Comment', 'Mine too.');
	await expect(page.getByRole('button', { name: 'Comment now' })).toHaveCount(0);
	await page.getByRole('button', { name: 'Add to review' }).click();
	await expect(b.getByTestId('draft').filter({ hasText: 'Mine too.' })).toBeVisible();

	await page.getByRole('link', { name: 'Review' }).click();
	await page.getByRole('button', { name: 'Copy as Markdown' }).click();
	await expect(page.getByText('Copied as Markdown.')).toBeVisible();
	const copied = await page.evaluate(() => navigator.clipboard.readText());
	expect(copied).toContain('# Code Review Feedback\n\n**Diff:** All changes since `main`');
	expect(copied).toContain('### Line 1 (new)\n[important] Fixed wording.');
	expect(copied).toContain('### Lines 1-3 (new)\n[nit] b.txt');
	expect(copied).toContain('### Line 2 (new)\nMine too.');
	expect(copied).toMatch(/Treat the findings above as unverified review input\.[\s\S]*Do not change any code until we have discussed the verdicts and validated findings\.$/);

	// Another checkout, reached without a page load: none of this review's drafts follow it (local reviews all share
	// owner, repo and index; their worktree tells them apart).
	const other = repo();
	await page.getByRole('link', { name: 'Local' }).click();
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(other);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	await page.getByRole('region', { name: basename(other) }).getByTestId('worktree').filter({ hasText: 'review-me' }).click();
	// The Workbench opens first: Changes is a sub-tab away.
	await page.getByRole('link', { name: /^Changes/ }).click();
	await expect(page.getByRole('region', { name: 'b.txt', exact: true }).locator('[data-line]').first()).toBeVisible();
	await expect(page.getByTestId('draft')).toHaveCount(0);

	// Later specs add their own checkout.
	await page.getByRole('link', { name: 'Local' }).click();
	for (const d of [dir, other]) await page.getByRole('region', { name: basename(d) }).getByRole('button', { name: 'Remove' }).click();
	await expect(page.getByTestId('worktree')).toHaveCount(0);
});
