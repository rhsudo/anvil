import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'e2e-overview-token-5c2e';

// A Forgejo with one PR for each lane: #1 asks the reader for review, #2 is theirs with a failing check, #3 is theirs
// and approved, #4 is theirs and waits on a requested reviewer and running checks.
let forgejo: Server;
let base = '';

const recent = () => new Date(Date.now() - 3_600_000).toISOString();
const pr = (n: number, author: string, extra: Record<string, unknown> = {}) => {
	const repository = { full_name: 'team/app', name: 'app', owner: { login: 'team' } };
	return {
		number: n,
		html_url: `${base}/team/app/pulls/${n}`,
		title: `Lane PR ${n}`,
		body: '',
		user: { login: author },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: recent(),
		updated_at: recent(),
		labels: [],
		requested_reviewers: [],
		comments: 0,
		review_comments: 0,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: `b${n}`, sha: `head${n}`, repo: repository },
		...extra
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? ''; // forgejo-api always appends '?'
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		const prs = [
			pr(1, 'ana', { requested_reviewers: [{ login: 'me' }] }),
			pr(2, 'me'),
			pr(3, 'me'),
			pr(4, 'me', { requested_reviewers: [{ login: 'cy' }] })
		];
		const hit = (p: ReturnType<typeof pr>) => ({ number: p.number, updated_at: p.updated_at, repository: { full_name: 'team/app' } });
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const hits = req.url?.includes('review_requested=true')
				? [hit(prs[0])]
				: req.url?.includes('created=true')
					? prs.slice(1).map(hit)
					: [];
			return json(hits, hits.length);
		}
		const one = /^\/api\/v1\/repos\/team\/app\/pulls\/(\d+)$/.exec(path);
		if (one) return json(prs.find((p) => p.number === Number(one[1])));
		if (path === '/api/v1/repos/team/app/pulls/3/reviews') {
			const approval = { id: 1, user: { login: 'ben' }, state: 'APPROVED', submitted_at: recent(), commit_id: 'head3', official: true, dismissed: false };
			return json([approval], 1);
		}
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) {
			const status = path.includes('/head2/') ? 'failure' : path.includes('/head4/') ? 'pending' : 'success';
			return json({ statuses: [{ status, context: 'ci' }] });
		}
		if (path.includes('/git/commits/')) return json({ author: { login: 'x' }, committer: { login: 'x' }, commit: {} });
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

const lane = (page: Page, id: string) => page.locator(`[data-testid="lane"][data-lane="${id}"]`);
const laneRow = (page: Page, id: string, n: number) => lane(page, id).locator(`[data-testid="overview-row"][data-url$="/pulls/${n}"]`);

test('the Overview puts each PR in its lane, opens a lane in the queue, and snoozes from a row', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Overview', exact: true }).click();
	await expect(laneRow(page, 'review', 1)).toBeVisible();
	await expect(laneRow(page, 'fix', 2)).toBeVisible();
	await expect(laneRow(page, 'merge', 3)).toBeVisible();
	await expect(lane(page, 'answer')).toContainText('Nothing');
	await expect(page.getByTestId('briefing')).not.toBeEmpty();
	// Merge is offered where the server says the row can merge: the ready Merge row, not a Review row.
	await expect(laneRow(page, 'merge', 3).getByRole('button', { name: 'Merge', exact: true })).toHaveCount(1);
	await expect(laneRow(page, 'review', 1).getByRole('button', { name: 'Merge', exact: true })).toHaveCount(0);
	// It opens the merge sheet (or, when Forgejo says no, why), over the page; Escape closes it.
	await laneRow(page, 'merge', 3).getByRole('button', { name: 'Merge', exact: true }).click();
	await expect(page.getByRole('dialog', { name: 'Merge #3' })).toBeVisible();
	await page.keyboard.press('Escape');
	await expect(page.getByRole('dialog', { name: 'Merge #3' })).toBeHidden();

	// Waiting starts open, so your own PRs show; a collapse is kept across a reload.
	await expect(laneRow(page, 'waiting', 4)).toBeVisible();
	await lane(page, 'waiting').locator('button[aria-expanded]').click();
	await expect(laneRow(page, 'waiting', 4)).toHaveCount(0);
	await page.reload();
	await expect(laneRow(page, 'review', 1)).toBeVisible();
	await expect(laneRow(page, 'waiting', 4)).toHaveCount(0);
	await lane(page, 'waiting').locator('button[aria-expanded]').click();
	await expect(laneRow(page, 'waiting', 4)).toBeVisible();

	// A lane's count opens the queue filtered to that lane; clearing its chip lifts the filter.
	await lane(page, 'fix').getByRole('button', { name: /open all 1 in the queue/ }).click();
	await expect(page).toHaveURL(/\/queue$/);
	await expect(page.getByTestId('queue-row')).toHaveCount(1);
	await expect(page.locator('[data-testid="queue-row"][data-url$="/pulls/2"]')).toBeVisible();
	await page.getByRole('button', { name: 'Clear Overview: Fix' }).click();
	await expect(page.getByTestId('queue-row')).toHaveCount(4);

	// Snooze #1 from its Overview row: it leaves Review; unsnooze it from the queue to leave the account clean.
	await page.getByRole('link', { name: 'Overview', exact: true }).click();
	await laneRow(page, 'review', 1).getByText('Snooze…').click();
	await laneRow(page, 'review', 1).getByRole('button', { name: /^Tomorrow morning/ }).click();
	await expect(laneRow(page, 'review', 1)).toHaveCount(0);
	await expect(lane(page, 'review')).toContainText('Nothing');
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await page.getByText(/^Snoozed \(1\)/).click();
	await page.getByTestId('snoozed').getByRole('button', { name: 'Unsnooze' }).click();
	await expect(page.getByTestId('queue-row')).toHaveCount(4);
});
