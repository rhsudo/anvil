// G16b: the donor's PR page browser checks for flows Anvil has: pr-state-icons (the header badge), pr-header-stability
// and layout-consistency (the header and tab bar hold still across tabs; the app's nav holds still across its pages), entity-badges (a long branch name never
// scrolls the page sideways) and moved-files (a pure rename shows no diff). Donor file names: docs/parity.md, Donor
// tests. Left out: queue-row state icons (Anvil's rows have none) and the badge turning in place without a reload
// (covered for merges by pr-actions.spec "a scheduled merge shows as merged…"; a close made elsewhere shows on reload).
import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'e2e-pr-page-token-9e4a';
const LONG = `feature/${'a-very-long-branch-name-segment-'.repeat(8)}end`;

let forgejo: Server;
let base = '';
/** What Forgejo's answers for a pull request wait for, and whether it then refuses. */
let late: Promise<void> | undefined;
let broken = false;

const states: Record<number, { state: string; merged?: boolean; draft?: boolean }> = {
	1: { state: 'open' },
	2: { state: 'open', draft: true },
	3: { state: 'closed', merged: true },
	4: { state: 'closed' }
};

const pr = (n: number) => {
	const repository = { full_name: 'team/page', name: 'page', owner: { login: 'team' } };
	const s = states[n];
	return {
		number: n,
		html_url: `${base}/team/page/pulls/${n}`,
		title: `State ${n}`,
		body: 'A description.',
		user: { login: 'ana' },
		state: s.state,
		merged: s.merged ?? false,
		draft: s.draft ?? false,
		mergeable: true,
		created_at: new Date(Date.now() - 86_400_000).toISOString(),
		updated_at: new Date(Date.now() - 3_600_000).toISOString(),
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 1,
		deletions: 1,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: n === 1 ? LONG : `b${n}`, sha: `page${n}`, repo: repository }
	};
};

// A pure rename next to an edit.
const diff = [
	'diff --git a/src/old-name.ts b/src/new-name.ts',
	'similarity index 100%',
	'rename from src/old-name.ts',
	'rename to src/new-name.ts',
	'diff --git a/src/edit.ts b/src/edit.ts',
	'index 1111111..2222222 100644',
	'--- a/src/edit.ts',
	'+++ b/src/edit.ts',
	'@@ -1 +1 @@',
	'-export const a = 1;',
	'+export const a = 2;',
	''
].join('\n');

test.beforeAll(async () => {
	forgejo = createServer(async (req, res) => {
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
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const hits = req.url?.includes('review_requested=true') ? [{ number: 1, updated_at: pr(1).updated_at, repository: { full_name: 'team/page' } }] : [];
			return json(hits, hits.length);
		}
		const one = /^\/api\/v1\/repos\/team\/page\/pulls\/(\d+)(\.diff)?$/.exec(path);
		if (one) {
			await late;
			if (broken) {
				res.statusCode = 500;
				return json({ message: 'the database is locked' });
			}
		}
		if (one && states[Number(one[1])]) return one[2] ? res.end(diff) : json(pr(Number(one[1])));
		if (path === '/api/v1/repos/team/page')
			return json({ full_name: 'team/page', default_branch: 'main', permissions: { push: true }, allow_merge_commits: true, default_merge_style: 'merge' });
		if (path === '/api/v1/repos/team/page/actions/runs') return json({ total_count: 0, workflow_runs: [] });
		if (/\/(reviews|comments|timeline|commits|files|labels|milestones|reviewers|assignees)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [] });
		if (path.includes('/git/commits/')) return json({ author: { login: 'ana' }, committer: { login: 'ana' }, commit: {} });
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

test('the header badge names the state: open, draft, merged, closed', async ({ page }) => {
	await signIn(page);
	for (const [n, label] of [
		[1, 'open'],
		[2, 'draft'],
		[3, 'merged'],
		[4, 'closed']
	] as const) {
		await page.goto(`/pr/team/page/${n}`);
		await expect(page.getByTestId('pr-state')).toHaveText(label);
	}
});

test('the header and tab bar hold still across tabs, and a long branch name never scrolls the page sideways', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/page/1');
	const title = page.getByRole('heading', { level: 1, name: 'State 1' });
	const tabs = page.getByRole('navigation', { name: 'Pull request' });
	await expect(title).toBeVisible();
	const at = async () => ({ title: await title.boundingBox(), tabs: await tabs.boundingBox() });
	const first = await at();
	for (const tab of ['Changes', 'Commits', 'Checks', 'Guide', 'Review', 'Summary']) {
		await tabs.getByRole('link', { name: new RegExp(`^${tab}`) }).click();
		await expect(tabs.getByRole('link', { name: new RegExp(`^${tab}`) })).toHaveAttribute('aria-current', 'page');
		expect(await at(), tab).toEqual(first);
		// The inspector sits beside Summary only.
		await expect(page.getByTestId('pr-sidebar')).toBeVisible({ visible: tab === 'Summary' });
	}
	// The merge panel names the head branch ("Delete … after merging").
	await page.getByRole('button', { name: 'Merge', exact: true }).click();
	await expect(page.getByText(LONG)).toBeVisible();
	const sideways = () => page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
	for (const width of [1280, 960]) {
		await page.setViewportSize({ width, height: 800 });
		await expect.poll(sideways, { message: `at ${width}px` }).toBeLessThanOrEqual(0);
	}
});

// ANVIL-457: never a bare "Loading…" while Forgejo is slow.
test('a pull request on a late Forgejo says so and can be retried', async ({ page }) => {
	await signIn(page);
	await page.goto('/queue');
	await expect(page.getByText('State 1').first()).toBeVisible();
	const title = page.getByRole('heading', { level: 1, name: 'State 1' });
	const waiting = page.getByText('Waiting for Forgejo to answer…');
	const retry = page.getByRole('button', { name: 'Retry', exact: true });
	let answer = () => {};
	late = new Promise<void>((done) => (answer = done));
	try {
		await page.goto('/pr/team/page/1');
		await expect(page.getByText('Loading pull request…')).toBeVisible();
		await expect(waiting).toBeVisible();
		// The queue has its title already.
		await expect(title).toBeVisible();
		await expect(page.getByTestId('pr-state')).toHaveCount(0);

		// Refused: why, and Retry again.
		broken = true;
		answer();
		await expect(page.getByRole('alert')).toBeVisible();
		await expect(title).toBeVisible();
		broken = false;
		await retry.click();
		await expect(page.getByTestId('pr-state')).toHaveText('open');
		await expect(waiting).toHaveCount(0);
	} finally {
		answer();
		late = undefined;
		broken = false;
	}

	// Retry while the first read still hangs asks again, and that answer shows.
	let calls = 0;
	await page.route('**/api/anvil.v1.PrService/GetPr', (route) => (++calls === 1 ? undefined : route.continue()));
	await page.goto('/pr/team/page/2');
	await expect(waiting).toBeVisible();
	await retry.click();
	await expect(page.getByTestId('pr-state')).toHaveText('draft');

	// A Local PR waits for no forge, so it never names one.
	calls = 0;
	await page.goto('/local/pr?path=/nowhere&n=1');
	await expect(retry).toBeVisible();
	await expect(page.getByText('Loading pull request…')).toBeVisible();
	await expect(waiting).toHaveCount(0);
	await page.unrouteAll({ behavior: 'ignoreErrors' });
});

test('a pure rename says the contents are unchanged and shows no diff', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/page/1?tab=changes');
	const renamed = page.getByRole('region', { name: /new-name\.ts/ });
	await expect(renamed.getByTestId('unchanged-move')).toHaveText('Moved · contents unchanged');
	await expect(page.getByRole('region', { name: 'src/edit.ts' })).toContainText('export const a = 2;');
	// Code reads in the editor's font; the chrome around it (the file's header) stays the app's mono.
	const font = (l: import('@playwright/test').Locator) => l.evaluate((e) => getComputedStyle(e).fontFamily);
	// Polled: highlighting replaces the lines after they first show, and a replaced line reads as no font (CI runs 494, 495).
	await expect.poll(() => font(page.getByRole('region', { name: 'src/edit.ts' }).getByText('export const a = 2;').first())).toMatch(/^Menlo/);
	await expect.poll(() => font(page.getByRole('heading', { name: 'src/edit.ts' }).or(page.getByText('src/edit.ts', { exact: true })).first())).toMatch(/Geist Mono/);
});

test('One file shows the files one at a time, with Previous and Next under each; the tree goes to one, and the choice holds', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/page/1?tab=changes');
	const sections = page.getByTestId('diff-scroller').locator('section');
	await expect(sections).toHaveCount(2);
	await page.getByRole('button', { name: 'One file', exact: true }).click();
	await expect(sections).toHaveCount(1);
	const steps = page.getByTestId('file-steps');
	const [prev, next] = [steps.getByRole('button').first(), steps.getByRole('button').last()];
	await expect(steps).toContainText('1 / 2');
	await expect(prev).toBeDisabled();
	const first = (await sections.getAttribute('aria-label'))!;
	// Next goes on, and stops at the last file: it never wraps to the first.
	await next.click();
	await expect(steps).toContainText('2 / 2');
	await expect(next).toBeDisabled();
	await expect(sections).not.toHaveAttribute('aria-label', first);
	// The tree goes to a file the same way.
	await page.getByRole('complementary', { name: 'Files' }).getByText(first.split('/').pop()!, { exact: true }).click();
	await expect(sections).toHaveAttribute('aria-label', first);
	await expect(steps).toContainText('1 / 2');
	// Kept in the browser.
	await page.reload();
	await expect(sections).toHaveCount(1);
	await expect(page.getByRole('button', { name: 'One file', exact: true })).toHaveAttribute('aria-pressed', 'true');
});

test('the app nav holds still across Overview, Pull requests, Local and Goals', async ({ page }) => {
	await signIn(page);
	const nav = page.getByRole('navigation', { name: 'Anvil' });
	const at = async () => Promise.all(['Overview', 'Pull requests', 'Local', 'Goals'].map((n) => nav.getByRole('link', { name: n, exact: true }).boundingBox()));
	await page.goto('/overview');
	const first = await at();
	for (const path of ['/queue', '/local', '/goals']) {
		await page.goto(path);
		await expect(nav.getByRole('link', { name: 'Overview', exact: true })).toBeVisible();
		expect(await at(), path).toEqual(first);
	}
});

test('the shell: Settings sits at the sidebar foot, and each PR visited stays open as a tab until closed', async ({ page }) => {
	await signIn(page);
	const nav = page.getByRole('navigation', { name: 'Anvil' });
	const goals = await nav.getByRole('link', { name: 'Goals', exact: true }).boundingBox();
	const settings = await nav.getByRole('link', { name: 'Settings', exact: true }).boundingBox();
	const viewport = page.viewportSize();
	expect(settings && goals && viewport && settings.y > goals.y + 100 && settings.y + settings.height > viewport.height - 80).toBe(true);

	const tabs = page.getByRole('tablist', { name: 'Open tabs' });
	const showing = tabs.getByRole('tab', { selected: true });
	await page.goto('/pr/team/page/1');
	await expect(showing).toHaveText(/State 1/);
	// Every tab is a page, as a browser's: a visit changes the tab showing.
	const count = await tabs.getByRole('tab').count();
	await page.goto('/pr/team/page/3');
	await expect(showing).toHaveText(/State 3/);
	await expect(tabs.getByRole('tab')).toHaveCount(count);
	// + opens a new tab on the Overview; a visit there leaves the first tab as it was.
	await page.getByRole('button', { name: 'New tab' }).click();
	await expect(page).toHaveURL(/\/overview$/);
	await expect(showing).toHaveText('Overview');
	await page.goto('/pr/team/page/1');
	await expect(tabs.getByRole('tab').filter({ hasText: /State/ })).toHaveText([/State 3/, /State 1/]);
	// ⌘1 picks a tab only in the app: a browser tab keeps it for its own tabs.
	await page.keyboard.press('ControlOrMeta+1');
	await page.waitForTimeout(300);
	await expect(page).toHaveURL(/\/pr\/team\/page\/1$/);
	// ⌘-click on a link opens it in a new tab beside this one, which keeps showing.
	await page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Goals', exact: true }).click({ modifiers: ['ControlOrMeta'] });
	await expect(tabs.getByRole('tab', { name: 'Goals' })).toHaveCount(1);
	await expect(page).toHaveURL(/\/pr\/team\/page\/1$/);

	// Pin (right-click): the tab moves first, still showing, with no close control.
	await tabs.getByRole('tab', { name: /State 1/ }).click({ button: 'right' });
	await page.getByRole('menuitem', { name: /^Pin/ }).click();
	const pinned = tabs.locator('[data-pinned]');
	await expect(pinned).toHaveText(/State 1/);
	await expect(tabs.getByRole('tab').first()).toHaveAttribute('data-pinned', '');
	await expect(showing).toHaveAttribute('data-pinned', '');
	await expect(tabs.getByRole('button', { name: /^Close State 1/ })).toHaveCount(0);
	// A visit from the pinned tab opens beside it; the pinned tab keeps its page.
	await page.getByRole('navigation', { name: 'Anvil' }).getByRole('link', { name: 'Inbox' }).click();
	await expect(page).toHaveURL(/\/inbox$/);
	await expect(showing).toHaveText(/Inbox/);
	await expect(pinned).toHaveText(/State 1/);
	await expect(tabs.getByRole('tab').nth(1)).toHaveText(/Inbox/);
	// A reload keeps the tabs and the pin.
	await page.reload();
	await expect(pinned).toHaveText(/State 1/);
	await expect(showing).toHaveText(/Inbox/);

	// Close others keeps the pinned tab; Close all leaves only it, showing.
	await showing.click({ button: 'right' });
	await page.getByRole('menuitem', { name: 'Close others' }).click();
	await expect(tabs.getByRole('tab')).toHaveCount(2);
	await showing.click({ button: 'right' });
	await page.getByRole('menuitem', { name: /^Close all/ }).click();
	await expect(tabs.getByRole('tab')).toHaveCount(1);
	await expect(page).toHaveURL(/\/pr\/team\/page\/1$/);
	// Unpinned, it closes; closing the last tab opens a new one on the Overview.
	await pinned.click({ button: 'right' });
	await expect(page.getByRole('menuitem', { name: 'Close Unpin it first' })).toBeDisabled();
	await page.getByRole('menuitem', { name: 'Unpin', exact: true }).click();
	await tabs.getByRole('button', { name: /^Close State 1/ }).click();
	await expect(page).toHaveURL(/\/overview$/);
	await expect(tabs.getByRole('tab')).toHaveText(['Overview']);
});

test('the shell: ⌘B and its chip narrow the sidebar to icons; no palette chip until the palette exists', async ({ page }) => {
	await signIn(page);
	const nav = page.getByRole('navigation', { name: 'Anvil' });
	await expect(page.getByRole('button', { name: '⌘K' })).toHaveCount(0);
	const wide = (await nav.boundingBox())!.width;
	await page.keyboard.press('ControlOrMeta+b');
	await expect.poll(async () => (await nav.boundingBox())!.width).toBeLessThan(wide / 2);
	await expect(nav.getByRole('link', { name: 'Pull requests', exact: true })).toHaveAttribute('title', 'Pull requests');
	const chip = page.getByRole('button', { name: '⌘B' });
	await expect(chip).toHaveAttribute('aria-pressed', 'true');
	await chip.click();
	await expect.poll(async () => (await nav.boundingBox())!.width).toBe(wide);
});

test('the shell: the title bar spans the window, and its tabs start past the traffic lights whether the sidebar is wide or a rail', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/page/1');
	const nav = page.getByRole('navigation', { name: 'Anvil' });
	const strip = page.getByRole('tablist', { name: 'Open tabs' });
	const box = async () => ({ nav: (await nav.boundingBox())!, strip: (await strip.boundingBox())! });
	let left = 0;
	for (const collapsed of [false, true]) {
		if (collapsed) await page.keyboard.press('ControlOrMeta+b');
		await expect.poll(async () => (await nav.boundingBox())!.width < 100).toBe(collapsed);
		const b = await box();
		// The bar is above the sidebar. Its corner keeps the full sidebar's width, so the tabs start at the same place
		// whether the sidebar is wide or a rail.
		expect(b.strip.y + b.strip.height).toBeLessThanOrEqual(b.nav.y + 1);
		if (!collapsed) left = b.nav.x + b.nav.width;
		expect(Math.abs(b.strip.x - left)).toBeLessThanOrEqual(6);
		// The traffic lights sit at x 14 and need ~78px: no tab starts before that.
		expect(b.strip.x).toBeGreaterThanOrEqual(78);
	}
	// In a browser tab the corner holds the brand.
	await expect(page.locator('[data-tauri-drag-region]').filter({ hasText: 'Anvil' })).toHaveCount(1);
});

test('the shell: a page taller than the window keeps its bottom space when scrolled to the end', async ({ page }) => {
	await signIn(page);
	await page.setViewportSize({ width: 1280, height: 480 });
	await page.goto('/?section=forgejo');
	const gap = await page.locator('main').first().evaluate((main) => {
		const scroller = [...main.querySelectorAll<HTMLElement>('*')].find((e) => getComputedStyle(e).overflowY === 'auto' && e.scrollHeight > e.clientHeight);
		if (!scroller) return -1;
		scroller.scrollTop = scroller.scrollHeight;
		const last = [...scroller.querySelectorAll('*')].reduce((max, e) => Math.max(max, e.getBoundingClientRect().bottom), 0);
		return scroller.getBoundingClientRect().bottom - last;
	});
	expect(gap).toBeGreaterThanOrEqual(20);
});

test('the shell: Review comes before Work in the sidebar', async ({ page }) => {
	await signIn(page);
	const nav = page.getByRole('navigation', { name: 'Anvil' });
	const y = async (name: string) => (await nav.getByRole('link', { name, exact: true }).boundingBox())!.y;
	expect(await y('Overview')).toBeLessThan(await y('Pull requests'));
	expect(await y('Pull requests')).toBeLessThan(await y('Issues'));
});

test('the shell: in the app, Settings › Appearance scales the window and remembers it; a browser tab has no such section', async ({ page }) => {
	await signIn(page);
	await page.goto('/inbox');
	const nav = page.getByRole('navigation', { name: 'Anvil' });
	const sections = page.getByRole('navigation', { name: 'Settings sections' });
	const settings = nav.getByRole('link', { name: 'Settings', exact: true });
	await settings.click();
	await expect(sections.getByRole('link', { name: 'Adapters' })).toBeVisible();
	await expect(sections.getByRole('link', { name: 'Appearance' })).toHaveCount(0);

	// The app's window, as far as this page asks it: put in place after the load, so the API stays on HTTP.
	await nav.getByRole('link', { name: 'Inbox' }).click();
	await page.evaluate(() => {
		const zooms: unknown[] = [];
		Object.assign(window, {
			zooms,
			__TAURI_INTERNALS__: {
				metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
				invoke: async (cmd: string, args: { value?: number }) => {
					if (cmd === 'plugin:webview|set_webview_zoom') zooms.push(args.value);
				}
			}
		});
	});
	await settings.click();
	await sections.getByRole('link', { name: 'Appearance' }).click();
	const scale = page.getByRole('group', { name: 'Scale' });
	await expect(scale.getByRole('status')).toHaveText('100%');
	await scale.getByRole('button', { name: 'Larger' }).click();
	await expect(scale.getByRole('status')).toHaveText('110%');
	await scale.getByRole('button', { name: 'Larger' }).click();
	await expect(scale.getByRole('status')).toHaveText('125%');
	expect(await page.evaluate(() => localStorage.getItem('anvil.scale'))).toBe('125');
	await scale.getByRole('button', { name: 'Reset' }).click();
	await expect(scale.getByRole('status')).toHaveText('100%');
	await scale.getByRole('button', { name: 'Smaller' }).click();
	await expect(scale.getByRole('status')).toHaveText('90%');
	expect(await page.evaluate(() => (window as unknown as { zooms: number[] }).zooms)).toEqual([1.1, 1.25, 1, 0.9]);
});
