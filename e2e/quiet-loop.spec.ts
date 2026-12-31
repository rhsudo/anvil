// The "nothing set up" guard's by-hand twin (goal "AI off", group 4): with no forge and no model, Quiet
// mode on, an issue goes the whole way by hand. New issue saved, Start work (a shell), an edit in the workbench, a
// commit in the shell, a Local PR whose own workflow passes as local checks, a review comment, the merge. The issue
// is then closed (Done) and off the queue, and no page on the way shows AI.
import { expect, test } from './anvil.ts';
import { showsNoAi } from './ai-free.ts';
import { toSessionPage } from './dock.ts';
import { api, say } from './goal.ts';
import { typeIn } from './editor.ts';
import { scratch } from './scratch.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';

// Local checks need `act` and `docker` on Anvil's PATH: the fakes replay the head's `.fake-act` (as local-only.spec.ts).
// pi and its folder point nowhere, so no model is set up (Settings reads the models from pi's folder, not pi).
test.use({
	// A stalled click fails at its line instead of at the test's end.
	actionTimeout: 30_000,
	serverEnv: {
		PATH: `${join(import.meta.dirname, '../tests/fake-act')}:${process.env.PATH}`,
		ANVIL_PI: join(import.meta.dirname, 'no-such-cli'),
		ANVIL_PI_DIR: join(import.meta.dirname, 'no-such-folder')
	}
});

const WORKFLOW = 'on: pull_request\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make\n';
const PASSES = [
	'{"job":"CI/build  ","step":"Run make","msg":"✅  Success - Run make","stepResult":"success"}',
	'{"job":"CI/build  ","msg":"🏁  Job succeeded","jobResult":"success"}'
].join('\n');
const TITLE = 'Tidy the notes';

/** A repository with `a.txt`, its workflow and a passing `.fake-act` on main, committed as the local identity. */
function repo(): string {
	const dir = scratch('loop-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	git('config', 'user.email', 't@example.com');
	git('config', 'user.name', 'T');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	mkdirSync(join(dir, '.github/workflows'), { recursive: true });
	writeFileSync(join(dir, '.github/workflows/ci.yml'), WORKFLOW);
	writeFileSync(join(dir, '.fake-act'), PASSES);
	git('add', '.');
	git('commit', '-qm', 'base');
	return dir;
}

/** Goes to `url` in Quiet mode, waits for `ready`, then checks the page shows no AI. */
async function visit(page: Page, url: string, ready: () => Promise<void>) {
	await page.goto(url);
	await expect(page.getByTestId('mode-toggle')).toHaveText('QUIET MODE');
	await ready();
	await showsNoAi(page, url);
}

test('in Quiet mode with nothing set up, an issue goes by hand from New issue to a merged Local PR, and closes', async ({ page }) => {
	test.setTimeout(300_000);
	const errors: string[] = [];
	// The workbench's teardown rejects its pending calls with VS Code's Canceled as the page is left: a cancellation,
	// which VS Code itself ignores. Any other error fails the test.
	page.on('pageerror', (e) => e.name !== 'Canceled' && errors.push(e.message));
	const dir = repo();
	let shell = '';
	try {
		// Nothing is set up: no forge, no model.
		await page.goto('/');
		await expect(page.getByTestId('adapter-forgejo')).toContainText('Not set up');
		await expect(page.getByTestId('adapter-models')).toContainText('Off');
		// Quiet mode, from the status bar.
		const toggle = page.getByTestId('mode-toggle');
		await expect(toggle).toHaveText('ASSISTANT MODE');
		await toggle.click();
		await page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ }).click();
		await expect(toggle).toHaveText('QUIET MODE');
		await showsNoAi(page, 'Settings');

		// 1. New issue, saved as written.
		await visit(page, '/local', () => expect(page.getByRole('button', { name: '+ Repository' })).toBeVisible());
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		const region = page.getByRole('region', { name: basename(dir), exact: true });
		await expect(region.getByTestId('worktree')).toBeVisible();
		await showsNoAi(page, '/local');
		await region.getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
		await page.getByRole('group', { name: 'Type' }).getByRole('button', { name: 'Bug' }).click();
		await page.getByTestId('editor').locator('.monaco-editor').click();
		await page.keyboard.type('The notes file needs a second line.');
		await page.getByLabel('Title').fill(TITLE);
		await showsNoAi(page, 'New issue');
		await page.getByRole('button', { name: 'Save as written' }).click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		const issueId = new URL(page.url()).searchParams.get('id')!;
		const issuePage = page.url();
		await expect(page.getByRole('heading', { name: TITLE })).toBeVisible();
		await showsNoAi(page, 'the issue page');

		// Queued, so "off the queue" means something; then 2. Start work: a worktree on a new branch, a shell there.
		// An issue the reader wrote is ready for work from the start.
		await expect(page.getByText('Ready for work: you created it')).toBeVisible();
		// The queue takes a bug as a one-shot, which Quiet mode doesn't offer on the page.
		expect((await api(page, 'WorkService/AddWork', { issueId, oneShot: true })).ok()).toBe(true);
		await page.reload();
		await expect(page.getByTestId('queued')).toBeVisible();
		// The issue state's own "Start work" only sets the state; this one makes the worktree.
		await page.getByTitle('A worktree on a new branch for this issue, with a shell there').click();
		shell = await toSessionPage(page);
		await showsNoAi(page, 'the shell session');
		await visit(page, '/work', () => expect(page.getByTestId('work-item').filter({ hasText: TITLE })).toBeVisible());

		// The worktree and its branch, as git lists them.
		const list = execFileSync('git', ['worktree', 'list', '--porcelain'], { cwd: dir, encoding: 'utf8' }).split('\n\n');
		const entry = list.map((e) => e.trim()).find((e) => e && !e.startsWith(`worktree ${dir}\n`))!;
		const worktree = entry.match(/^worktree (.+)$/m)![1];
		const branch = entry.match(/^branch refs\/heads\/(.+)$/m)![1];

		// 3. An edit in the workbench, saved to the worktree's disk.
		await visit(page, `/local/review?path=${encodeURIComponent(worktree)}&tab=workbench`, () =>
			expect(page.getByTestId('workbench').getByTestId('workbench-skeleton')).toBeHidden({ timeout: 90_000 })
		);
		const wb = page.frameLocator('iframe[title="Workbench"]');
		await expect(wb.getByRole('treeitem', { name: 'a.txt' })).toBeVisible({ timeout: 30_000 });
		// In Quiet mode the workbench has no chat and no Copilot.
		await expect(wb.getByRole('tab', { name: /\b(Chat|Copilot)\b/ })).toHaveCount(0);
		await expect(wb.getByRole('button', { name: /\b(Chat|Copilot)\b/ })).toHaveCount(0);
		await page.keyboard.press('F1');
		await wb.locator('.quick-input-widget input').fill('>Chat: Open Chat');
		// Longer than the list takes to offer it outside Quiet mode.
		await page.waitForTimeout(3000);
		await expect(wb.locator('.quick-input-list')).toBeVisible();
		await expect(wb.locator('.quick-input-list')).not.toContainText('Open Chat');
		await page.keyboard.press('Escape');
		await wb.getByRole('treeitem', { name: 'a.txt' }).dblclick();
		const lines = wb.locator('.editor-instance .view-lines');
		await expect(lines).toContainText('a', { timeout: 30_000 });
		await lines.click();
		await page.keyboard.press('ControlOrMeta+End');
		await page.keyboard.type('b');
		await page.keyboard.press('ControlOrMeta+s');
		await expect.poll(() => readFileSync(join(worktree, 'a.txt'), 'utf8'), { timeout: 15_000 }).toBe('a\nb');

		// 4. The commit, typed in the shell.
		await visit(page, `/local/terminal?id=${encodeURIComponent(shell)}`, () => expect(page.getByTestId('terminal')).toBeVisible());
		await say(page, 'git commit -qam "Edit the notes"');
		const head = () => execFileSync('git', ['log', '-1', '--format=%s'], { cwd: worktree, encoding: 'utf8' }).trim();
		await expect.poll(head, { timeout: 30_000 }).toBe('Edit the notes');

		// 5. A Local PR from the branch, linked to the issue by itself.
		await visit(page, '/local', () => expect(region.getByTestId('worktree').first()).toBeVisible());
		await page.getByRole('button', { name: /^Open PR in / }).click();
		const form = page.getByRole('form', { name: /^Open a Local PR/ });
		await form.getByLabel('Head branch').fill(branch);
		await expect(form.getByLabel('Base branch')).toHaveValue('main');
		await form.getByLabel('Title').fill(TITLE);
		await form.getByRole('button', { name: 'Open PR' }).click();
		await expect(page.getByRole('heading', { level: 1 })).toHaveText(TITLE);
		const prPage = page.url();
		await showsNoAi(page, 'the PR summary');

		// 6. Its own workflow passes as a local check.
		await page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Checks/ }).click();
		const check = page.getByTestId('checks-list').getByTestId('check-row').filter({ hasText: 'build' });
		await expect(check).toHaveAttribute('data-state', 'passed', { timeout: 30_000 });
		await showsNoAi(page, 'the PR checks');

		// 7. A review comment by hand, on the new line, sent with an approval.
		await page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Changes/ }).click();
		const diff = page.getByTestId('changes-diff');
		await diff.locator('[data-line="2"]').first().hover();
		await diff.locator('[data-utility-button]').first().click();
		await typeIn(page, page, 'Comment', 'Good: the notes read better.');
		await page.getByRole('button', { name: 'Add to review' }).click();
		await expect(diff.getByTestId('draft')).toContainText('Good: the notes read better.');
		await showsNoAi(page, 'the PR changes');
		await page.getByTestId('review-button').click();
		await page.getByRole('radio', { name: /Approve/ }).check();
		await page.getByRole('button', { name: 'Submit review' }).click();
		await expect(page.getByRole('status').filter({ hasText: 'Review posted' })).toBeVisible();

		// 8. The merge.
		await page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Summary/ }).click();
		const side = page.getByTestId('pr-sidebar');
		await expect(side.getByRole('button', { name: 'Merge', exact: true })).toBeEnabled({ timeout: 15_000 });
		await side.getByRole('button', { name: 'Merge', exact: true }).click();
		await page.getByRole('dialog', { name: /^Merge #/ }).getByRole('button', { name: 'Confirm merge' }).click();
		await expect(page.getByTestId('pr-state')).toHaveText('merged');
		await showsNoAi(page, 'the merged PR');
		expect(execFileSync('git', ['show', 'main:a.txt'], { cwd: dir, encoding: 'utf8' })).toBe('a\nb');

		// Closed by the merge itself: off the queue within 10s, well before the PR watcher's next look (every 60s),
		// and closed as GetIssue reads it, all before the issue's page (which would check its links) opens again.
		await visit(page, '/work', () => expect(page.getByTestId('work-repository').or(page.getByText('Nothing queued')).first()).toBeVisible());
		await expect(page.getByTestId('work-item').filter({ hasText: TITLE })).toHaveCount(0, { timeout: 10_000 });
		const got = await (await api(page, 'IssueService/GetIssue', { id: issueId })).json();
		expect(got.issue.state).toBe('closed');
		await visit(page, issuePage, () => expect(page.getByRole('heading', { name: TITLE })).toBeVisible());
		await expect(page.getByTestId('issue-state')).toHaveText('closed');
		await expect(page.getByTestId('issue-link')).toHaveText('Local PR#1');
		await visit(page, prPage, () => expect(page.getByTestId('pr-state')).toHaveText('merged'));
		expect(errors).toEqual([]);
	} finally {
		await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
		if (shell) {
			await api(page, 'TerminalService/StopTerminal', { id: shell });
			await api(page, 'TerminalService/DismissTerminal', { id: shell });
		}
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});
