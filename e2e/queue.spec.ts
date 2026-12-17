import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { inFilters, pick } from './filters.ts';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'e2e-queue-token-81af';

// A Forgejo with two PRs waiting on the reader's review. The Anvil server calls it, not the browser.
let forgejo: Server;
let base = '';

const pr = (n: number, author: string, branch = 'main') => {
	const repository = { full_name: 'team/app', name: 'app', owner: { login: 'team' } };
	return {
		number: n,
		html_url: `${base}/team/app/pulls/${n}`,
		title: `Change ${n} by ${author}`,
		body: '',
		user: { login: author },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: new Date(Date.now() - 86_400_000).toISOString(),
		updated_at: new Date(Date.now() - 3_600_000).toISOString(),
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		base: { ref: branch, sha: 'base', repo: repository },
		head: { ref: `b${n}`, sha: `head${n}`, repo: repository }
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
		const prs = [pr(1, 'ana'), pr(2, 'ben', 'release/1')];
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const hits = req.url?.includes('review_requested=true')
				? prs.map((p) => ({ number: p.number, updated_at: p.updated_at, repository: { full_name: 'team/app' } }))
				: [];
			return json(hits, hits.length);
		}
		const one = /^\/api\/v1\/repos\/team\/app\/pulls\/(\d+)$/.exec(path);
		if (one) return json(prs.find((p) => p.number === Number(one[1])));
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [{ status: 'success', context: 'ci' }] });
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

const rows = (page: Page) => page.getByTestId('queue-row');
const row = (page: Page, n: number) => page.locator(`[data-testid="queue-row"][data-url$="/pulls/${n}"]`);

test('the queue lists, filters, saves a view, stars, snoozes and mutes, and keeps it all across a reload', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await expect(rows(page)).toHaveCount(2);
	await expect(row(page, 1)).toContainText('Change 1 by ana');
	await expect(row(page, 1)).toContainText('review-requested');

	// Filters narrow the list on the server; clearing restores it.
	await page.getByLabel('Search', { exact: true }).fill('ben');
	await expect(rows(page)).toHaveCount(1);
	await page.getByLabel('Search', { exact: true }).fill('');
	await expect(rows(page)).toHaveCount(2);
	await pick(page, 'Author', 'ana');
	await expect(rows(page)).toHaveCount(1);
	await expect(page.getByTestId('description')).toContainText('ana');

	// Save it as a view; it survives a reload; a draft change can be reset; then delete it.
	await page.getByLabel('New view name').fill('Ana');
	await page.getByRole('button', { name: 'Save view' }).click();
	const tab = page.getByRole('navigation', { name: 'Saved views' }).getByRole('button', { name: /^Ana \(1\)/ });
	await expect(tab).toHaveAttribute('aria-current', 'page');
	await page.reload();
	await expect(tab).toHaveAttribute('aria-current', 'page');
	await expect(rows(page)).toHaveCount(1);
	await inFilters(page, async (sheet) => {
		await sheet.getByLabel('Target branch').fill('release/*');
		await sheet.getByLabel('Target branch').press('Tab');
	});
	await expect(rows(page)).toHaveCount(0);
	await page.getByRole('button', { name: 'Reset' }).click();
	await expect(rows(page)).toHaveCount(1);
	await page.getByRole('button', { name: 'Delete view' }).click();
	await expect(tab).toHaveCount(0);
	await pick(page, 'Author', 'Anyone');
	await expect(rows(page)).toHaveCount(2);

	// Star #2: it moves first and stays starred after a reload.
	await row(page, 2).getByRole('button', { name: 'Star #2' }).click();
	await expect(rows(page).first()).toHaveAttribute('data-url', /\/pulls\/2$/);
	await page.reload();
	await expect(row(page, 2).getByRole('button', { name: 'Unstar #2' })).toHaveAttribute('aria-pressed', 'true');
	await row(page, 2).getByRole('button', { name: 'Unstar #2' }).click();
	await expect(row(page, 2).getByRole('button', { name: 'Star #2' })).toBeVisible();

	// Snooze #1 until tomorrow: it leaves the list for Snoozed, survives a reload, and Unsnooze brings it back.
	// In a short window the menu opens above its button, whole, rather than clipped by the grid's scroll.
	await page.setViewportSize({ width: 1280, height: 420 });
	// Snooze and Mute show over the card on hover.
	await row(page, 1).hover();
	await row(page, 1).getByText('Snooze…').click();
	await expect(row(page, 1).getByRole('group', { name: 'Snooze #1' })).toBeInViewport({ ratio: 1 });
	await row(page, 1).getByRole('button', { name: /^Tomorrow morning/ }).click();
	await page.setViewportSize({ width: 1280, height: 720 });
	await expect(row(page, 1)).toHaveCount(0);
	// The row leaves at once (optimistic); the count is the server's. A reload before it could cancel the request.
	await expect(page.getByText(/^Snoozed \(1\)/)).toBeVisible();
	await page.reload();
	await expect(row(page, 1)).toHaveCount(0);
	await page.getByText(/^Snoozed \(1\)/).click();
	await expect(page.getByTestId('snoozed')).toContainText('Change 1 by ana');
	await page.getByTestId('snoozed').getByRole('button', { name: 'Unsnooze' }).click();
	await expect(row(page, 1)).toHaveCount(1);

	// Mute #2: hidden, still hidden after a reload, and Unmute brings it back.
	await row(page, 2).hover();
	await row(page, 2).getByRole('button', { name: 'Mute' }).click();
	await expect(row(page, 2)).toHaveCount(0);
	await expect(page.getByText(/^Muted \(1\)/)).toBeVisible();
	await page.reload();
	await expect(row(page, 2)).toHaveCount(0);
	await page.getByText(/^Muted \(1\)/).click();
	await page.getByTestId('muted').getByRole('button', { name: 'Unmute' }).click();
	await expect(row(page, 2)).toHaveCount(1);
});
