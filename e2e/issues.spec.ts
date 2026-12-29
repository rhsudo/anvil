import { toSessionPage } from './dock.ts';
import { editor, editorText, focusedEditor, typeIn } from './editor.ts';
import { expect, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';
import { settingsSaved } from './goal.ts';

// New issue (goals/new-issue): the problem is written in Monaco on the Local tab and a New issue session starts. The
// fake CLI proposes through Anvil's /mcp as a real one would; the proposal waits beside the terminal, and the
// reader's comments and decision come back to the agent as Plannotator-style feedback.

// Quoted: the server splits the command like a shell, and the checkout's path may hold a space.
const fake = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;

function repo(origin = ''): string {
	const dir = scratch('issue-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	if (origin) git('remote', 'add', 'origin', origin);
	return dir;
}

async function setCommands(page: Page, command: string) {
	await page.goto('/?section=terminals');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await settingsSaved(page);
}

const screen = (page: Page) => page.getByTestId('terminal').locator('.xterm-rows');

async function say(page: Page, text: string) {
	await page.getByTestId('terminal').click();
	await page.keyboard.type(text);
	await page.keyboard.press('Enter');
}

const ids: string[] = [];

async function newIssue(page: Page, dir: string, problem: string, start: string, type = 'Bug') {
	await page.goto('/local');
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
	const types = page.getByRole('group', { name: 'Type' });
	await expect(types.getByRole('button', { name: 'Bug' })).toHaveAttribute('aria-pressed', 'true');
	await types.getByRole('button', { name: type }).click();
	await page.getByTestId('editor').locator('.monaco-editor').click();
	await page.keyboard.type(problem);
	await page.getByRole('button', { name: start }).click();
	await toSessionPage(page);
	ids.push(new URL(page.url()).searchParams.get('id')!);
	await expect(screen(page)).toContainText(`Use the new-issue skill. Type: ${type.toLowerCase()}.`);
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

/** The specs after this one share the server: no sessions or repository of ours stay behind. */
async function cleanup(page: Page, dir: string) {
	// New issue sessions have no Stop (stopped, they would restart): Cancel ends those still open.
	for (const id of ids) await api(page, 'TerminalService/CancelSession', { id });
	await api(page, 'TerminalService/StopAllTerminals', {});
	// Dismiss is refused until a session has ended.
	for (const id of ids) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
	ids.length = 0;
	await api(page, 'LocalService/RemoveRepo', { path: dir });
}

test('a New issue session proposes; the reader comments, denies, then approves with feedback', async ({ page }) => {
	test.setTimeout(90_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	const dir = repo();
	try {
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();

		await newIssue(page, dir, 'Reviews of big PRs are slow', 'Start with Claude Code');
		await expect(screen(page)).toContainText('Reviews of big PRs are slow');
		const review = page.getByRole('region', { name: 'Proposed issue' });
		await expect(review).toBeHidden();

		// The proposal waits beside the terminal; the status bar and the session's row say so.
		await say(page, 'propose Speed up reviews');
		await expect(review.getByTestId('proposal-title')).toHaveText('Speed up reviews');
		await expect(review.getByTestId('proposal-body')).toContainText('Done when a 2,000 line diff scrolls smoothly.');
		await expect(page.getByTestId('attention')).toHaveText('● A proposal waits for you');
		await expect(review.getByRole('button', { name: 'Deny with feedback' })).toBeDisabled();
		// The panel fits beside the terminal, inside the window.
		const box = (await review.boundingBox())!;
		expect(box.x + box.width).toBeLessThanOrEqual(page.viewportSize()!.width);

		// With text still selected, typing in a field goes to that field, not into a new comment.
		await review.getByTestId('proposal-title').click();
		await select(page, 'slow');
		await expect(review.getByRole('button', { name: 'Comment', exact: true })).toBeVisible();
		await review.getByRole('button', { name: '+ Overall comment' }).click();
		// It opens focused: typing goes to it, with no click that would clear the selection.
		await expect(editor(review, 'Overall comment').locator('.monaco-editor.focused')).toBeVisible();
		await expect.poll(() => focusedEditor(page)).toBe('Overall comment');
		await page.keyboard.type('ok');
		await expect.poll(() => editorText(review, 'Overall comment')).toBe('ok');
		await expect(review.getByRole('group', { name: 'New comment' })).toBeHidden();
		await review.getByRole('button', { name: 'Cancel', exact: true }).click();

		// A comment across two paragraphs is highlighted.
		await select(page, 'scrolls', 'scrolls');
		await review.getByRole('button', { name: 'Comment', exact: true }).click();
		await review.getByRole('button', { name: 'Add comment' }).click();
		await select(page, 'tab.', 'Done when');
		await review.getByRole('button', { name: 'Comment', exact: true }).click();
		await review.getByRole('button', { name: 'Add comment' }).click();
		await expect.poll(() => highlighted(page)).toBe(2);
		const deletes = review.getByRole('button', { name: 'Delete' });
		while ((await deletes.count()) > 0) await deletes.first().click();
		await expect.poll(() => highlighted(page)).toBe(0);

		// A comment on a selection (typing opens it, as in Plannotator), then Deny with feedback.
		await select(page, 'Changes tab');
		await expect(review.getByRole('button', { name: 'Comment', exact: true })).toBeVisible();
		await page.keyboard.type('Only the diff view');
		await expect.poll(() => editorText(review.getByRole('group', { name: 'New comment' }), 'Comment')).toBe('Only the diff view');
		await review.getByRole('button', { name: 'Add comment' }).click();
		await expect(review.getByRole('list', { name: 'Comments' })).toContainText('Only the diff view');
		await review.getByRole('button', { name: 'Deny with feedback' }).click();
		await expect(screen(page)).toContainText('answer: denied');
		await expect(screen(page)).toContainText('Feedback on: "Changes tab"');
		await expect(screen(page)).toContainText('> Only the diff view');
		await expect(review).toBeHidden();
		await expect(page.getByTestId('attention')).toBeHidden();

		// Proposal 2 starts clean; an overall comment, then Approve with feedback.
		await say(page, 'propose Speed up the Changes tab');
		await expect(review).toContainText('proposal 2');
		await expect(review.getByRole('list', { name: 'Comments' })).toBeHidden();
		// Elsewhere, the dock's list of sessions says which one waits; opening it shows it in the dock.
		await page.goto('/local');
		await page.getByTestId('terminal-count').click();
		await page.getByRole('menuitem', { name: 'All sessions' }).click();
		const waits = page.getByTestId('terminal-session').filter({ hasText: 'waiting for you' });
		await expect(waits).toHaveCount(1);
		await waits.getByRole('button').first().click();
		await review.getByRole('button', { name: '+ Overall comment' }).click();
		await typeIn(page, review, 'Overall comment', 'Mention big diffs.');
		await review.getByRole('button', { name: 'Save', exact: true }).click();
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
		await cleanup(page, dir);
		await setCommands(page, '');
	}
});

// Save and File (PR C) against a Forgejo that refuses the first issue, then creates it.
const TOKEN = 'e2e-issues-token-3f1a';
let forgejo: Server;
let forge = '';
const created: Record<string, unknown>[] = [];
// PR 5, linked by hand in the last test; `prMerged` merges it.
let prMerged = false;

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? '';
		const json = (body: unknown, status = 200) => {
			res.statusCode = status;
			res.setHeader('content-type', 'application/json');
			if (Array.isArray(body)) res.setHeader('x-total-count', String(body.length));
			res.end(JSON.stringify(body));
		};
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (req.headers.authorization !== `token ${TOKEN}`) return json({ message: 'user does not exist' }, 401);
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([]);
		if (req.method === 'POST' && path === '/api/v1/repos/rh/anvil/issues') {
			let raw = '';
			req.on('data', (c) => (raw += c));
			req.on('end', () => {
				created.push(JSON.parse(raw));
				json({ number: 7, html_url: `${forge}/rh/anvil/issues/7` }, 201);
			});
			return;
		}
		if (path === '/api/v1/repos/rh/anvil/pulls/5') {
			const repository = { full_name: 'rh/anvil', name: 'anvil', owner: { login: 'rh' }, archived: false };
			return json({
				number: 5, html_url: `${forge}/rh/anvil/pulls/5`, title: 'The fix', body: '', user: { login: 'me' },
				state: prMerged ? 'closed' : 'open', merged: prMerged, draft: false, mergeable: true,
				created_at: '2026-12-07T09:00:00Z', updated_at: '2026-12-07T09:00:00Z', labels: [], requested_reviewers: [], assignees: [],
				comments: 0, review_comments: 0, additions: 1, deletions: 0, changed_files: 1,
				base: { ref: 'main', sha: 'base-sha', repo: repository }, head: { ref: 'fix', sha: 'head-sha', repo: repository }
			});
		}
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	forge = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

test('an approved issue is saved beside the terminal and sent nowhere; its page shows and exports the record', async ({ page }) => {
	test.setTimeout(90_000);
	await setCommands(page, fake);
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(forge);
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
	const dir = repo(`${forge}/rh/anvil.git`);
	try {
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();

		await newIssue(page, dir, 'Reviews of big PRs are slow', 'Start with Claude Code');
		await say(page, 'propose Speed up reviews');
		const review = page.getByRole('region', { name: 'Proposed issue' });
		await review.getByRole('button', { name: '+ Overall comment' }).click();
		await typeIn(page, review, 'Overall comment', 'Mention big diffs.');
		await review.getByRole('button', { name: 'Save', exact: true }).click();
		await review.getByRole('button', { name: 'Approve with feedback' }).click();

		// Beside the terminal: Save, and nothing offers to file it, though the repository is on Forgejo (ANVIL-307).
		const approved = page.getByRole('complementary', { name: 'Approved issue' });
		await expect(approved.getByTestId('issue-progress')).toHaveText('Approved, not saved yet.');
		await expect(approved.getByRole('button', { name: /File/ })).toHaveCount(0);
		await approved.getByRole('button', { name: 'Save' }).click();
		await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');
		expect(created).toHaveLength(0);

		// Its page: the issue, the proposal with the feedback, the conversation from the transcript, and the export.
		await approved.getByRole('link', { name: 'Open the issue' }).click();
		await expect(page.getByRole('heading', { level: 1 })).toContainText('Speed up reviews');
		await expect(page.getByTestId('conversation')).toContainText('Use the new-issue skill');
		await expect(page.getByTestId('conversation')).toContainText('I propose: Speed up reviews');
		await page.getByText('Proposal 1: approved with feedback').click();
		await expect(page.getByTestId('feedback')).toContainText('Mention big diffs.');
		await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
		await page.getByRole('button', { name: 'Copy as Markdown' }).click();
		await expect(page.getByRole('button', { name: 'Copied' })).toBeVisible();
		const md = await page.evaluate(() => navigator.clipboard.readText());
		expect(md).toContain('Progress: saved');
		expect(md).toContain('## Conversation');

		// Goals shows it in its repository's lane, with no way to file it.
		await page.goto('/issues');
		const listed = page.locator(`[id="${dir}"]`).getByTestId('board-card');
		await expect(listed).toHaveCount(1);
		await expect(listed).toContainText('Speed up reviews');
		await expect(listed.getByRole('button')).toHaveCount(0);
	} finally {
		await cleanup(page, dir);
		await api(page, 'AuthService/ClearToken', {});
		await setCommands(page, '');
	}
});

// Button-driven sessions (goals/group-sessions PR 1): the CLI exiting brings it back in the same conversation; Close
// saves the approved issue and ends the session; Cancel discards its issue.
test('a New issue session comes back after exit; Close saves its issue, Cancel discards it', async ({ page }) => {
	test.setTimeout(90_000);
	await setCommands(page, fake);
	const dir = repo();
	try {
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();

		await newIssue(page, dir, 'Exits and comes back', 'Start with Claude Code');
		const id = ids.at(-1)!;
		await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden();
		await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeHidden();
		await say(page, 'exit');
		// After the memory settings Anvil adds to a purpose session.
		await expect(screen(page)).toContainText(`|--resume|${id}`);
		await expect(screen(page)).toContainText('ready');

		// Approved, Close appears; it saves the issue and ends the session.
		await say(page, 'propose Keep this one');
		const review = page.getByRole('region', { name: 'Proposed issue' });
		await review.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('answer: approved');
		await page.getByRole('button', { name: 'Close', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: /^Closed/ })).toBeVisible();
		const listed = () => page.locator(`[id="${dir}"]`).getByTestId('board-card');
		await page.goto('/issues');
		await expect(listed()).toHaveCount(1);
		await expect(listed()).toContainText('Keep this one');
		const kept = (await (await api(page, 'IssueService/ListIssues', {})).json()).issues.find((i: { title: string }) => i.title === 'Keep this one');
		expect(kept.progress).toBe('saved');

		// Another session: approved, then cancelled. Its issue goes; the saved one stays.
		await newIssue(page, dir, 'Changed my mind', 'Start with Claude Code');
		await say(page, 'propose Drop this one');
		await review.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('answer: approved');
		await page.getByRole('button', { name: 'Cancel', exact: true }).click();
		await expect(page.getByRole('status').filter({ hasText: /^Cancelled/ })).toBeVisible();
		await page.goto('/issues');
		await expect(listed()).toHaveCount(1);
		await expect(listed()).toContainText('Keep this one');
	} finally {
		await cleanup(page, dir);
		await setCommands(page, '');
	}
});

// The issue ledger (goals/workflow-in-app, group 1): a saved issue has a type and a state, Close needs evidence and
// Park a reason, comments and every change show in one timeline with who made them, and the page follows changes made
// elsewhere live. (Elsewhere is the API; e2e/work-queue.spec.ts has two tabs.)
test('a saved issue is typed, parked, reopened, commented on and closed with evidence; its page follows live', async ({ page }) => {
	test.setTimeout(90_000);
	await setCommands(page, fake);
	const dir = repo();
	try {
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();

		// The type chosen on New issue is the issue's from its first proposal.
		await newIssue(page, dir, 'The ledger', 'Start with Claude Code', 'Idea');
		await say(page, 'propose Track every change');
		await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
		const approved = page.getByRole('complementary', { name: 'Approved issue' });
		await expect(approved.getByRole('combobox', { name: 'Type' })).toHaveText('Idea');
		await choose(page, 'Type', 'Bug');
		await expect(approved.getByRole('combobox', { name: 'Type' })).toHaveText('Bug');
		await approved.getByRole('button', { name: 'Save' }).click();
		await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');
		await approved.getByRole('link', { name: 'Open the issue' }).click();
		await expect(page.getByTestId('issue-state')).toHaveText('open');
		const id = new URL(page.url()).searchParams.get('id')!;

		const state = page.getByRole('group', { name: 'Issue state' });
		// Park… asks for its reason; Park waits for one.
		await state.getByRole('button', { name: 'Park…' }).click();
		await expect(state.getByRole('button', { name: 'Park', exact: true })).toBeDisabled();
		await typeIn(page, state, 'Evidence or reason', 'After the redesign.');
		await state.getByRole('button', { name: 'Park', exact: true }).click();
		await expect(page.getByTestId('issue-state')).toHaveText('parked');
		await state.getByRole('button', { name: 'Reopen' }).click();
		await expect(page.getByTestId('issue-state')).toHaveText('open');

		await page.getByRole('button', { name: '+ Comment' }).click();
		await typeIn(page, page, 'Comment on the issue', 'Seen on the Changes tab.');
		await page.getByRole('button', { name: 'Comment', exact: true }).click();
		await expect(editor(page, 'Comment on the issue')).toHaveCount(0);
		await expect(page.getByTestId('timeline-entry').filter({ hasText: 'Seen on the Changes tab.' })).toContainText('You commented');
		// A change made elsewhere shows without a reload.
		expect((await api(page, 'IssueService/AddIssueComment', { id, body: 'From elsewhere.' })).ok()).toBe(true);
		await expect(page.getByTestId('timeline-entry').filter({ hasText: 'From elsewhere.' })).toBeVisible();
		// Each section copies its Markdown as written, and a code block in it copies just its code.
		await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
		const fenced = 'Run this:\n\n```sh\njust check\n```';
		expect((await api(page, 'IssueService/AddIssueComment', { id, body: fenced })).ok()).toBe(true);
		const comment = page.getByTestId('timeline-entry').filter({ hasText: 'just check' });
		await comment.hover();
		await comment.getByRole('button', { name: 'Copy', exact: true }).click();
		await expect(comment.getByRole('button', { name: 'Copied' })).toBeVisible();
		expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(fenced);
		await comment.locator('pre').hover();
		await comment.getByRole('button', { name: 'Copy code' }).click();
		expect(await page.evaluate(() => navigator.clipboard.readText())).toBe('just check');

		await state.getByRole('button', { name: 'Close…' }).click();
		await typeIn(page, state, 'Evidence or reason', 'Fixed by hand.');
		await state.getByRole('button', { name: 'Close', exact: true }).click();
		await expect(page.getByTestId('issue-state')).toHaveText('closed');
		const timeline = page.getByTestId('timeline-entry');
		await expect(timeline.filter({ hasText: 'Proposal 1: approved' })).toContainText('Session ');
		await expect(timeline.filter({ hasText: 'You type idea → bug' })).toHaveCount(1);
		await expect(timeline.filter({ hasText: 'You saved it: open' })).toHaveCount(1);
		await expect(timeline.filter({ hasText: 'open → parked' })).toContainText('Reason: After the redesign.');
		await expect(timeline.filter({ hasText: 'parked → open' })).toHaveCount(1);
		await expect(timeline.filter({ hasText: 'open → closed' })).toContainText('Evidence (note): Fixed by hand.');
		// Stats: each state's time, in order of first entry, and a lead time once closed (no cycle: never in progress).
		// Closed is the final state, a point in time: no "Closed 0s" total.
		const stats = page.getByTestId('stats');
		await expect(stats.getByTestId('stats-total')).toHaveText([/^Open \d+s$/, /^Parked \d+s$/]);
		await expect(stats.getByTestId('stats-lead')).toHaveText(/^Lead time \d+s$/);
		await expect(stats.getByTestId('stats-cycle')).toHaveCount(0);
		await stats.getByRole('button', { name: 'Timeline' }).click();
		await expect(stats.getByRole('list', { name: 'Stats timeline' }).getByRole('listitem')).toHaveCount(4);

		// Goals shows it in its repository's lane as a closed bug; archived, it leaves the board.
		await page.goto('/issues');
		// Closed, it is under the list's Done tab.
		await page.getByRole('tab', { name: /^Done/ }).click();
		const listed = page.locator(`[id="${dir}"]`).getByTestId('board-card').filter({ hasText: 'Track every change' });
		await expect(listed).toContainText('bug');
		await expect(listed).toContainText('closed');
		await expect(listed.getByTestId('stats-line')).toHaveText(/^Closed \d+s · lead \d+s$/);
		await listed.getByRole('link', { name: 'Track every change' }).click();
		await page.getByRole('button', { name: 'Archive' }).click();
		await expect(page.getByText(/archived/).first()).toBeVisible();
		await page.goto('/issues');
		await expect(page.getByTestId('board-card').filter({ hasText: 'Track every change' })).toHaveCount(0);
	} finally {
		await cleanup(page, dir);
		await setCommands(page, '');
	}
});

// PR links (goals/workflow-in-app, group 2): a PR linked on the issue's page; its merge, noticed when the page opens,
// closes the issue as Forgejo with the PR as evidence.
test('a PR linked on the issue page closes the issue when it merges', async ({ page }) => {
	test.setTimeout(90_000);
	await setCommands(page, fake);
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(forge);
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
	const dir = repo(`${forge}/rh/anvil.git`);
	try {
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();
		await newIssue(page, dir, 'Linked', 'Start with Claude Code');
		await say(page, 'propose Fix the scroll');
		await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
		const approved = page.getByRole('complementary', { name: 'Approved issue' });
		await approved.getByRole('button', { name: 'Save' }).click();
		await approved.getByRole('link', { name: 'Open the issue' }).click();
		await expect(page.getByTestId('issue-state')).toHaveText('open');

		await page.getByRole('button', { name: '+ Link PR' }).click();
		await page.getByLabel('Pull request url').fill('https://elsewhere.test/rh/anvil/pulls/5');
		await page.getByRole('button', { name: 'Link PR', exact: true }).click();
		await expect(page.getByRole('alert').filter({ hasText: 'Not a pull request on' })).toBeVisible();
		await page.getByLabel('Pull request url').fill(`${forge}/rh/anvil/pulls/5`);
		await page.getByRole('button', { name: 'Link PR', exact: true }).click();
		await expect(page.getByTestId('issue-link')).toHaveText('rh/anvil#5');
		await expect(page.getByTestId('issue-link').getByRole('link')).toHaveAttribute('href', /\/pr\/rh\/anvil\/5$/);
		await expect(page.getByTestId('timeline-entry').filter({ hasText: 'linked PR #5' })).toContainText('You');

		prMerged = true;
		await page.reload();
		await expect(page.getByTestId('issue-state')).toHaveText('closed');
		await expect(page.getByTestId('timeline-entry').filter({ hasText: 'open → closed' })).toContainText(`Evidence (pr): ${forge}/rh/anvil/pulls/5`);
		await expect(page.getByTestId('timeline-entry').filter({ hasText: 'open → closed' })).toContainText('forgejo');
	} finally {
		await cleanup(page, dir);
		await setCommands(page, '');
	}
});

// Save as written: the reader's own title and body become the issue, with no session and no model.
test('Save as written keeps the reader’s own issue and opens it', async ({ page }) => {
	const dir = repo();
	const filler: string[] = [];
	try {
		await page.goto('/local');
		await page.getByRole('button', { name: '+ Repository' }).click();
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add' }).click();
		await expect(page.getByRole('region', { name: basename(dir), exact: true }).getByTestId('worktree')).toBeVisible();
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: `New issue in ${basename(dir)}` }).click();
		const save = page.getByRole('button', { name: 'Save as written' });
		await page.getByRole('group', { name: 'Type' }).getByRole('button', { name: 'Work' }).click();
		await page.getByTestId('editor').locator('.monaco-editor').click();
		await page.keyboard.type('Link node_modules into the review checkout.');
		await expect(save).toBeDisabled();
		await page.getByLabel('Title').fill('The review reads its own dependencies');
		await save.click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		await expect(page.getByRole('heading', { name: 'The review reads its own dependencies' })).toBeVisible();
		await expect(page.getByTestId('issue-body')).toHaveText('Link node_modules into the review checkout.');
		await expect(page.getByTestId('issue-state')).toHaveText('open');
		// No session, so no transcript to read.
		await expect(page.getByText("The conversation is read from the session's transcript")).toHaveCount(0);
		await expect(page.getByRole('group', { name: 'Issue actions' }).getByRole('combobox', { name: 'Type' })).toHaveText('Work');
		await page.getByRole('link', { name: '← Local' }).click();
		await expect(page).toHaveURL(/\/local$/);
		// Local's "1 open issue" lands on the repository's lane in Goals, scrolled into view: here below another
		// repository's lane that is taller than the window.
		const above = scratch('a-');
		for (let i = 0; i < 8; i++) filler.push((await (await api(page, 'IssueService/CreateIssue', { cwd: above, type: 'work', title: `Filler ${i}`, body: 'b' })).json()).issue.id);
		await page.setViewportSize({ width: 1280, height: 500 });
		await page.goto('/local');
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('link', { name: '1 open issue' }).click();
		await expect(page).toHaveURL(/\/issues#/);
		const lane = page.locator(`[id="${dir}"]`);
		await expect(lane).toContainText('The review reads its own dependencies');
		await expect(lane).toBeInViewport();
	} finally {
		for (const id of filler) await api(page, 'IssueService/ArchiveIssue', { id });
		await cleanup(page, dir);
	}
});

// The board: a search filters every card and opens what it finds; a folded initiative stays folded on the next visit.
test("a saved issue's title and text are edited on its page, and its history keeps both wordings", async ({ page }) => {
	const dir = repo();
	let id = '';
	try {
		id = (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Pair a phone', body: 'The pairing design.' })).json()).issue.id;
		await page.goto(`/local/issue?id=${id}`);
		const edit = page.getByRole('button', { name: 'Edit', exact: true });
		const form = page.getByRole('form', { name: 'Edit issue' });
		const heading = (name: string) => page.getByRole('heading', { name, exact: true });

		// Cancel keeps the issue as it was, and the next edit starts from it.
		await edit.click();
		await form.getByLabel('Title').fill('Never saved');
		await form.getByRole('button', { name: 'Cancel' }).click();
		await expect(heading('Pair a phone')).toBeVisible();

		await edit.click();
		await expect(form.getByLabel('Title')).toHaveValue('Pair a phone');
		await form.getByLabel('Title').fill('');
		await expect(form.getByRole('button', { name: 'Save' })).toBeDisabled();
		await form.getByLabel('Title').fill('One password');
		await typeIn(page, form, 'Text', 'One password for every browser.');
		// A change made elsewhere reaches the page and leaves the draft alone.
		expect((await api(page, 'IssueService/AddIssueComment', { id, body: 'From elsewhere.' })).ok()).toBe(true);
		const timeline = page.getByTestId('timeline-entry');
		await expect(timeline.filter({ hasText: 'From elsewhere.' })).toBeVisible();
		await expect(form.getByLabel('Title')).toHaveValue('One password');
		// A refused save says why and keeps what was typed.
		const refuse = '**/api/anvil.v1.IssueService/EditIssue';
		await page.route(refuse, (route) => route.fulfill({ status: 400, contentType: 'application/json', body: JSON.stringify({ code: 'failed_precondition', message: 'Not now.' }) }));
		await form.getByRole('button', { name: 'Save' }).click();
		await expect(form.getByRole('alert')).toHaveText('Not now.');
		await expect(form.getByLabel('Title')).toHaveValue('One password');
		expect(await editorText(form, 'Text')).toBe('One password for every browser.');
		await page.unroute(refuse);
		await form.getByRole('button', { name: 'Save' }).click();

		await expect(heading('One password')).toBeVisible();
		await expect(form).toHaveCount(0);
		await expect(page.getByTestId('issue-body')).toHaveText('One password for every browser.');
		const entry = timeline.filter({ hasText: 'You changed the title and text' });
		await expect(entry).toHaveCount(1);
		for (const wording of ['Pair a phone', 'The pairing design.', 'One password', 'One password for every browser.']) await expect(entry).toContainText(wording);

		// Save sends only what the reader changed: text reworded elsewhere while the editor was open stands.
		await edit.click();
		await form.getByLabel('Title').fill('One password everywhere');
		expect((await api(page, 'IssueService/EditIssue', { id, body: 'Reworded elsewhere.' })).ok()).toBe(true);
		await expect(timeline.filter({ hasText: 'You changed the text' })).toHaveCount(1);
		await form.getByRole('button', { name: 'Save' }).click();
		await expect(heading('One password everywhere')).toBeVisible();
		await expect(page.getByTestId('issue-body')).toHaveText('Reworded elsewhere.');
		await expect(timeline.filter({ hasText: /You changed the title(?! and)/ })).toHaveCount(1);

		await page.goto('/issues');
		await expect(page.locator(`[id="${dir}"]`)).toContainText('One password');
		await expect(page.locator(`[id="${dir}"]`)).not.toContainText('Pair a phone');
	} finally {
		if (id) await api(page, 'IssueService/ArchiveIssue', { id });
	}
});

test('the Goals board searches its cards and remembers a folded initiative', async ({ page }) => {
	const dir = repo();
	const made: string[] = [];
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		// The idea shows as a card like the rest: the count in the fold's name is the cards in it.
		for (const [type, title] of [['work', 'Board search finds me'], ['idea', 'Board search skips me']])
			made.push((await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type, title, body: 'x' })).json()).issue.id);
		await page.goto('/issues');
		const lane = page.locator(`[id="${dir}"]`);
		const inbox = (l: typeof lane) => l.getByTestId('initiative').filter({ has: page.getByTestId('lane-name').filter({ hasText: /^No lane$/ }) });
		const none = inbox(lane);
		await expect(none).toContainText('2 open');

		await page.getByLabel('Search issues').fill('finds');
		await expect(lane.getByTestId('board-card')).toHaveText([/Board search finds me/]);
		await page.getByLabel('Search issues').fill('');
		await expect(lane.getByTestId('board-card')).toHaveCount(2);

		// Folded, its cards hide; the fold is kept across a reload, and a search opens it again.
		await none.locator('summary').click();
		await expect(lane.getByTestId('board-card').first()).toBeHidden();
		await page.reload();
		await expect(inbox(lane)).not.toHaveAttribute('open');
		await page.getByLabel('Search issues').fill('skips');
		await expect(lane.getByTestId('board-card').filter({ hasText: 'Board search skips me' })).toBeVisible();
	} finally {
		for (const id of made) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

// Archived issues: off the board, in their repository's fold (closed until opened or searched), and back once unarchived.
test("an archived issue waits in its repository's fold until it is unarchived", async ({ page }) => {
	const dir = repo();
	let id = '';
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		id = (await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title: 'Bring me back', body: 'x' })).json()).issue.id;
		const button = (name: string) => page.getByRole('button', { name, exact: true });
		await page.goto(`/local/issue?id=${id}`);
		await button('Archive').click();
		await expect(button('Unarchive')).toBeVisible();
		await expect(button('Archive')).toHaveCount(0);

		// Its repository's only issue: the section stays, or nothing would lead to the fold.
		await page.goto('/issues');
		const lane = page.locator(`[id="${dir}"]`);
		const fold = lane.getByTestId('archived-issues');
		const link = fold.getByRole('link', { name: 'Bring me back' });
		await expect(fold.locator('summary')).toHaveText(/^\s*Archived issues\s+1\s*$/);
		await expect(lane.getByTestId('board-card')).toHaveCount(0);
		await expect(link).toBeHidden();
		// A search opens it on a match, and leaves it out without one.
		await page.getByLabel('Search issues').fill('bring');
		await expect(link).toBeVisible();
		await page.getByLabel('Search issues').fill('nothing like it');
		await expect(fold).toHaveCount(0);
		await page.getByLabel('Search issues').fill('');
		await expect(link).toBeHidden();
		// The board has it too.
		await button('Board').click();
		await expect(fold).toBeVisible();
		await button('List').click();

		await fold.locator('summary').click();
		await link.click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		await button('Unarchive').click();
		await expect(button('Archive')).toBeVisible();
		await expect(page.getByTestId('timeline-entry').filter({ hasText: 'You unarchived it' })).toHaveCount(1);
		await page.goto('/issues');
		await expect(lane.getByTestId('board-card')).toHaveText([/Bring me back/]);
		await expect(fold).toHaveCount(0);
	} finally {
		if (id) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

// Lanes are Anvil's own: a repository has its own, made on an issue, and the board folds by them, in
// their order, no lane last.
test('a lane made on an unlinked repository is its own fold on the board', async ({ page }) => {
	const dir = repo();
	const made: string[] = [];
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		for (const title of ['Lane me', 'Leave me in no lane'])
			made.push((await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title, body: 'x' })).json()).issue.id);
		await page.goto(`/local/issue?id=${made[0]}`);
		const laneRow = page.getByTestId('issue-lane');
		await expect(combobox(page, 'Lane')).toHaveText('No lane');
		// Cancel puts the picker back on the issue's lane, and New lane… opens the form again.
		await choose(page, 'Lane', 'New lane…');
		await laneRow.getByRole('button', { name: 'Cancel' }).click();
		await expect(combobox(page, 'Lane')).toHaveText('No lane');
		await choose(page, 'Lane', 'New lane…');
		await laneRow.getByLabel('New lane').fill('Polish');
		await laneRow.getByRole('button', { name: 'Add' }).click();
		await expect(combobox(page, 'Lane')).toHaveText('Polish');

		await page.goto('/issues');
		const lane = page.locator(`[id="${dir}"]`);
		await expect(lane.getByTestId('initiative').locator('summary')).toHaveText([/^\s*Polish\b/, /^\s*No lane\b/]);
		const polish = lane.getByTestId('initiative').filter({ has: page.getByTestId('lane-name').filter({ hasText: /^Polish$/ }) });
		await expect(polish.getByTestId('board-card')).toHaveText([/Lane me/]);
	} finally {
		for (const id of made) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

// The type filter: bugs, work and ideas, any of them, on the list and the board, with the search and the tabs.
test('the Issues page filters by type, on the list and the board, and remembers the pick', async ({ page }) => {
	const dir = repo();
	const made: string[] = [];
	// The tabs count every repository: what earlier tests left would count too.
	for (const i of (await (await api(page, 'IssueService/ListIssues', {})).json()).issues ?? []) await api(page, 'IssueService/ArchiveIssue', { id: i.id });
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		const lanes: Record<string, string> = {};
		const issue = async (type: string, title: string, lane: string) => {
			const id = (await (await api(page, 'IssueService/CreateIssue', { cwd: added.path, type, title, body: 'x' })).json()).issue.id as string;
			made.push(id);
			lanes[lane] ??= (await (await api(page, 'IssueService/CreateLane', { cwd: added.path, name: lane })).json()).lane.id;
			expect((await api(page, 'IssueService/SetIssueLane', { id, laneId: lanes[lane], priority: '' })).ok()).toBe(true);
			return id;
		};
		await issue('bug', 'Crash on save', 'Broken');
		await issue('work', 'Panel for lanes', 'Planned');
		await issue('idea', 'Maybe a map', 'Planned');
		for (const id of [await issue('idea', 'Tried already', 'Finished'), await issue('bug', 'Tried a fix', 'Broken')])
			expect((await api(page, 'IssueService/SetIssueState', { id, state: 'closed', evidenceKind: 'note', evidence: 'Done.' })).ok()).toBe(true);
		const shelved = await issue('idea', 'Not this year', 'Shelved');
		expect((await api(page, 'IssueService/SetIssueState', { id: shelved, state: 'parked', reason: 'Later.' })).ok()).toBe(true);
		// A correction with no goal has a card of its own, and no filter names it.
		const correction = await issue('bug', 'Reword the fact', 'Corrected');
		expect((await api(page, 'IssueService/SetIssueType', { id: correction, type: 'correction' })).ok()).toBe(true);

		await page.goto('/issues');
		const swimlane = page.locator(`[id="${dir}"]`);
		const cards = swimlane.getByTestId('board-card');
		const names = swimlane.getByTestId('lane-name');
		const types = page.getByRole('group', { name: 'Type', exact: true });
		const pick = (name: string) => types.getByRole('button', { name, exact: true });
		const open = page.getByRole('tab', { name: /^Open/ });
		await expect(cards).toHaveCount(4);
		await expect(names).toHaveText(['Broken', 'Planned', 'Finished', 'Shelved', 'Corrected']);

		// Each type's label says its word, in a colour of its own.
		const label = (title: string) => cards.filter({ hasText: title }).getByTestId('issue-type');
		const colours = new Set<string>();
		for (const [title, word] of [['Crash on save', 'bug'], ['Panel for lanes', 'work'], ['Maybe a map', 'idea'], ['Reword the fact', 'correction']]) {
			await expect(label(title)).toHaveText(word);
			colours.add(await label(title).evaluate((e) => getComputedStyle(e).color));
		}
		expect(colours.size).toBe(4);

		await pick('Work').click();
		await pick('Ideas').click();
		const planned = async () => {
			await expect(cards).toHaveCount(2);
			await expect(cards.filter({ hasText: 'Panel for lanes' })).toBeVisible();
			await expect(cards.filter({ hasText: 'Maybe a map' })).toBeVisible();
		};
		await planned();
		await expect(names).toHaveText(['Planned']);
		await expect(open).toHaveText(/^\s*Open\s+2\s*$/);

		// With the search too.
		await page.getByLabel('Search issues').fill('map');
		await expect(cards).toHaveText([/Maybe a map/]);
		await expect(open).toHaveText(/^\s*Open\s+1\s*$/);
		await page.getByLabel('Search issues').fill('');

		// The pick is remembered.
		await page.reload();
		await expect(pick('Bugs')).toHaveAttribute('aria-pressed', 'false');
		await expect(pick('Work')).toHaveAttribute('aria-pressed', 'true');
		await expect(pick('Ideas')).toHaveAttribute('aria-pressed', 'true');
		await planned();

		// The board: a lane whose only match is done has nothing to show; one with a parked match keeps its way to it.
		await page.getByRole('button', { name: 'Board', exact: true }).click();
		await planned();
		await expect(names).toHaveText(['Planned', 'Shelved']);
		await swimlane.getByRole('button', { name: '1 parked' }).click();
		await expect(cards.filter({ hasText: 'Not this year' })).toBeVisible();
		// A search's count of done matches follows the filter: the closed idea, not the closed bug.
		await page.getByLabel('Search issues').fill('tried');
		await expect(page.getByRole('button', { name: '1 more in Done', exact: true })).toBeVisible();
		await expect(page.getByText('No work or ideas on the board matching “tried”.')).toBeVisible();
		await page.getByLabel('Search issues').fill('');
		await page.getByRole('button', { name: 'List', exact: true }).click();

		// Nothing in this tab: it says which filter, and clears it.
		await pick('Work').click();
		await pick('Ideas').click();
		await pick('Bugs').click();
		await page.getByRole('tab', { name: /^Parked/ }).click();
		await expect(page.getByText('No bugs in Parked.')).toBeVisible();
		await expect(swimlane).toHaveCount(0);
		await page.getByRole('button', { name: 'Clear filter' }).click();
		await expect(cards).toHaveText([/Not this year/]);
		await open.click();
		await expect(cards).toHaveCount(4);
		await expect(pick('Bugs')).toHaveAttribute('aria-pressed', 'false');
	} finally {
		for (const id of made) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

// Done issues have no column on the board: they are all under the list's Done tab.
const closedIssue = async (page: Page, cwd: string, title: string, priority = '') => {
	const id = (await (await api(page, 'IssueService/CreateIssue', { cwd, type: 'work', title, body: 'x' })).json()).issue.id as string;
	if (priority) expect((await api(page, 'IssueService/SetIssueLane', { id, priority, laneId: 0 })).ok()).toBe(true);
	expect((await api(page, 'IssueService/SetIssueState', { id, state: 'closed', evidenceKind: 'note', evidence: 'Done.' })).ok()).toBe(true);
	return id;
};

test('the Done tab lists the last closed first, whatever its priority', async ({ page }) => {
	const dir = repo();
	const made: string[] = [];
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		made.push(await closedIssue(page, added.path, 'Closed earlier', 'high'));
		made.push(await closedIssue(page, added.path, 'Closed last', 'low'));
		await page.goto('/issues');
		await page.getByRole('tab', { name: /^Done/ }).click();
		await expect(page.locator(`[id="${dir}"]`).getByTestId('board-card')).toHaveText([/Closed last/, /Closed earlier/]);
	} finally {
		for (const id of made) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('the board has no Done column, and a lane with only closed issues is just its header', async ({ page }) => {
	const dir = repo();
	const made: string[] = [];
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		made.push(await closedIssue(page, added.path, 'Finished and gone'));
		await page.goto('/issues');
		await page.getByRole('button', { name: 'Board', exact: true }).click();
		await expect(page.getByRole('heading', { level: 2 })).toHaveText([/^Inbox/, /^Shaping/, /^Building/, /^In review/]);
		const lane = page.locator(`[id="${dir}"]`).getByTestId('initiative');
		await expect(lane.getByTestId('lane-row')).toContainText('0 open');
		await expect(lane).toHaveAttribute('open');
		await expect(lane.getByTestId('board-card')).toHaveCount(0);
		await expect(lane.locator('section')).toHaveCount(0);

		await page.getByRole('button', { name: 'List', exact: true }).click();
		await page.getByRole('tab', { name: /^Done/ }).click();
		await expect(lane.getByTestId('board-card')).toHaveText([/Finished and gone/]);
	} finally {
		for (const id of made) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('a board search that matches only a closed issue links to it under Done', async ({ page }) => {
	const dir = repo();
	const made: string[] = [];
	try {
		const added = await (await api(page, 'LocalService/AddRepo', { path: dir })).json();
		made.push(await closedIssue(page, added.path, 'Zeppelin moored'));
		const search = page.getByLabel('Search issues');
		const link = page.getByRole('button', { name: '1 more in Done' });
		const find = async () => {
			await page.goto('/issues');
			await page.getByRole('button', { name: 'Board', exact: true }).click();
			await expect(page.getByRole('heading', { name: /^Inbox/ })).toBeVisible();
			await expect(page.getByRole('button', { name: /more in Done$/ })).toHaveCount(0);
			await search.fill('zeppelin');
			await link.click();
			await expect(page.getByRole('tab', { name: /^Done/ })).toHaveAttribute('aria-selected', 'true');
			await expect(search).toHaveValue('zeppelin');
			await expect(page.getByTestId('board-card')).toHaveText([/Zeppelin moored/]);
		};
		await find();
		// Three weeks on, past the Done tab's 14 days: a search still shows it.
		await page.clock.install({ time: new Date(Date.now() + 21 * 86_400_000) });
		await find();
		await expect(page.getByRole('button', { name: /^Show all/ })).toHaveCount(0);
	} finally {
		for (const id of made) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('every start form opens on the default agent, and starts another when the reader picks one', async ({ page }) => {
	test.setTimeout(90_000);
	const call = async (method: string, data: object) => {
		const r = await page.request.post(`/api/anvil.v1.${method}`, { data });
		expect(r.ok(), `${method}: ${await r.text()}`).toBe(true);
		return (await r.json()) as Record<string, any>;
	};
	const dir = repo();
	const name = basename(dir);
	const cwd = (await call('LocalService/AddRepo', { path: dir })).path as string;
	const byDefault = (kind: string, model: string) => call('SettingsService/ChangeSetting', { repoAgent: { cwd, agent: { kind, model } } });
	const issue = (await call('IssueService/CreateIssue', { cwd, type: 'work', title: 'Opens on it', body: 'x' })).issue.id as string;
	const lane = (await call('IssueService/CreateLane', { cwd, name: 'Notes' })).lane.id as string;
	await call('IssueService/SetIssueLane', { id: issue, laneId: lane });
	// What a form starts is read off its call, which is refused: no session runs.
	const asked = (method: string) =>
		new Promise<Record<string, any>>((got) =>
			page.route(`**/anvil.v1.${method}`, (route) => (got(route.request().postDataJSON()), route.fulfill({ status: 400, json: { code: 'failed_precondition', message: 'Not in this test.' } })), { times: 1 })
		);
	const starts = async (method: string, press: () => Promise<unknown>, what: object) => {
		const sent = asked(method);
		await press();
		expect(await sent).toMatchObject(what);
	};
	const button = (label: string) => page.getByRole('button', { name: label, exact: true });
	const pick = async (item: string) => {
		await page.getByRole('button', { name: 'More choices' }).click();
		await page.getByRole('menuitem', { name: item }).click();
	};

	await byDefault('AGENT_KIND_PI', 'local/fast');
	// The issue's and the lane's page.
	for (const [url, method] of [[`/local/issue?id=${issue}`, 'GoalService/StartSetup'], [`/lane?id=${lane}`, 'GoalService/StartLaneSetup']]) {
		await page.goto(url);
		await expect(combobox(page, 'pi model')).toHaveText('local/fast');
		await starts(method, () => button('Set up goal with pi').click(), { kind: 'pi', model: 'local/fast' });
		await pick('Claude Code');
		await starts(method, () => button('Set up goal with Claude Code').click(), { kind: 'claude' });
		await pick('pi');
		await choose(page, 'pi model', 'local/plain');
		await starts(method, () => button('Set up goal with pi').click(), { kind: 'pi', model: 'local/plain' });
	}
	// The queue's field on the issue's page names it.
	await page.goto(`/local/issue?id=${issue}`);
	await call('IssueService/SetIssueReady', { id: issue, ready: true });
	await expect(combobox(page, 'Agent')).toHaveText('The default agent: pi · local/fast');

	// New issue.
	const form = page.getByRole('form', { name: 'New issue' });
	const write = async () => {
		await page.goto(`/new-issue?repo=${encodeURIComponent(cwd)}`);
		await expect(combobox(page, 'Repository')).toHaveText(name);
		await form.getByTestId('editor').locator('.monaco-editor').click();
		await page.keyboard.type('Notes go missing');
	};
	await write();
	await expect(combobox(page, 'pi model')).toHaveText('local/fast');
	await starts('TerminalService/StartTerminal', () => button('Start with pi').click(), { kind: 'pi', model: 'local/fast', purpose: 'issue' });
	await starts('TerminalService/StartTerminal', () => button('Start with Claude Code').click(), { kind: 'claude', purpose: 'issue' });

	// Claude Code's model is the default's too, and it is said.
	await byDefault('AGENT_KIND_CLAUDE', 'opus');
	await page.goto(`/local/issue?id=${issue}`);
	await starts('GoalService/StartSetup', () => button('Set up goal with Claude Code · opus').click(), { kind: 'claude', model: 'opus' });
	await pick('pi');
	await expect(combobox(page, 'pi model')).toHaveText("pi's default");
	await write();
	await starts('TerminalService/StartTerminal', () => button('Start with Claude Code · opus').click(), { kind: 'claude', model: 'opus' });

	// New session, in the console; an ended goal's Continue.
	await byDefault('AGENT_KIND_PI', 'local/fast');
	await page.goto(`/local/issue?id=${issue}`);
	const dock = page.getByTestId('repo-side-panel');
	const opener = button('Open the console');
	await expect(opener.or(dock.filter({ visible: true }))).toBeVisible();
	if (await opener.isVisible()) await opener.click();
	await dock.getByRole('button', { name: 'New session', exact: true }).click();
	const session = page.getByRole('form', { name: 'New session' });
	await expect(session.getByRole('radio', { name: 'pi' })).toBeChecked();
	await expect(session.getByRole('combobox', { name: 'pi model' })).toHaveText('local/fast');
	const go = () => session.getByRole('button', { name: 'Start', exact: true }).click();
	await starts('TerminalService/StartTerminal', go, { kind: 'pi', model: 'local/fast' });
	await session.getByRole('radio', { name: 'Claude Code' }).check();
	await starts('TerminalService/StartTerminal', go, { kind: 'claude' });

	await call('SettingsService/UpdateSettings', { settings: { terminals: { claudeCommand: fake, piCommand: fake } } });
	const { goal, sessionId } = await call('GoalService/StartSetup', { issueId: issue, kind: 'claude', model: '' });
	await call('GoalService/EndGoal', { id: goal.id, reason: 'over' });
	await page.goto(`/local/goal?id=${goal.id}`);
	await starts('GoalService/ContinueGoal', () => button('Continue as new goal with pi').click(), { id: goal.id, kind: 'pi', model: 'local/fast' });
	await pick('Claude Code');
	await starts('GoalService/ContinueGoal', () => button('Continue as new goal with Claude Code').click(), { id: goal.id, kind: 'claude' });
	await page.request.post('/api/anvil.v1.TerminalService/CancelSession', { data: { id: sessionId } });
	await call('LocalService/RemoveRepo', { path: cwd });
});
