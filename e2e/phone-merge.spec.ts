// Merging a pull request on a phone, and its other actions, in WebKit, against a Forgejo that applies what it is sent.
import { devices, type Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { expect, test } from './anvil.ts';
import { fits, ok } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const TOKEN = 'e2e-phone-merge-token-41d9';
const HEAD = 'headm1';
let forgejo: Server;
let base = '';
/** What the writes changed. */
let state: Record<string, unknown> = {};
let writes: { call: string; body: Record<string, any> }[] = [];
let ci = 'success';
let scheduled = false;
let branch = true;
/** main asks for passing checks, and lets an administrator (the reader) past. */
let rule = false;
/** The forge refuses the next writes with this. */
let refuse = '';

function reset() {
	state = {};
	writes = [];
	ci = 'success';
	scheduled = false;
	branch = true;
	rule = false;
	refuse = '';
}
const calls = () => writes.map((w) => w.call);

const pr = () => {
	const repository = { full_name: 'team/ship', name: 'ship', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/ship/pulls/1`,
		title: 'Ship the button',
		body: '',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: '2026-12-01T09:00:00Z',
		updated_at: `2026-12-01T10:00:${String(writes.length).padStart(2, '0')}Z`,
		labels: [],
		assignees: [],
		requested_reviewers: [],
		comments: 0,
		review_comments: 0,
		additions: 2,
		deletions: 2,
		changed_files: 2,
		base: { ref: 'main', sha: 'basem', repo: repository },
		head: { ref: 'button', sha: HEAD, repo: repository },
		...state
	};
};
const diff = ['a.ts', 'b.ts'].flatMap((f) => [`diff --git a/${f} b/${f}`, 'index 1111111..2222222 100644', `--- a/${f}`, `+++ b/${f}`, '@@ -1 +1 @@', '-a', '+b']).join('\n') + '\n';

test.beforeAll(async () => {
	forgejo = createServer(async (req, res) => {
		const path = (req.url ?? '').split('?')[0];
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
		const repo = '/api/v1/repos/team/ship';
		const one = `${repo}/pulls/1`;
		if (req.method !== 'GET') {
			let raw = '';
			for await (const c of req) raw += c;
			const body = JSON.parse(raw || '{}') as Record<string, any>;
			writes.push({ call: `${req.method} ${path.replace(repo, '')}${new URL(req.url!, base).search}`, body });
			if (refuse) return json({ message: refuse }, path.endsWith('/merge') ? 405 : 422);
			if (path === one) {
				if (body.title) state = { ...state, title: body.title, draft: /^wip:/i.test(body.title) };
				if (body.state) state = { ...state, state: body.state };
				return json(pr(), 201);
			}
			if (path === `${one}/merge` && req.method === 'DELETE') {
				scheduled = false;
				res.statusCode = 204;
				return res.end();
			}
			if (path === `${one}/merge`) {
				if (body.merge_when_checks_succeed) scheduled = true;
				else state = { ...state, merged: true, state: 'closed' };
				return json({}, scheduled ? 201 : 200);
			}
			if (path === `${one}/update`) return json({});
			if (path === `${repo}/issues/1/comments`) return json({ id: 1, body: body.body }, 201);
			if (path === `${repo}/branches/button`) {
				branch = false;
				res.statusCode = 204;
				return res.end();
			}
			return json({ message: 'not found' }, 404);
		}
		if (path === one) return json(pr());
		if (rule && path === `${repo}/branches/main`) return json({ name: 'main', protected: true, enable_status_check: true, effective_branch_protection_name: 'main' });
		if (rule && path === `${repo}/branch_protections/main`) return json({ rule_name: 'main', enable_status_check: true, apply_to_admins: false });
		if (path === `${one}.diff`) return res.end(diff);
		if (path === repo) return json({ full_name: 'team/ship', default_branch: 'main', permissions: { push: true, admin: rule }, allow_merge_commits: true, allow_squash_merge: true, default_merge_style: 'squash' });
		if (path === `${repo}/branches/button`) return branch ? json({ name: 'button', commit: { id: HEAD } }) : json({ message: 'not found' }, 404);
		const statuses = [{ id: 1, context: 'ci/test', status: ci, created_at: '2026-12-01T10:00:00Z', updated_at: '2026-12-01T10:00:00Z' }];
		if (path === `${repo}/commits/${HEAD}/status`) return json({ sha: HEAD, state: ci, statuses });
		if (path === `${repo}/statuses/${HEAD}`) return json(statuses);
		if (path === `${repo}/actions/runs`) return json({ total_count: 0, workflow_runs: [] });
		if (path.endsWith('/issues/1/timeline')) return json(scheduled ? [{ type: 'pull_scheduled_merge', created_at: '2026-12-01T10:00:00Z' }] : []);
		if (/\/(comments|commits|reviews)$/.test(path)) return json([]);
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

async function open(page: Page) {
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
	await page.goto('/pr/team/ship/1');
}
const sheet = (page: Page) => page.getByRole('dialog');
const foot = (page: Page) => page.getByTestId('merge-foot');
/** The state in the top bar, under the title. */
const bar = (page: Page) => page.locator('header');

test('a merge happens only from its confirming sheet, now or when checks succeed', async ({ page }) => {
	reset();
	ci = 'pending';
	const ref = { owner: 'team', repo: 'ship', index: 1 };
	await open(page);
	await expect(foot(page)).toBeVisible();
	await ok(page, 'PrService/SetViewed', { pr: ref, paths: ['a.ts'], viewed: true });
	await ok(page, 'PrService/SaveDraft', { pr: ref, draft: { path: 'a.ts', side: 'after', line: 1, body: 'Why b?', headSha: HEAD } });
	await page.reload();

	// Checks run: the foot offers to wait for them, the menu to merge now. Dismissed either way, nothing is sent.
	const later = foot(page).getByRole('button', { name: 'Merge when checks succeed…' });
	await later.tap();
	await expect(sheet(page)).toHaveAccessibleName('Merge #1 when checks succeed?');
	await expect(sheet(page)).toContainText('You’ve viewed 1 of 2 files. You have 1 unsent comment.');
	await sheet(page).getByRole('button', { name: 'Close' }).tap();
	await expect(sheet(page)).toHaveCount(0);
	await page.getByRole('button', { name: 'More actions' }).tap();
	await sheet(page).getByRole('button', { name: 'Merge…', exact: true }).tap();
	await expect(sheet(page)).toHaveAccessibleName('Merge #1?');
	await page.keyboard.press('Escape');
	await expect(sheet(page)).toHaveCount(0);

	// Confirmed, it waits for its checks; cancelled, it can be asked for again.
	await later.tap();
	await sheet(page).getByRole('button', { name: 'Merge when checks succeed', exact: true }).tap();
	await expect(page.getByText('Merges when its checks succeed.')).toBeVisible();
	expect(calls()).toEqual(['POST /pulls/1/merge']);
	expect(writes[0].body).toMatchObject({ Do: 'squash', merge_when_checks_succeed: true, head_commit_id: HEAD });
	await foot(page).getByRole('button', { name: 'Cancel auto-merge' }).tap();
	await expect(later).toBeVisible();
	expect(calls()).toEqual(['POST /pulls/1/merge', 'DELETE /pulls/1/merge']);

	// Now: the checks passed, and the forge refuses first.
	ci = 'success';
	await page.reload();
	const now = foot(page).getByRole('button', { name: 'Merge…', exact: true });
	await now.tap();
	await fits(page, 'the merge sheet');
	const style = sheet(page).getByRole('combobox', { name: 'Merge style' });
	await expect(style).toHaveValue('squash');
	await sheet(page).getByLabel('Commit title').fill('Ship it');
	await sheet(page).getByLabel('Commit message').fill('With a button.');
	// Enter in the title is the keyboard's, not a confirmation.
	await sheet(page).getByLabel('Commit title').press('Enter');
	await sheet(page).getByRole('switch', { name: 'Delete the branch after' }).tap();
	refuse = 'Not all required status checks have passed';
	await sheet(page).getByRole('button', { name: 'Confirm merge' }).tap();
	await expect(sheet(page).getByRole('alert')).toContainText('Forgejo would not merge it now');
	expect(calls()).toHaveLength(3);
	await expect(bar(page)).toContainText('open');
	// Dismissed, the page still says why.
	await sheet(page).getByRole('button', { name: 'Close' }).tap();
	await expect(foot(page).getByRole('alert')).toContainText('Forgejo would not merge it now');

	refuse = '';
	await now.tap();
	await expect(sheet(page).getByRole('alert')).toHaveCount(0);
	await style.selectOption('merge');
	await sheet(page).getByLabel('Commit title').fill('Ship it');
	await sheet(page).getByLabel('Commit message').fill('With a button.');
	await sheet(page).getByRole('switch', { name: 'Delete the branch after' }).tap();
	await sheet(page).getByRole('button', { name: 'Confirm merge' }).tap();
	await expect(bar(page)).toContainText('merged');
	await expect(foot(page)).toHaveCount(0);
	expect(calls()).toHaveLength(4);
	expect(writes[3].body).toMatchObject({ Do: 'merge', MergeTitleField: 'Ship it', MergeMessageField: 'With a button.', delete_branch_after_merge: true, head_commit_id: HEAD });
});

test('the menu has every other action and says why one cannot run', async ({ page }) => {
	reset();
	await open(page);
	await expect(foot(page)).toBeVisible();
	const more = page.getByRole('button', { name: 'More actions' });
	const act = async (name: string) => {
		await more.tap();
		await sheet(page).getByRole('button', { name, exact: true }).tap();
	};
	const done = (word: string) => Promise.all([expect(sheet(page)).toHaveCount(0), expect(bar(page)).toContainText(word)]);

	await more.tap();
	await expect(sheet(page).getByRole('link', { name: 'Open in Forgejo' })).toHaveAttribute('href', `${base}/team/ship/pulls/1`);
	await fits(page, 'the menu');
	// Refused: the menu stays, and says why.
	refuse = 'the forge said no';
	await sheet(page).getByRole('button', { name: 'Convert to draft' }).tap();
	await expect(sheet(page).getByRole('alert')).toBeVisible();
	refuse = '';
	await sheet(page).getByRole('button', { name: 'Convert to draft' }).tap();
	await done('draft');
	// A draft cannot merge: the button says why.
	await expect(foot(page)).toContainText('Mark this PR ready for review first.');
	await expect(foot(page).getByRole('button')).toBeDisabled();
	await act('Mark ready for review');
	await done('open');
	await act('Update branch by merge');
	await done('open');
	await act('Update branch by rebase');
	await done('open');
	expect(calls().slice(-2)).toEqual(['POST /pulls/1/update?style=merge', 'POST /pulls/1/update?style=rebase']);

	// Close asks in a sheet, and takes a comment.
	writes = [];
	await act('Close without merging…');
	await expect(sheet(page)).toHaveAccessibleName('Close #1 without merging?');
	await fits(page, 'the close sheet');
	await sheet(page).getByRole('button', { name: 'Close', exact: true }).tap();
	await expect(sheet(page)).toHaveCount(0);
	expect(calls()).toEqual([]);
	await act('Close without merging…');
	await sheet(page).getByLabel('Closing comment').fill('Superseded by #2');
	await sheet(page).getByRole('button', { name: 'Close pull request' }).tap();
	await done('closed');
	expect(writes.map((w) => [w.call, w.body.body ?? w.body.state])).toEqual([['POST /issues/1/comments', 'Superseded by #2'], ['PATCH /pulls/1', 'closed']]);

	await act('Reopen');
	await done('open');
	await act('Close without merging…');
	await sheet(page).getByRole('button', { name: 'Close pull request' }).tap();
	await done('closed');
	await act('Delete branch');
	await done('closed');
	expect(calls()).toContain('DELETE /branches/button');
	// Its branch is gone: each says why it cannot run, and is no button.
	await more.tap();
	await expect(sheet(page)).toContainText('Its branch is deleted. Restore the branch on Forgejo first.');
	await expect(sheet(page)).toContainText('The branch is already deleted.');
	await expect(sheet(page).getByRole('button', { name: /Reopen|Delete branch/ })).toHaveCount(0);
});

test('merge anyway is in the menu, says what it skips, and a refusal merges nothing', async ({ page }) => {
	reset();
	rule = true;
	ci = 'pending';
	await open(page);
	await expect(foot(page).getByRole('button', { name: 'Merge when checks succeed…' })).toBeVisible();
	await page.getByRole('button', { name: 'More actions' }).tap();
	await sheet(page).getByRole('button', { name: 'Merge anyway…' }).tap();
	await expect(sheet(page)).toHaveAccessibleName('Merge #1 anyway?');
	await expect(sheet(page)).toContainText(`Required checks haven’t passed on ${HEAD}. If main has CI of its own, it runs after the merge.`);
	await fits(page, 'the merge anyway sheet');
	refuse = 'not allowed';
	const confirm = sheet(page).getByRole('button', { name: 'Merge anyway' });
	await confirm.tap();
	await expect(sheet(page).getByRole('alert')).toContainText('nothing was merged');
	await expect(bar(page)).toContainText('open');
	refuse = '';
	await confirm.tap();
	await expect(bar(page)).toContainText('merged');
	expect(writes.at(-1)!.body).toMatchObject({ Do: 'squash', force_merge: true, head_commit_id: HEAD });
});
