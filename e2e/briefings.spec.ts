import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { choose, combobox } from './combobox.ts';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

// Briefings on the queue: Brief all with the fake pi (tests/fake-pi/briefing-reply.txt and daily-reply.txt).
const TOKEN = 'e2e-briefings-token-71c2';
let forgejo: Server;
let base = '';

const diff = 'diff --git a/src/a.ts b/src/a.ts\nindex 1111111..2222222 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-1\n+2\n';
const pr = (number: number) => {
	const repository = { full_name: 'team/brief', name: 'brief', owner: { login: 'team' } };
	return {
		number,
		html_url: `${base}/team/brief/pulls/${number}`,
		title: `Change ${number}`,
		body: 'Why.',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: new Date(Date.now() - 86_400_000).toISOString(),
		updated_at: new Date(Date.now() - 3_600_000 * number).toISOString(),
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 1,
		deletions: 1,
		merge_base: 'mb',
		base: { ref: 'main', sha: 'mb', repo: repository },
		head: { ref: `b${number}`, sha: `head${number}`, repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = (req.url ?? '').split('?')[0];
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const hits = req.url?.includes('review_requested=true')
				? [1, 2].map((n) => ({ number: n, updated_at: pr(n).updated_at, repository: { full_name: 'team/brief' } }))
				: [];
			return json(hits, hits.length);
		}
		const one = /^\/api\/v1\/repos\/team\/brief\/pulls\/(\d+)(\.diff)?$/.exec(path);
		if (one) return one[2] ? res.end(diff) : json(pr(Number(one[1])));
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [] });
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
	// Another section keeps the edit above: Save saves every section.
	await page.getByRole('link', { name: 'Briefings', exact: true }).click();
	await expect(combobox(page, 'Briefing model')).toBeEnabled();
	await choose(page, 'Briefing model', /· local\/fast$/);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.getByRole('link', { name: 'Forgejo', exact: true }).click();
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

test('Brief all briefs the queue and writes a daily briefing; a second click only writes the daily briefing', async ({ page }) => {
	await signIn(page);
	// The Overview's Briefing box before any briefing: its height stays when the daily briefing arrives.
	await page.goto('/overview');
	const box = page.getByTestId('briefing-box');
	await expect(box).toContainText('No briefing yet.');
	const empty = (await box.boundingBox())!.height;
	await page.goto('/queue');
	const rows = page.getByTestId('queue-row');
	await expect(rows).toHaveCount(2);
	const briefings = page.getByTestId('briefings');
	await briefings.getByRole('button', { name: 'Brief 2 PRs' }).click();

	await expect(rows.getByTestId('briefing').first()).toContainText('Uploads now retry three times', { timeout: 15_000 });
	// With every PR briefed, the button writes the daily briefing only; that briefing tops the Overview.
	await expect(briefings.getByRole('button', { name: 'Write briefing' })).toBeVisible();
	await briefings.getByRole('link', { name: 'Briefing → Overview' }).click();
	await expect(page.getByTestId('daily-briefing')).toContainText('start with the upload retries');
	await expect(page.getByTestId('daily-briefing').getByRole('link', { name: /^team\/brief#/ })).toHaveCount(1);
	await expect(box.getByTestId('daily-briefing')).toBeVisible();
	expect((await box.boundingBox())!.height).toBe(empty);
	await page.goto('/queue');

	// The summary line opens the briefing inside its PR's card.
	await rows.first().getByTestId('briefing').getByRole('button').first().click();
	const detail = rows.first().getByTestId('briefing-detail');
	await expect(detail).toContainText('retry policy');
	await expect(detail).toContainText('Check that a retry cannot duplicate an upload.');
	await expect(detail).toContainText('Briefing model: local/fast');

	// The Ready chip filters the queue.
	await briefings.getByRole('button', { name: 'None 0' }).click();
	await expect(rows).toHaveCount(0);
	await briefings.getByRole('button', { name: 'Ready 2' }).click();
	await expect(rows).toHaveCount(2);
	await briefings.getByRole('button', { name: 'All', exact: true }).click();
});
