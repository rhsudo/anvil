// G16b: the donor's queue browser checks for flows Anvil has: pr-list-sort, queue-grouping, label-filter,
// queue-metadata (Conflicts filter), pr-inactivity, the host sync checks (Refresh, rows arriving without a reload) and
// optimistic-actions (star and mute revert on failure), response-filter. Names of the donor files are in docs/parity.md, Donor tests.
// Left out: label Any/All (Anvil's queue picks one label or none), the sync line ageing (its text comes from the server),
// group collapse (Anvil has none), snooze Undo (Anvil has no Undo; the UndoSnooze call is unused).
import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { pick } from './filters.ts';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'e2e-queue-filters-token-5c2d';
const HOUR = 3_600_000;
const DAY = 24 * HOUR;

let forgejo: Server;
let base = '';
/** My own PR #6, with changes requested on it; listed only while the response test runs. */
let mine = false;
const MINE: Pr = { n: 6, repo: 'team/app', author: 'me', created: 2 * HOUR, updated: HOUR };

interface Pr {
	n: number;
	repo: string;
	author: string;
	created: number;
	updated: number;
	labels?: string[];
	mergeable?: boolean;
}

// Ages are from the time the spec starts. #4 has not moved for 40 days, past the default 30.
const start = Date.now();
const prs: Pr[] = [
	{ n: 1, repo: 'team/app', author: 'ana', created: 3 * DAY, updated: HOUR, labels: ['bug'] },
	{ n: 2, repo: 'team/app', author: 'ben', created: 1 * DAY, updated: 2 * HOUR, mergeable: false },
	{ n: 3, repo: 'team/lib', author: 'cy', created: 2 * DAY, updated: 3 * HOUR, labels: ['feature'] },
	{ n: 4, repo: 'team/app', author: 'dee', created: 50 * DAY, updated: 40 * DAY }
];

const json = (p: Pr) => {
	const [owner, name] = p.repo.split('/');
	const repository = { full_name: p.repo, name, owner: { login: owner } };
	return {
		number: p.n,
		html_url: `${base}/${p.repo}/pulls/${p.n}`,
		title: `Change ${p.n} by ${p.author}`,
		body: '',
		user: { login: p.author },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: p.mergeable ?? true,
		created_at: new Date(start - p.created).toISOString(),
		updated_at: new Date(start - p.updated).toISOString(),
		labels: (p.labels ?? []).map((l, i) => ({ id: i + 1, name: l, color: '00aabb' })),
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: `b${p.n}`, sha: `qf${p.n}`, repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? '';
		const send = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (req.headers.authorization !== `token ${TOKEN}` && path !== '/api/v1/version') {
			res.statusCode = 401;
			return send({ message: 'user does not exist' });
		}
		if (path === '/api/v1/version') return send({ version: '15.0.11' });
		if (path === '/api/v1/user') return send({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const listed = req.url?.includes('review_requested=true') ? prs : mine && req.url?.includes('created=true') ? [MINE] : [];
			const hits = listed.map((p) => ({ number: p.n, updated_at: json(p).updated_at, repository: { full_name: p.repo } }));
			return send(hits, hits.length);
		}
		const one = /^\/api\/v1\/repos\/([^/]+\/[^/]+)\/pulls\/(\d+)$/.exec(path);
		if (one) {
			const p = [...prs, MINE].find((x) => x.repo === one[1] && x.n === Number(one[2]));
			if (p) return send(json(p));
		}
		if (path === '/api/v1/repos/team/app/pulls/6/reviews') {
			const asked = [{ id: 9, state: 'REQUEST_CHANGES', body: 'Split it.', user: { login: 'ben' }, submitted_at: new Date(start).toISOString(), commit_id: 'head6' }];
			return send(asked, 1);
		}
		if (/\/(reviews|comments)$/.test(path)) return send([], 0);
		if (path.endsWith('/status')) return send({ statuses: [{ status: 'success', context: 'ci' }] });
		if (path.includes('/git/commits/')) return send({ author: { login: 'x' }, committer: { login: 'x' }, commit: {} });
		res.statusCode = 404;
		send({ message: 'not found' });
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
const order = async (page: Page) =>
	(await rows(page).evaluateAll((els) => els.map((e) => e.getAttribute('data-url') ?? ''))).map((u) => Number(u.split('/').pop()));

test('sort, group, label and conflict filters order and narrow the queue, and a sort survives a reload', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await expect(rows(page)).toHaveCount(3, { timeout: 15_000 });

	// pr-list-sort: by creation, both ways; kept across a reload. Each control sends the whole sort from the last
	// snapshot, so the next change waits for the previous one to show.
	await pick(page, 'Sort', 'Created');
	await expect.poll(() => order(page)).toEqual([1, 3, 2]);
	await pick(page, 'Direction', 'Descending');
	await expect.poll(() => order(page)).toEqual([2, 3, 1]);
	await page.reload();
	await expect.poll(() => order(page)).toEqual([2, 3, 1]);
	await pick(page, 'Sort', 'Author');
	await expect.poll(() => order(page)).toEqual([3, 2, 1]);

	// queue-grouping: by repository, each PR under one heading; None restores the flat list.
	await pick(page, 'Group', 'Repository');
	await expect(page.getByRole('heading', { name: 'team/app (2)' })).toBeVisible();
	await expect(page.getByRole('heading', { name: 'team/lib (1)' })).toBeVisible();
	await pick(page, 'Group', 'None');
	await expect(page.getByRole('heading', { name: /team\// })).toHaveCount(0);
	await expect(rows(page)).toHaveCount(3);

	// label-filter: one label, then only the unlabelled.
	await pick(page, 'Label', 'bug');
	await expect.poll(() => order(page)).toEqual([1]);
	await pick(page, 'Label', 'No labels');
	await expect.poll(() => order(page)).toEqual([2]);
	await pick(page, 'Label', 'Any');
	await expect(rows(page)).toHaveCount(3);

	// queue-metadata: Conflicts lists only the PR Forgejo cannot merge.
	await pick(page, 'Conflicts', 'Has conflicts');
	await expect.poll(() => order(page)).toEqual([2]);
	await pick(page, 'Conflicts', 'Any');
	await expect(rows(page)).toHaveCount(3);
});

test('a PR older than the inactivity setting is hidden until the setting allows it', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await expect(rows(page)).toHaveCount(3, { timeout: 15_000 });
	await expect(page.locator('[data-testid="queue-row"][data-url$="/pulls/4"]')).toHaveCount(0);

	// The setting is shared by every spec: each save is confirmed, and 30 comes back whatever happens.
	const inactivity = async (days: string) => {
		await page.goto('/?section=forgejo');
		await page.getByLabel(/Hide PRs not updated for/).fill(days);
		await page.getByLabel(/Hide PRs not updated for/).press('Enter');
		await expect(page.getByRole('status')).toHaveText('Saved');
	};
	try {
		await inactivity('0');
		await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
		await page.getByRole('button', { name: 'Refresh' }).click();
		await expect(page.locator('[data-testid="queue-row"][data-url$="/pulls/4"]')).toHaveCount(1, { timeout: 15_000 });
	} finally {
		await inactivity('30');
	}
});

test('Refresh brings a new PR into the open queue without a reload, and its button stays put', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	await expect(rows(page)).toHaveCount(3, { timeout: 15_000 });
	const refresh = page.getByTestId('sync').getByRole('button', { name: 'Refresh' });
	const before = await refresh.boundingBox();

	prs.push({ n: 5, repo: 'team/app', author: 'eve', created: HOUR, updated: HOUR });
	try {
		await refresh.click();
		await expect(rows(page)).toHaveCount(4, { timeout: 15_000 });
		await expect(page.getByTestId('queue-row').filter({ hasText: 'Change 5 by eve' })).toBeVisible();
		expect(await refresh.boundingBox()).toEqual(before);
	} finally {
		prs.pop();
	}
});

// response-filter: Needs my response lists my own open PR that has changes requested, and nothing else.
test('Needs my response lists my own PR with changes requested', async ({ page }) => {
	mine = true;
	try {
		await signIn(page);
		await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
		await page.getByTestId('sync').getByRole('button', { name: 'Refresh' }).click();
		await expect(rows(page)).toHaveCount(4, { timeout: 15_000 });
		await pick(page, 'Show', 'Needs my response');
		await expect.poll(() => order(page)).toEqual([6]);
		await pick(page, 'Show', 'All');
		await expect(rows(page)).toHaveCount(4);
	} finally {
		mine = false;
	}
	await page.getByTestId('sync').getByRole('button', { name: 'Refresh' }).click();
	await expect(rows(page)).toHaveCount(3, { timeout: 15_000 });
});

test('a star or mute the server refuses is undone, with the server message', async ({ page }) => {
	await signIn(page);
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	const row = page.locator('[data-testid="queue-row"][data-url$="/pulls/1"]');
	await expect(row).toHaveCount(1, { timeout: 15_000 });
	await page.route('**/api/anvil.v1.QueueService/SetStarred', (route) =>
		route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ code: 'internal', message: 'disk full' }) })
	);
	await row.getByRole('button', { name: 'Star #1' }).click();
	await expect(page.getByRole('alert').filter({ hasText: 'disk full' })).toBeVisible();
	await expect(row.getByRole('button', { name: 'Star #1' })).toHaveAttribute('aria-pressed', 'false');

	// A mute the server refuses: the row goes at once, then comes back.
	await page.route('**/api/anvil.v1.QueueService/SetMuted', (route) =>
		route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ code: 'internal', message: 'disk still full' }) })
	);
	await row.getByRole('button', { name: 'Mute' }).click();
	await expect(page.getByRole('alert').filter({ hasText: 'disk still full' })).toBeVisible();
	await expect(row).toHaveCount(1);
});
