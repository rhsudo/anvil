import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// New issue (goals/new-issue): the problem is written in Monaco on the Local tab and a New issue session starts. The
// fake CLI proposes through Anvil's /mcp as a real one would; the proposal waits beside the terminal, and the
// reader's comments and decision come back to the agent as Plannotator-style feedback.

const fake = `node ${join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs')}`;

function repo(): string {
	const dir = scratch('issue-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	return dir;
}

async function setCommands(page: Page, command: string) {
	await page.goto('/');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
}

const screen = (page: Page) => page.getByTestId('terminal').locator('.xterm-rows');

async function say(page: Page, text: string) {
	await page.getByTestId('terminal').click();
	await page.keyboard.type(text);
	await page.keyboard.press('Enter');
}

const ids: string[] = [];

async function newIssue(page: Page, dir: string, problem: string, start: string) {
	await page.goto('/local');
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
	await page.getByTestId('editor').locator('.monaco-editor').click();
	await page.keyboard.type(problem);
	await page.getByRole('button', { name: start }).click();
	await expect(page).toHaveURL(/\/local\/terminal\?id=/);
	ids.push(new URL(page.url()).searchParams.get('id')!);
	await expect(screen(page)).toContainText('Use the new-issue skill');
	await expect(screen(page)).toContainText('ready');
}

/** Selects from `from` to the end of `to` in the proposal (across paragraphs too), as a reader dragging would. */
async function select(page: Page, from: string, to = from) {
	await page.getByTestId('proposal-body').evaluate(
		(body, [from, to]) => {
			const find = (word: string): [Text, number] => {
				const walk = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
				while (walk.nextNode()) {
					const n = walk.currentNode as Text;
					const at = n.data.indexOf(word);
					if (at >= 0) return [n, at];
				}
				throw new Error(`no ${word}`);
			};
			const [a, i] = find(from);
			const [b, j] = find(to);
			const r = document.createRange();
			r.setStart(a, i);
			r.setEnd(b, j + to.length);
			getSelection()!.removeAllRanges();
			getSelection()!.addRange(r);
		},
		[from, to]
	);
}

const highlighted = (page: Page) => page.evaluate(() => CSS.highlights.get('anvil-annotation')?.size ?? 0);

const api = (page: Page, method: string, data: object) => page.request.post(`/api/anvil.v1.${method}`, { data });

test('a New issue session proposes; the reader comments, denies, then approves with feedback', async ({ page }) => {
	test.setTimeout(90_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	const dir = repo();
	try {
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add' }).click();
		await expect(page.getByTestId('worktree').filter({ hasText: 'main' })).toBeVisible();

		await newIssue(page, dir, 'Reviews of big PRs are slow', 'Start with Claude Code');
		await expect(screen(page)).toContainText('Reviews of big PRs are slow');
		const review = page.getByRole('region', { name: 'Proposed issue' });
		await expect(review).toBeHidden();

		// The proposal waits beside the terminal; the header and the session's row say so.
		await say(page, 'propose Speed up reviews');
		await expect(review.getByTestId('proposal-title')).toHaveText('Speed up reviews');
		await expect(review.getByTestId('proposal-body')).toContainText('Done when a 2,000 line diff scrolls smoothly.');
		await expect(page.getByLabel('A proposal waits for you')).toBeVisible();
		await expect(review.getByRole('button', { name: 'Deny with feedback' })).toBeDisabled();
		// The panel fits beside the terminal, inside the window.
		const box = (await review.boundingBox())!;
		expect(box.x + box.width).toBeLessThanOrEqual(page.viewportSize()!.width);

		// With text still selected, typing in a field goes to that field, not into a new comment.
		await review.getByTestId('proposal-title').click();
		await select(page, 'slow');
		await expect(review.getByRole('button', { name: 'Comment' })).toBeVisible();
		const overall = review.getByLabel('Overall comment');
		for (let i = 0; i < 10 && !(await overall.evaluate((el) => el === document.activeElement)); i++) await page.keyboard.press('Tab');
		await expect(overall).toBeFocused();
		await page.keyboard.type('ok');
		await expect(review.getByLabel('Overall comment')).toHaveValue('ok');
		await expect(review.getByRole('group', { name: 'New comment' })).toBeHidden();
		await review.getByLabel('Overall comment').fill('');

		// A comment across two paragraphs is highlighted.
		await select(page, 'scrolls', 'scrolls');
		await review.getByRole('button', { name: 'Comment' }).click();
		await review.getByRole('button', { name: 'Add comment' }).click();
		await select(page, 'tab.', 'Done when');
		await review.getByRole('button', { name: 'Comment' }).click();
		await review.getByRole('button', { name: 'Add comment' }).click();
		await expect.poll(() => highlighted(page)).toBe(2);
		const deletes = review.getByRole('button', { name: 'Delete' });
		while ((await deletes.count()) > 0) await deletes.first().click();
		await expect.poll(() => highlighted(page)).toBe(0);

		// A comment on a selection (typing opens it, as in Plannotator), then Deny with feedback.
		await select(page, 'Changes tab');
		await expect(review.getByRole('button', { name: 'Comment' })).toBeVisible();
		await page.keyboard.type('Only the diff view');
		await expect(review.getByLabel('Comment', { exact: true })).toHaveValue('Only the diff view');
		await review.getByRole('button', { name: 'Add comment' }).click();
		await expect(review.getByRole('list', { name: 'Comments' })).toContainText('Only the diff view');
		await review.getByRole('button', { name: 'Deny with feedback' }).click();
		await expect(screen(page)).toContainText('answer: denied');
		await expect(screen(page)).toContainText('Feedback on: "Changes tab"');
		await expect(screen(page)).toContainText('> Only the diff view');
		await expect(review).toBeHidden();
		await expect(page.getByLabel('A proposal waits for you')).toBeHidden();

		// Proposal 2 starts clean; an overall comment, then Approve with feedback.
		await say(page, 'propose Speed up the Changes tab');
		await expect(review).toContainText('proposal 2');
		await expect(review.getByRole('list', { name: 'Comments' })).toBeHidden();
		await page.goto('/local');
		await expect(page.getByTestId('terminal-session').filter({ hasText: 'waiting for you' })).toHaveCount(1);
		await page.getByTestId('terminal-session').filter({ hasText: 'waiting for you' }).getByRole('link').click();
		await review.getByLabel('Overall comment').fill('Mention big diffs.');
		await review.getByRole('button', { name: 'Approve with feedback' }).click();
		await expect(screen(page)).toContainText('answer: approved with feedback');
		await expect(screen(page)).toContainText('General feedback about the issue');
		await expect(screen(page)).toContainText('> Mention big diffs.');
		await expect(review).toBeHidden();

		// From pi, a plain Approve.
		await newIssue(page, dir, 'Another problem', 'Start with pi');
		await say(page, 'propose Another');
		await review.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('answer: approved: the reader approved');
		expect(errors).toEqual([]);
	} finally {
		// The specs after this one share the server: no sessions or repository of ours stay behind.
		await api(page, 'TerminalService/StopAllTerminals', {});
		await expect(page.getByTestId('terminal-count')).toBeHidden();
		for (const id of ids) await api(page, 'TerminalService/DismissTerminal', { id });
		await page.goto('/local');
		await expect(page.getByTestId('terminal-session')).toHaveCount(0);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});
