// A repository's saved check commands on the Checks tab, on a computer: of Local changes and of a Local PR. They run
// through the fake act (tests/fake-act), which runs each command in the clone.
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from './anvil.ts';
import { ok } from './phone.ts';
import { scratch } from './scratch.ts';

test.use({ serverEnv: { PATH: `${join(import.meta.dirname, '../tests/fake-act')}:${process.env.PATH}` } });

/** A repository on main with a `feature` branch one commit ahead, added to Anvil. */
async function repo(page: Page) {
	const dir = scratch('check-commands-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir, encoding: 'utf8' });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a1\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	git('checkout', '-qb', 'feature');
	writeFileSync(join(dir, 'a.txt'), 'a2\n');
	git('commit', '-qam', 'feature');
	git('checkout', '-q', 'main');
	await ok(page, 'LocalService/AddRepo', { path: dir });
	return { dir, git };
}
const openPr = (page: Page, path: string) => ok(page, 'LocalService/CreateLocalPr', { path, head: 'feature', base: 'main', title: 'Feature' });
const changes = (dir: string) => `/local/review?path=${encodeURIComponent(dir)}&tab=checks`;
const pr = (dir: string, tab = 'checks') => `/local/pr?path=${encodeURIComponent(dir)}&n=1&tab=${tab}`;

const box = (page: Page) => page.getByTestId('check-commands');
const saved = (page: Page) => box(page).getByRole('list', { name: 'Saved commands' }).getByRole('listitem');
const press = (page: Page, name: string) => box(page).getByRole('button', { name, exact: true }).click();
async function type(page: Page, name: string, command: string) {
	await page.getByLabel('Name', { exact: true }).fill(name);
	await page.getByLabel('Command line').fill(command);
}
async function add(page: Page, name: string, command: string) {
	await press(page, 'Add command');
	await type(page, name, command);
	await press(page, 'Save');
}

test('commands are added, edited, reordered and removed on the Checks tab', async ({ page }) => {
	const { dir, git } = await repo(page);
	await page.goto(changes(dir));
	await add(page, 'Tests', 'echo tested');
	await expect(saved(page)).toContainText(['Tests']);
	await add(page, 'Lint', 'echo linted');
	await expect(saved(page)).toContainText(['Tests', 'Lint']);

	// A refused save says why and keeps what was typed.
	await press(page, 'Add command');
	await type(page, 'Lint', 'echo twice');
	// Below two commands at a laptop's size, the whole form shows.
	await expect(box(page).getByRole('button', { name: 'Save' })).toBeInViewport({ ratio: 1 });
	await press(page, 'Save');
	await expect(box(page).getByRole('alert')).toHaveText('Not saved: Two commands are named "Lint".');
	await expect(page.getByLabel('Name', { exact: true })).toHaveValue('Lint');
	await expect(page.getByLabel('Command line')).toHaveValue('echo twice');
	await page.getByLabel('Name', { exact: true }).fill('Build');
	await page.getByLabel('Name', { exact: true }).press('Enter');
	await expect(saved(page)).toContainText(['Tests', 'Lint', 'Build']);
	await expect(box(page).getByRole('alert')).toHaveCount(0);

	// One after the other, without waiting: each move starts from what the one before saved.
	await press(page, 'Move Build up');
	await press(page, 'Move Build up');
	await expect(saved(page)).toContainText(['Build', 'Tests', 'Lint']);
	await expect(box(page).getByRole('button', { name: 'Move Build up' })).toBeDisabled();
	await press(page, 'Move Build down');
	await expect(saved(page)).toContainText(['Tests', 'Build', 'Lint']);

	// Changed somewhere else while the form was open: refused once, then saved on the list that is there now.
	await press(page, 'Edit Build');
	await type(page, 'Build it', 'echo built');
	const list = [{ name: 'Tests', command: 'echo tested' }, { name: 'Build', command: 'echo twice' }, { name: 'Lint', command: 'echo linted' }];
	await ok(page, 'LocalService/SaveCheckCommands', { path: dir, was: list, commands: list.slice(0, 2) });
	await press(page, 'Save');
	await expect(box(page).getByRole('alert')).toContainText('the commands were changed somewhere else meanwhile');
	await expect(page.getByLabel('Command line')).toHaveValue('echo built');
	await expect(saved(page)).toHaveCount(2);
	await press(page, 'Save');
	await expect(saved(page)).toContainText(['Build it']);
	await expect(saved(page)).toHaveCount(2);
	await press(page, 'Move Build it up');
	await expect(saved(page)).toContainText(['Build it', 'Tests']);

	// They are the repository's: its Local PR has them, after a new load, and runs them in order.
	await openPr(page, dir);
	await page.goto(pr(dir));
	await expect(saved(page)).toContainText(['echo built', 'echo tested']);
	const steps = page.getByTestId('check-steps').getByRole('listitem');
	await expect(steps.filter({ hasText: /Build it|Tests/ })).toContainText(['Build it', 'Tests'], { timeout: 30_000 });
	await expect(page.getByTestId('check-row')).toHaveAttribute('data-state', 'passed', { timeout: 30_000 });
	await press(page, 'Remove Tests');
	await expect(saved(page)).toHaveCount(1);

	// Nothing of them is in the repository.
	expect(git('status', '--porcelain')).toBe('');
	expect(git('log', '--all', '--format=%s').trim().split('\n')).toEqual(['feature', 'base']);

	// With CI files they aren't used, which the tab says, and can still be changed.
	mkdirSync(join(dir, '.github/workflows'), { recursive: true });
	writeFileSync(join(dir, '.github/workflows/ci.yml'), 'on: pull_request\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make\n');
	await page.goto(changes(dir));
	await expect(box(page)).toContainText("Not used here: the repository's CI files (.forgejo/workflows or .github/workflows) run instead.");
	await press(page, 'Edit Build it');
	await type(page, 'Build', 'make');
	await press(page, 'Save');
	await expect(saved(page)).toContainText(['make']);
	await press(page, 'Remove Build');
	await expect(saved(page)).toHaveCount(0);
});

test('a repository with no checks is encouraged to add some', async ({ page }) => {
	const { dir, git } = await repo(page);
	await openPr(page, dir);
	for (const url of [changes(dir), pr(dir)]) {
		await page.goto(url);
		await expect(box(page).getByRole('heading')).toHaveText('No checks are set up');
		await expect(box(page)).toContainText('Recommended: add CI files in .forgejo/workflows or .github/workflows.');
		await expect(box(page)).toContainText('Or add a command');
		await expect(box(page)).toContainText('.forgejo/Dockerfile or .github/Dockerfile');
		await expect(box(page).getByRole('button', { name: 'Add command' })).toBeVisible();
		await page.getByRole('button', { name: 'Run checks' }).click();
		await expect(page.getByTestId('checks').getByRole('alert')).toHaveText('No checks are set up: there is nothing to run.');
	}
	// As long as a new head takes to be seen (10 s) and a run to show: nothing ran, and the merge isn't held.
	await page.waitForTimeout(12_000);
	await page.reload();
	await expect(box(page).getByRole('heading')).toHaveText('No checks are set up');
	await expect(page.getByTestId('check-row')).toHaveCount(0);
	// Its one other condition, an approval, is met.
	await ok(page, 'PrService/SubmitReview', { pr: { local: { path: dir }, index: 1 }, event: 'approve', body: '', headSha: git('rev-parse', 'feature').trim() });
	await page.goto(pr(dir, 'summary'));
	await expect(page.getByTestId('pr-sidebar').getByRole('button', { name: 'Merge', exact: true })).toBeEnabled({ timeout: 10_000 });
	await page.goto(pr(dir));
	await add(page, 'Tests', 'echo tested');
	await expect(box(page).getByRole('heading')).toHaveText('Commands');
	await expect(page.getByTestId('check-row')).toHaveAttribute('data-state', 'passed', { timeout: 30_000 });
});
