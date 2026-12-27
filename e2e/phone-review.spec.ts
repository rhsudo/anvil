// The Review tab on a phone, in WebKit: Forgejo's pull requests and a Local one, with everything the desktop's list does.
import { devices, type Browser, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import { expect, test } from './anvil.ts';
import { pick } from './filters.ts';
import { repo } from './goal.ts';
import { back, fits, ok, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const TOKEN = 'e2e-phone-review-token-4d1a';
const HOUR = 3_600_000;
let forgejo: Server;
let base = '';

const AUTHORS = ['ana', 'ben', 'cy'];
/** Fourteen pull requests, more than a phone's screen holds. #1 is briefed at once; the others' briefings are slow. */
const pr = (n: number) => {
	const name = n % 2 ? 'app' : 'lib';
	const repository = { full_name: `team/${name}`, name, owner: { login: 'team' } };
	return {
		number: n,
		html_url: `${base}/team/${name}/pulls/${n}`,
		title: n === 3 ? `Change 3 ${'with-a-name-that-never-breaks'.repeat(4)}` : `Change ${n}`,
		body: n === 1 ? 'Why.' : 'slow-reply:20000',
		user: { login: AUTHORS[n % 3] },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: n !== 2,
		created_at: new Date(Date.now() - 50 * HOUR).toISOString(),
		updated_at: new Date(Date.now() - n * HOUR).toISOString(),
		labels: n === 1 ? [{ id: 1, name: 'bug', color: '00aabb' }] : [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 10 + n,
		deletions: n,
		merge_base: 'mb',
		base: { ref: 'main', sha: 'mb', repo: repository },
		head: { ref: `b${n}`, sha: `head${n}`, repo: repository }
	};
};
const ALL = Array.from({ length: 14 }, (_, i) => i + 1);
const diff = 'diff --git a/a.ts b/a.ts\nindex 1111111..2222222 100644\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-1\n+2\n';

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const [path, query = ''] = (req.url ?? '').split('?');
		const json = (body: unknown, count?: number) => {
			res.setHeader('content-type', 'application/json');
			if (count !== undefined) res.setHeader('x-total-count', String(count));
			res.end(JSON.stringify(body));
		};
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (req.headers.authorization !== `token ${TOKEN}`) {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const hits = query.includes('review_requested=true') ? ALL.map(pr).map((p) => ({ number: p.number, updated_at: p.updated_at, repository: { full_name: p.base.repo.full_name } })) : [];
			return json(hits, hits.length);
		}
		const one = /^\/api\/v1\/repos\/team\/(?:app|lib)\/pulls\/(\d+)(\.diff)?$/.exec(path);
		if (one) return one[2] ? res.end(diff) : json(pr(Number(one[1])));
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

/** The one Local PR of this file, made by its first test. */
let local = '';

/** Signs in to the Forgejo, with a model for briefings, and opens the Review tab with every pull request on it. */
async function open(page: Page) {
	const model = { model: 'local/fast', thinking: 'low' };
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base, ai: model, briefings: model } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
	if (!local) {
		const dir = repo();
		const git = (...args: string[]) => execFileSync('git', args, { cwd: dir });
		git('checkout', '-q', '-b', 'feature');
		writeFileSync(join(dir, 'a.txt'), 'a\nb\n');
		git('commit', '-qam', 'feature');
		git('checkout', '-q', 'main');
		await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Ship the local feature', body: '' });
		local = dir;
	}
	await page.goto('/queue');
	await expect(rows(page)).toHaveCount(ALL.length + 1, { timeout: 20_000 });
}

const rows = (page: Page) => page.getByTestId('queue-row');
const row = (page: Page, n: number) => page.locator(`[data-testid="queue-row"][data-url$="/pulls/${n}"]`);
const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const sheet = (page: Page, name: string | RegExp) => page.getByRole('dialog', { name });
const actions = (page: Page, n: number) => row(page, n).getByRole('button', { name: `Actions for #${n}`, exact: true });

/** Changes something in the Filters sheet, then closes it. */
async function filters(page: Page, act: (dialog: ReturnType<typeof sheet>) => Promise<unknown>) {
	await button(page, 'Filters and views').tap();
	const dialog = sheet(page, 'Filters and views');
	await act(dialog);
	await dialog.getByRole('button', { name: 'Close' }).tap();
	await expect(dialog).toBeHidden();
}

/** The same Anvil in a computer's window. */
async function computer(browser: Browser, baseURL: string | undefined) {
	const context = await browser.newContext({ viewport: { width: 1280, height: 720 }, baseURL });
	const desktop = await context.newPage();
	await desktop.goto('/queue');
	await expect(desktop.getByRole('navigation', { name: 'Saved views' })).toBeVisible();
	return desktop;
}

test('the list shows each pull request with its state, and Back returns to its place', async ({ page }) => {
	test.setTimeout(90_000);
	await open(page);
	await expect(title(page)).toHaveText('Review');
	await expect(page.locator('header')).toContainText('15 of 15');
	await expect(row(page, 1)).toContainText('Change 1');
	await expect(row(page, 1)).toContainText(/#1 · team\/app · \+11 −1 · 1 ?h/);
	await expect(row(page, 1)).toContainText('1/1 checks');
	await expect(row(page, 1)).toContainText(/review/i);
	await expect(row(page, 2)).toContainText('Conflicts');
	const mine = rows(page).filter({ hasText: 'Ship the local feature' });
	await expect(mine).toContainText(/#1 · .+ · \+1 −0 · /);
	await fits(page, 'the list');

	// A tap opens it, and Back returns to where the list was.
	const list = page.getByTestId('review-list');
	await row(page, 12).scrollIntoViewIfNeeded();
	const place = await list.evaluate((el) => el.scrollTop);
	expect(place, 'the list scrolled').toBeGreaterThan(200);
	await row(page, 12).getByRole('link').tap();
	await expect(page).toHaveURL('/pr/team/lib/12');
	await back(page).tap();
	await expect(page).toHaveURL('/queue');
	await expect.poll(() => list.evaluate((el) => el.scrollTop)).toBe(place);

	await mine.getByRole('link').tap();
	await expect(page).toHaveURL(/\/local\/pr\?path=.*&n=1$/);
});

test('search, filters, sorting and saved views work and are shared with the desktop', async ({ page, browser, baseURL }) => {
	test.setTimeout(120_000);
	await open(page);
	const desktop = await computer(browser, baseURL);
	const views = desktop.getByRole('navigation', { name: 'Saved views' });

	// Search, on both.
	await button(page, 'Search').tap();
	const box = page.getByRole('searchbox', { name: 'Search pull requests' });
	await expect(box).toBeFocused();
	await box.fill('ship the local');
	await expect(rows(page)).toHaveCount(1);
	await fits(page, 'searching');
	await expect(desktop.getByTestId('queue-row')).toHaveCount(1);
	await expect(desktop.getByLabel('Search', { exact: true })).toHaveValue('ship the local');
	await button(page, 'Search').tap();
	await expect(box).toBeHidden();
	await expect(rows(page)).toHaveCount(15);

	// A filter made on the phone is on the desktop, and the other way round.
	await filters(page, async (dialog) => {
		await dialog.getByLabel('Author', { exact: true }).selectOption('ana');
		await expect(page.locator('header')).toContainText('4 of 15');
		await fits(page, 'the filters');
	});
	await expect(desktop.getByTestId('description')).toContainText('ana');
	await pick(desktop, 'Repository', 'team/app');
	await expect(rows(page)).toHaveCount(2);
	await fits(page, 'filters that are on');
	await button(page, /^Clear .*team\/app/).tap();
	await expect(rows(page)).toHaveCount(4);
	await expect(desktop.getByTestId('queue-row')).toHaveCount(4);

	// Saved as a view, changed, reset, updated, renamed, duplicated, moved and deleted.
	const named = (name: string | RegExp) => views.getByRole('button', { name });
	await filters(page, async (dialog) => {
		const view = dialog.getByLabel('View', { exact: true });
		const press = (name: string) => dialog.getByRole('button', { name, exact: true }).tap();
		await dialog.getByLabel('New view name').fill('Ana');
		await press('Save view');
		await expect(named(/^Ana \(4\)$/)).toHaveAttribute('aria-current', 'page');
		await dialog.getByLabel('Repository', { exact: true }).selectOption('team/lib');
		await expect(named(/^Ana \(\d\) •$/)).toBeVisible();
		await fits(page, 'a view');
		await press('Reset');
		await expect(named(/^Ana \(4\)$/)).toBeVisible();
		await dialog.getByLabel('Repository', { exact: true }).selectOption('team/lib');
		await press('Update view');
		await expect(named(/^Ana \(2\)$/)).toBeVisible();
		await dialog.getByLabel('Name', { exact: true }).fill('Ana in lib');
		await dialog.getByLabel('Name', { exact: true }).press('Enter');
		await expect(named(/^Ana in lib \(2\)$/)).toBeVisible();
		await press('Duplicate');
		await expect(named(/^Ana in lib/)).toHaveCount(2);
		await expect(view.locator('option')).toHaveCount(3);
		// The copy opens after the first; up, then down again.
		const at = () => view.evaluate((el: HTMLSelectElement) => el.selectedIndex);
		const from = await at();
		expect(from).toBe(2);
		await press('Move up');
		await expect.poll(at).toBe(1);
		await press('Move down');
		await expect.poll(at).toBe(2);
		await press('Delete view');
		await expect(named(/^Ana in lib/)).toHaveCount(1);
		await view.selectOption({ index: 1 });
		await expect(named(/^Ana in lib/)).toHaveAttribute('aria-current', 'page');
		await press('Delete view');
		await expect(named(/^Ana/)).toHaveCount(0);
		await press('Clear all');
	});
	await expect(rows(page)).toHaveCount(15);

	// Sorted and grouped, by the same rules. On a slow connection, a change made before the last one's answer keeps it.
	await page.route('**/anvil.v1.QueueService/EditViewFilters', async (route) => {
		await new Promise((done) => setTimeout(done, 400));
		await route.continue();
	});
	await filters(page, async (dialog) => {
		await dialog.getByLabel('Sort', { exact: true }).selectOption('size');
		await dialog.getByLabel('Direction', { exact: true }).selectOption('desc');
		await dialog.getByLabel('Group', { exact: true }).selectOption('repository');
	});
	await expect(page.getByRole('heading', { name: 'team/app (7)' })).toBeVisible();
	await page.unroute('**/anvil.v1.QueueService/EditViewFilters');
	await expect(desktop.getByRole('group', { name: 'Sort' }).getByRole('button', { name: /^Size/ })).toHaveAttribute('aria-pressed', 'true');
	const urls = (of: Page) => rows(of).evaluateAll((all) => all.map((el) => el.getAttribute('data-url')));
	await expect.poll(async () => (await urls(desktop)).join()).toBe((await urls(page)).join());
	const app = (await urls(page)).filter((u) => u?.includes('/team/app/')).map((u) => Number(u!.split('/').pop()));
	expect(app).toEqual([13, 11, 9, 7, 5, 3, 1]);
	await fits(page, 'groups');
	await pick(desktop, 'Group', 'None');
	await expect(page.getByRole('heading', { name: 'team/app (7)' })).toHaveCount(0);
	await pick(desktop, 'Sort', 'Priority');
	await pick(desktop, 'Direction', 'Ascending');
	await desktop.context().close();
});

test("star, snooze and mute from the row's menu, and bring them back", async ({ page }) => {
	test.setTimeout(90_000);
	await open(page);
	const act = async (n: number, name: string) => {
		await actions(page, n).tap();
		await sheet(page, `#${n}`).getByRole('button', { name, exact: true }).tap();
	};

	await actions(page, 5).tap();
	await expect(sheet(page, '#5').getByRole('link', { name: 'Open in Forgejo' })).toHaveAttribute('href', `${base}/team/app/pulls/5`);
	await fits(page, "a row's menu");
	await sheet(page, '#5').getByRole('button', { name: 'Star', exact: true }).tap();
	await expect(row(page, 5).getByRole('img', { name: 'Starred' })).toBeVisible();
	await page.reload();
	await expect(row(page, 5).getByRole('img', { name: 'Starred' })).toBeVisible();
	await act(5, 'Unstar');
	await expect(row(page, 5).getByRole('img', { name: 'Starred' })).toHaveCount(0);

	// Snoozed by one of the desktop's choices.
	await act(5, 'Snooze…');
	await expect(sheet(page, 'Snooze #5').getByRole('button', { name: /^Tomorrow morning/ })).toBeVisible();
	await fits(page, 'snoozing');
	await sheet(page, 'Snooze #5').getByRole('button', { name: /^Tomorrow morning/ }).tap();
	await expect(row(page, 5)).toHaveCount(0);
	// And until a date.
	await act(6, 'Snooze…');
	const until = sheet(page, 'Snooze #6');
	await expect(until.getByRole('button', { name: 'Snooze', exact: true })).toBeDisabled();
	const year = new Date().getFullYear() + 1;
	await until.getByLabel('Until').fill(`${year}-03-04T09:00`);
	await until.getByRole('button', { name: 'Snooze', exact: true }).tap();
	await expect(row(page, 6)).toHaveCount(0);
	await act(7, 'Mute');
	await expect(row(page, 7)).toHaveCount(0);

	// Below the others, after a reload too, and back from there.
	await expect(page.getByText('Snoozed (2)')).toBeVisible();
	await expect(page.getByText('Muted (1)')).toBeVisible();
	await page.reload();
	await page.getByText('Snoozed (2)').tap();
	await page.getByText('Muted (1)').tap();
	const snoozed = page.getByTestId('snoozed').getByRole('listitem');
	await expect(snoozed.filter({ hasText: 'Change 6' })).toContainText(/Mar/);
	await fits(page, 'snoozed and muted');
	await button(page, 'Unsnooze #5').tap();
	await expect(row(page, 5)).toHaveCount(1);
	await button(page, 'Unsnooze #6').tap();
	await expect(row(page, 6)).toHaveCount(1);
	await button(page, 'Unmute #7').tap();
	await expect(row(page, 7)).toHaveCount(1);
	await expect(rows(page)).toHaveCount(15);

	// One Anvil refuses comes back, with the reason.
	await page.route('**/anvil.v1.QueueService/SetMuted', (route) => route.fulfill({ status: 500, json: { code: 'internal', message: 'disk full' } }));
	await act(7, 'Mute');
	await expect(page.getByRole('alert').filter({ hasText: 'disk full' })).toBeVisible();
	await expect(row(page, 7)).toHaveCount(1);
});

test('briefings are asked for, watched and cancelled, and hidden in Quiet mode', async ({ page }) => {
	test.setTimeout(120_000);
	await open(page);
	const briefings = page.getByRole('region', { name: 'Briefings' });

	// One, from its menu, then read.
	await actions(page, 1).tap();
	await sheet(page, '#1').getByRole('button', { name: 'Brief', exact: true }).tap();
	const line = row(page, 1).getByTestId('briefing');
	await expect(line).toContainText('Uploads now retry three times', { timeout: 15_000 });
	await line.getByRole('button').tap();
	const detail = row(page, 1).getByTestId('briefing-detail');
	await expect(detail).toContainText('Check that a retry cannot duplicate an upload.');
	await expect(detail).toContainText('Briefing model: local/fast');
	await expect(detail.getByRole('button', { name: 'Brief again' })).toBeEnabled();
	await fits(page, 'a briefing');

	// Only the briefed one, by the filter.
	await briefings.getByLabel('Briefing', { exact: true }).selectOption({ label: 'Ready 1' });
	await expect(rows(page)).toHaveCount(1);
	await briefings.getByLabel('Briefing', { exact: true }).selectOption({ label: 'All' });
	await expect(rows(page)).toHaveCount(15);

	// All the others, watched, then stopped: what is written stays.
	await briefings.getByRole('button', { name: 'Brief 14 PRs' }).tap();
	await expect(briefings.getByRole('status')).toHaveText(/^Briefing \d+\/14/);
	await fits(page, 'a run');
	await briefings.getByRole('button', { name: 'Cancel' }).tap();
	await expect(briefings.getByRole('status')).toHaveCount(0, { timeout: 15_000 });
	await expect(line).toContainText('Uploads now retry three times');

	// Quiet mode shows none of it.
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' });
	try {
		await page.reload();
		await expect(rows(page)).toHaveCount(15);
		await page.waitForTimeout(700);
		await expect(briefings).toHaveCount(0);
		await expect(page.getByTestId('briefing')).toHaveCount(0);
		await actions(page, 3).tap();
		await expect(sheet(page, '#3').getByRole('button', { name: 'Star', exact: true })).toBeVisible();
		await expect(sheet(page, '#3').getByRole('button', { name: /^Brief/ })).toHaveCount(0);
	} finally {
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
});
