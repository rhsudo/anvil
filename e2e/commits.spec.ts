import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

// The Commits tab: three commits (the first one initial), one commit's diff at a time, and Viewed marks that belong to
// the commit, not to the PR.
const TOKEN = 'e2e-commits-token-5c3e';
const sha = (n: number) => n.toString(16).padStart(40, '0');
let forgejo: Server;
let base = '';

const commit = (n: number, parents: number[], message: string) => ({
	sha: sha(n),
	html_url: `${base}/team/com/commit/${sha(n)}`,
	author: { login: 'ana' },
	parents: parents.map((p) => ({ sha: sha(p) })),
	commit: {
		message,
		author: { name: 'Ana', date: `2026-11-0${n}T10:00:00Z` },
		committer: { name: 'Ana', date: `2026-11-0${n}T10:00:00Z` }
	}
});
const fileDiff = (path: string, hunk: string[]) =>
	[`diff --git a/${path} b/${path}`, 'index 1111111..2222222 100644', `--- a/${path}`, `+++ b/${path}`, ...hunk, ''].join('\n');
const added = (path: string, lines: string[]) =>
	[
		`diff --git a/${path} b/${path}`,
		'new file mode 100644',
		'index 0000000..1111111',
		'--- /dev/null',
		`+++ b/${path}`,
		`@@ -0,0 +1,${lines.length} @@`,
		...lines.map((l) => `+${l}`),
		''
	].join('\n');
const A_HUNK = ['@@ -1,2 +1,2 @@', ' const a = 1;', '-const b = 2;', '+const b = 3;'];

const pr = () => {
	const repository = {
		full_name: 'team/com',
		name: 'com',
		owner: { login: 'team' }
	};
	return {
		number: 1,
		html_url: `${base}/team/com/pulls/1`,
		title: 'Three commits',
		body: '',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: '2026-11-01T09:00:00Z',
		updated_at: '2026-11-03T10:00:00Z',
		labels: [],
		requested_reviewers: [],
		comments: 0,
		review_comments: 0,
		additions: 2,
		deletions: 1,
		changed_files: 2,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: 'three', sha: sha(3), repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? '';
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		// Newest first, as Forgejo lists them.
		const commits = [commit(3, [2], 'Docs\n'), commit(2, [1], 'Bump b\n\nThree is right.\n'), commit(1, [], 'Start\n')];
		const repo = '/api/v1/repos/team/com';
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([], 0);
		if (path === `${repo}/pulls/1`) return json(pr());
		if (path === `${repo}/pulls/1.diff`) return res.end(fileDiff('src/a.ts', A_HUNK) + added('docs/x.md', ['# X']));
		if (path === `${repo}/pulls/1/commits`) return json(commits, commits.length);
		if (path === `${repo}/git/commits/${sha(1)}.diff`) return res.end(added('src/a.ts', ['const a = 1;', 'const b = 2;']));
		if (path === `${repo}/git/commits/${sha(2)}.diff`) return res.end(fileDiff('src/a.ts', A_HUNK));
		if (path === `${repo}/git/commits/${sha(3)}.diff`) return res.end(added('docs/x.md', ['# X']));
		if (path === `${repo}/raw/src/a.ts`) return res.end('const a = 1;\nconst b = 3;\n');
		if (path === `${repo}/issues/1/timeline`) return json([], 0);
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

test('the Commits tab shows one commit at a time, with its own Viewed marks', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/com/1?tab=commits');
	const rows = page.getByTestId('commit-row');
	await expect(rows).toHaveCount(3);
	await expect(rows.nth(0)).toContainText('Docs');
	await expect(rows.nth(2)).toContainText('Start');
	// The newest opens first.
	await expect(rows.nth(0)).toHaveAttribute('aria-pressed', 'true');
	await expect(page.getByRole('heading', { name: 'Docs' })).toBeVisible();

	await rows.nth(1).click();
	await expect(page).toHaveURL(new RegExp(`tab=commits&commit=${sha(2)}$`));
	await expect(page.getByRole('heading', { name: 'Bump b' })).toBeVisible();
	await expect(page.getByText('Three is right.')).toBeVisible();
	await expect(page.getByTestId('commit-baseline')).toHaveText(/Parent 0000000 → 0000000/);
	const commits = page.getByTestId('commit-scroller');
	await expect(commits.getByTestId('diff-hunk')).toHaveCount(1);

	await expect(rows.nth(1).getByTestId('commit-unread')).toBeVisible();
	await commits.getByRole('checkbox', { name: 'Viewed src/a.ts' }).check();
	await expect(commits.getByTestId('diff-hunk')).toHaveCount(0);
	await expect(page.getByTestId('commit-all-viewed')).toBeVisible();
	await expect(rows.nth(1).getByTestId('commit-unread')).toHaveCount(0);

	// The PR's own file is not viewed.
	await page.getByRole('link', { name: /^Changes/ }).click();
	await expect(page.getByTestId('diff-scroller').getByRole('checkbox', { name: 'Viewed src/a.ts' })).not.toBeChecked();

	// A reload keeps the commit and its marks.
	await page.goto(`/pr/team/com/1?tab=commits&commit=${sha(2)}`);
	await expect(page.getByRole('heading', { name: 'Bump b' })).toBeVisible();
	await expect(page.getByTestId('commit-scroller').getByRole('checkbox', { name: 'Viewed src/a.ts' })).toBeChecked();

	// The initial commit has no parent.
	await rows.nth(2).click();
	await expect(page.getByTestId('commit-baseline')).toHaveText('Initial commit');
});

test("a commit's mark made on another device shows when the reader comes back, and folds nothing being read", async ({ page }) => {
	await signIn(page);
	const pr = { owner: 'team', repo: 'com', index: 1 };
	const elsewhere = async (viewed: boolean) => expect((await page.request.post('/api/anvil.v1.PrService/SetViewed', { data: { pr, paths: ['src/a.ts'], viewed, commit: sha(2) } })).ok()).toBe(true);
	const comeBack = () => page.evaluate(() => window.dispatchEvent(new Event('focus')));
	await page.goto(`/pr/team/com/1?tab=commits&commit=${sha(2)}`);
	await expect(page.getByRole('heading', { name: 'Bump b' })).toBeVisible();
	await elsewhere(false);
	await page.reload();
	const code = page.getByTestId('commit-scroller');
	const viewed = code.getByRole('checkbox', { name: 'Viewed src/a.ts' });
	const unread = page.getByTestId('commit-row').nth(1).getByTestId('commit-unread');
	await expect(code.getByTestId('diff-hunk')).toHaveCount(1);
	await expect(unread).toBeVisible();

	await elsewhere(true);
	await comeBack();
	await expect(viewed).toBeChecked();
	await expect(unread).toHaveCount(0);
	await expect(code.getByTestId('diff-hunk')).toHaveCount(1);
	// Marked here, it folds as it always does.
	await viewed.click();
	await expect(viewed).not.toBeChecked();
	await viewed.click();
	await expect(code.getByTestId('diff-hunk')).toHaveCount(0);
	await expect(page.getByTestId('commit-all-viewed')).toBeVisible();
});
