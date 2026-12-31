import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type IncomingMessage, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { during, logPerf, observe, p90, wall } from './perf';
import { settingsSaved } from './goal.ts';

// G16c, run on request only: ANVIL_PERF=1 npx playwright test e2e/perf.spec.ts (playwright.config.ts skips it otherwise).
// The donor's perf checks (interaction-perf, comment-typing, feedback-inline timeline, breadcrumb-nav,
// resize-performance, the closed-tab heap check), against large synthetic PRs made here. Every measure is logged with
// the donor's budget and never fails the run: CI runners are too noisy for timing (docs/continuous-integration.md,
// Performance). A broken measurement (not a number) still fails.
//
// Not measured: queue j/k (Anvil's queue has no j/k), feedback next item (no such control), open check (covered for
// correctness by checks.spec), background-sync input delay (the donor's sync ran in the page; Anvil's runs on the
// server). Deviations: the resize sweep runs on Changes, not on a Guide (a guide needs a pi answer matching the PR);
// the timeline's jump to the end is a scroll to its last entry (Anvil has no jump control).

const TOKEN = 'e2e-perf-token-6a1f';
const QUEUE = 500;
const SMALL = 598;
const HEAD = 'headbig';
/** The large PR's head after a push that touches every file. */
const NEXT = 'headbig2';
let pushed = false;

let forgejo: Server;
let base = '';
/** Ages count from here, so every read of a PR answers the same dates. */
const START = Date.now();

// src/big.ts: 100 functions of 30 lines; every other one changed at its 15th line, so 50 hunks with crumbs.
// The push changes every other one of those again.
const big = (changed: boolean, again = false) =>
	Array.from({ length: 100 }, (_, f) => [
		`export function f${f}(): number {`,
		...Array.from({ length: 28 }, (_, j) => `  let v${j} = ${changed && f % 2 === 0 && j === 13 ? (again && f % 4 === 0 ? 1400 : 1300) + f : j};`),
		'}'
	]).flat();
const [bigBefore, bigAfter, bigNext] = [big(false), big(true), big(true, true)];
const huge = Array.from({ length: 3000 }, (_, i) => `export const h${i} = ${i};`);
const hugeNext = huge.map((l, i) => (i % 100 === 50 ? `export const h${i} = -1;` : l));
const small = (i: number, next = false) => [`export const g${i} = ${i};`, `export const k${i} = '${next ? 'next' : 'k'}';`];

const added = (path: string, lines: string[]) =>
	[`diff --git a/${path} b/${path}`, 'new file mode 100644', 'index 0000000..1111111', '--- /dev/null', `+++ b/${path}`, `@@ -0,0 +1,${lines.length} @@`, ...lines.map((l) => `+${l}`)].join('\n');
const modified = (after: string[]) => {
	const hunks = [];
	for (let f = 0; f < 100; f += 2) {
		const line = f * 30 + 15; // 1-based: the function's 15th line
		const from = line - 3;
		const rows = after.slice(from - 1, line + 3).flatMap((text, i) => (from + i === line ? [`-${bigBefore[line - 1]}`, `+${text}`] : [` ${text}`]));
		hunks.push(`@@ -${from},7 +${from},7 @@`, ...rows);
	}
	return ['diff --git a/src/big.ts b/src/big.ts', 'index 2222222..3333333 100644', '--- a/src/big.ts', '+++ b/src/big.ts', ...hunks].join('\n');
};
const smallPath = (i: number) => `gen/f${String(i).padStart(3, '0')}.ts`;
const diffOf = (next: boolean) =>
	[modified(next ? bigNext : bigAfter), ...Array.from({ length: SMALL }, (_, i) => added(smallPath(i), small(i, next))), added('zz/huge.ts', next ? hugeNext : huge), ''].join('\n');
const [bigDiff, nextDiff] = [diffOf(false), diffOf(true)];
const timelineDiff = [added('src/one.ts', ['export const one = 1;']), ''].join('\n');

const repo = (name: string) => ({ full_name: `team/${name}`, name, owner: { login: 'team' } });
const pr = (name: string, n: number, title: string, extra: Record<string, unknown> = {}) => ({
	number: n,
	html_url: `${base}/team/${name}/pulls/${n}`,
	title,
	body: '',
	user: { login: `dev${n % 7}` },
	state: 'open',
	merged: false,
	draft: false,
	mergeable: true,
	created_at: new Date(START - 2 * 86_400_000 - n * 60_000).toISOString(),
	updated_at: new Date(START - 3_600_000 - n * 60_000).toISOString(),
	labels: [],
	requested_reviewers: [{ login: 'me' }],
	comments: 0,
	review_comments: 0,
	base: { ref: 'main', sha: 'base', repo: repo(name) },
	head: { ref: `b${n}`, sha: name === 'big' ? (pushed ? NEXT : HEAD) : `h${n}`, repo: repo(name) },
	...extra
});
/** Made on each read: their URLs need the fake's address, known only once it listens. */
const members = () => [
	...Array.from({ length: QUEUE }, (_, i) => pr('q', i + 1, `Change ${i + 1} to the queue`)),
	pr('big', 1, 'A very large change', { ...(pushed && { updated_at: new Date(START).toISOString() }), additions: 3000 + 2 * SMALL + 50, deletions: 50, changed_files: SMALL + 2 }),
	pr('big', 2, 'A long conversation', { comments: 500 })
];
const comments = () =>
	Array.from({ length: 500 }, (_, i) => ({
	id: i + 1,
	type: 'comment',
	body: `Comment ${i + 1}: the retry should **wait** before it tries again, see \`queue.ts\`.`,
	user: { login: `dev${i % 5}` },
	created_at: new Date(START - 86_400_000 + i * 60_000).toISOString(),
	updated_at: new Date(START - 86_400_000 + i * 60_000).toISOString(),
	html_url: `${base}/team/big/pulls/2#issuecomment-${i + 1}`
}));

/** One page of `list`, as Forgejo pages it, with the total in a header. */
function paged(req: IncomingMessage, list: unknown[]) {
	const q = new URLSearchParams(req.url?.split('?')[1] ?? '');
	const limit = Number(q.get('limit')) || list.length || 1;
	const page = Number(q.get('page')) || 1;
	return list.slice((page - 1) * limit, page * limit);
}

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = decodeURIComponent(req.url?.split('?')[0] ?? '');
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
				? members().map((m) => ({ number: m.number, updated_at: m.updated_at, repository: { full_name: m.base.repo.full_name } }))
				: [];
			return json(paged(req, hits), hits.length);
		}
		let m = /^\/api\/v1\/repos\/team\/(q|big)\/pulls\/(\d+)(\.diff)?$/.exec(path);
		if (m) {
			const found = members().find((x) => x.base.repo.name === m![1] && x.number === Number(m![2]));
			if (!found) return json({ message: 'not found' }, 0);
			if (!m[3]) return json(found);
			return res.end(m[1] === 'q' ? added(`src/q${m[2]}.ts`, [`export const q = ${m[2]};`]) + '\n' : m[2] === '1' ? (pushed ? nextDiff : bigDiff) : timelineDiff);
		}
		if ((m = /^\/api\/v1\/repos\/team\/big\/raw\/(.+)$/.exec(path))) {
			const ref = new URLSearchParams(req.url?.split('?')[1] ?? '').get('ref');
			if (m[1] === 'src/big.ts') return res.end(`${(ref === NEXT ? bigNext : ref === HEAD ? bigAfter : bigBefore).join('\n')}\n`);
			if (m[1] === 'zz/huge.ts') return res.end(`${(ref === NEXT ? hugeNext : huge).join('\n')}\n`);
			const g = /^gen\/f(\d+)\.ts$/.exec(m[1]);
			if (g) return res.end(`${small(Number(g[1]), ref === NEXT).join('\n')}\n`);
		}
		// Summary reads comments from the timeline.
		if (path === '/api/v1/repos/team/big/issues/2/timeline') return json(paged(req, comments()), 500);
		if (/\/statuses\/[^/]+$/.test(path)) return json([], 0);
		if (/\/branches\/main$/.test(path)) return json({ name: 'main', commit: { id: 'main0' } });
		if (/\/(reviews|comments|timeline|commits|files|labels|milestones|reviewers|assignees)$/.test(path)) return json([], 0);
		if (path.endsWith('/actions/runs')) return json({ total_count: 0, workflow_runs: [] });
		if (path.endsWith('/status')) return json({ statuses: [] });
		if (path.includes('/git/commits/')) return json({ author: { login: 'dev' }, committer: { login: 'dev' }, commit: {} });
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

// The queue's Search is saved with its filters: clear it, or a later spec in the same run sees an empty queue.
test.afterEach(async ({ page }) => {
	await queue(page);
});

// Big fixtures: the first sync reads 502 PRs. A stuck action fails in 30 s, not at the end of the test.
test.setTimeout(240_000);
test.use({ actionTimeout: 30_000 });

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	// The token is checked against the saved base URL: wait for the save.
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

const rows = (page: Page) => page.getByTestId('queue-row');

/** The queue with all 502 rows, synced at least once. The search is kept with the queue's filters: clear it. */
async function queue(page: Page) {
	await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
	// After the queue has shown (and with it the saved search), or the saved search comes back over the cleared one.
	await expect(rows(page).first()).toBeVisible({ timeout: 120_000 });
	await page.getByLabel('Search', { exact: true }).fill('');
	await expect(rows(page)).toHaveCount(QUEUE + 2, { timeout: 120_000 });
}

test.beforeEach(async ({ page }) => {
	await observe(page);
	const ms = await wall(page, async () => {
		await signIn(page);
		await queue(page);
	});
	// The queue test runs first, on the run's new database: its sign-in reads every PR from the fake Forgejo.
	if (test.info().title.startsWith('queue of 500')) logPerf('server: first sync of 502 PRs (sign-in to every row on screen)', ms);
});

test('queue of 500: first render, filter keystrokes', async ({ page }) => {
	// From the stored snapshot, not the first sync.
	logPerf('queue: first render, 502 PRs', await wall(page, async () => {
		await page.reload();
		await expect(rows(page)).toHaveCount(QUEUE + 2);
	}));

	const search = page.getByLabel('Search', { exact: true });
	const keys: number[] = [];
	for (const key of 'Change 42') {
		const r = await during(page, () => search.press(key === ' ' ? 'Space' : key));
		keys.push(r.slowest);
	}
	await expect(rows(page)).not.toHaveCount(QUEUE + 2);
	logPerf('queue: filter keystroke p90', p90(keys), 200);
});

test('a large PR: open, tab switches, the large file, crumb jumps, comment typing', async ({ page }) => {
	const title = page.getByRole('heading', { level: 1, name: 'A very large change' });
	await page.getByLabel('Search', { exact: true }).fill('A very large change');
	await expect(rows(page)).toHaveCount(1);
	// The open's start, on Node's clock and the page's: every diff drawn is timed from it, after the server's measures.
	const opening = performance.now();
	const openFrom = await page.evaluate(() => performance.now());
	const open = await during(page, async () => {
		await rows(page).getByRole('link', { name: 'A very large change' }).click();
		await expect(title).toBeVisible();
		await expect(page.getByRole('heading', { name: 'Timeline' })).toBeVisible();
	});
	logPerf('open PR (input to paint)', open.slowest, 300);
	logPerf('open PR (to its Summary on screen)', open.wall);
	// Server: the file parts for the large files, read as the page asks (code structure on), twice: the first builds
	// them, the second is what a reload or tab switch costs.
	for (const path of ['src/big.ts', 'zz/huge.ts'])
		for (const run of ['first', 'again'])
			logPerf(`server: ${path} parts, ${run}`, await wall(page, async () => {
				const r = await page.request.post('/api/anvil.v1.PrService/GetFileParts', {
					data: { pr: { owner: 'team', repo: 'big', index: 1 }, path, structure: true }
				});
				expect(r.ok(), await r.text()).toBe(true);
			}));

	// The hidden Changes tab draws every file meanwhile: how long from the click until the last is drawn, and the
	// longest block since. After the server's measures, which must not find its caches warmed by this wait.
	await expect
		.poll(
			() =>
				page.evaluate(() => {
					const diffs = [...document.querySelectorAll('[data-testid="changes-diff"]')];
					return diffs.length > 0 && diffs.every((d) => d.getAttribute('aria-busy') !== 'true') && !document.querySelector('[data-pending]') ? diffs.length : 0;
				}),
			{ timeout: 120_000, intervals: [100] }
		)
		.toBe(SMALL + 2);
	logPerf('open PR: every diff drawn', performance.now() - opening);
	const longest = await page.evaluate(
		(from) => Math.max(0, ...(window as unknown as { __perf: { tasks: { at: number; ms: number }[] } }).__perf.tasks.filter((t) => t.at >= from).map((t) => t.ms)),
		openFrom
	);
	logPerf('open PR: longest task while the diffs draw', longest);

	const tabs = page.getByRole('navigation', { name: 'Pull request' });
	const tab = async (name: string, ready: () => Promise<unknown>) =>
		during(page, async () => {
			await tabs.getByRole('link', { name: new RegExp(`^${name}`) }).click();
			await expect(tabs.getByRole('link', { name: new RegExp(`^${name}`) })).toHaveAttribute('aria-current', 'page');
			await ready();
		});
	const tree = page.getByTestId('tree-file');
	const changes = () => expect(tree).toHaveCount(SMALL + 2, { timeout: 60_000 });
	const checks = () => expect(page.getByTestId('checks-list').or(page.getByText(/No checks/)).first()).toBeVisible({ timeout: 30_000 });
	const summary = () => expect(page.getByRole('heading', { name: 'Timeline' })).toBeVisible();
	/** A tab switch: input to paint against the donor's budget, and the time until the tab's content is on screen. */
	const switchTab = async (label: string, name: string, ready: () => Promise<unknown>, budget: number) => {
		const r = await tab(name, ready);
		logPerf(`${label} (input to paint)`, r.slowest, budget);
		logPerf(`${label} (to content)`, r.wall);
	};
	await switchTab('tab Changes (first)', 'Changes', changes, 650);
	await switchTab('tab Checks (first)', 'Checks', checks, 350);
	await switchTab('tab Summary', 'Summary', summary, 200);
	await switchTab('tab Changes', 'Changes', changes, 600);
	await switchTab('tab Checks', 'Checks', checks, 300);
	await tab('Changes', changes);

	// The 3,000-line added file, from the tree.
	const hugeFile = page.getByRole('region', { name: 'zz/huge.ts' });
	const opened = await during(page, async () => {
		await tree.filter({ hasText: 'huge.ts' }).click();
		await expect(hugeFile.locator('[data-line]').first()).toBeVisible();
	});
	logPerf('tree: open large file (input to paint)', opened.slowest, 250);
	logPerf('tree: open large file (to its lines)', opened.wall);
	logPerf('tree: open large file, longest task', opened.longest, 250);
	await switchTab('tab away from large diff', 'Checks', checks, 140);
	await switchTab('tab back to large diff', 'Changes', changes, 160);

	// Crumbs: jump through ten hunks' function crumbs quickly, then read down the large file as the header follows.
	const bigFile = page.getByRole('region', { name: 'src/big.ts' });
	await tree.filter({ hasText: 'big.ts' }).click();
	const crumbs = bigFile.getByTestId('hunk-crumb');
	await expect(crumbs.first()).toBeVisible({ timeout: 60_000 });
	const jumps = await during(page, async () => {
		// Each click shows a function whole and marks it; the mark fades in 2 s, so only the clicks are awaited.
		for (let i = 0; i < 10; i++) await crumbs.nth(i).click();
	});
	logPerf('crumbs: longest task during rapid jumps', jumps.longest, 50);
	await tree.filter({ hasText: 'huge.ts' }).click();
	await hugeFile.locator('[data-line]').first().hover();
	const reading = await during(page, async () => {
		for (let i = 0; i < 30; i++) await page.mouse.wheel(0, 600);
	});
	logPerf('crumbs: long tasks while the header follows the reader', reading.tasks.length, 0, 'long tasks');

	// Comment typing with the large file on the page: each key's input to paint, and its style and layout work. The
	// composer opens on src/big.ts, reached from the tree; the cost per key is the page's, not the file's.
	await tree.filter({ hasText: 'big.ts' }).click();
	const box = page.getByRole('textbox', { name: 'Comment' });
	// The gutter's + shows on hover; a re-render meanwhile can take it away, so hover and click again until it opens.
	// An added line: the file's first rows are context shown around the hunk, where no comment opens. Centred first, as
	// the sticky header covers a line at the top.
	const line = bigFile.locator('[data-line-type="change-addition"]').first();
	await expect(async () => {
		await line.evaluate((el) => el.scrollIntoView({ block: 'center' }));
		await line.hover();
		await bigFile.locator('[data-utility-button]').first().click({ timeout: 2000 });
		// Not `expect`: when it fails it reads the whole page for its report, which on 600 files hangs the page. The first
		// composer also loads its editor.
		await box.and(page.locator(':focus')).waitFor({ timeout: 10_000 });
	}).toPass({ timeout: 40_000 });
	const cdp = await page.context().newCDPSession(page);
	await cdp.send('Performance.enable');
	const metric = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
	const before = await metric();
	const typed: number[] = [];
	for (const key of 'this retry waits!!!!') typed.push((await during(page, () => box.press(key === ' ' ? 'Space' : key))).slowest);
	const after = await metric();
	const perKey = (name: string) => ((after[name] - before[name]) * 1000) / typed.length;
	logPerf('comment typing: key event p90', p90(typed), 64);
	logPerf('comment typing: style per key', perKey('RecalcStyleDuration'), 16);
	logPerf('comment typing: layout per key', perKey('LayoutDuration'), 8);
	await page.keyboard.press('Escape');

	// Leaving the PR while its diffs still draw: the click must not wait for them.
	await page.goto('/pr/team/big/1');
	await expect(title).toBeVisible();
	const leave = await during(page, async () => {
		await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
		await expect(rows(page).first()).toBeVisible();
	});
	logPerf('leave PR while its diffs draw (input to paint)', leave.slowest, 200);
	logPerf('leave PR while its diffs draw (to the queue)', leave.wall);
	logPerf('leave PR while its diffs draw, longest task', leave.longest, 250);
});

test('a large PR on a phone: open the large file, a tap while it draws, scrolling, the next file', async ({ page }) => {
	const desktop = page.viewportSize()!;
	await page.setViewportSize({ width: 390, height: 844 });
	const opened = await during(page, async () => {
		await page.goto('/pr/team/big/1?tab=changes');
		await expect(page.getByTestId('tree-file')).toHaveCount(SMALL + 2, { timeout: 60_000 });
	});
	logPerf('phone: open Changes (to its 600 files)', opened.wall);

	const lines = page.locator('[data-testid="diff-scroller"] [data-line]');
	const options = page.getByRole('dialog', { name: 'Diff options' });
	const drawing = () => page.locator('[data-pending], [data-testid="changes-diff"]:not([data-structured])').count();
	await page.getByRole('searchbox', { name: 'Find a file' }).fill('huge');
	// One measure: the tap comes with the file's first lines, before the rest have had their turn.
	let [toLines, waiting] = [0, 0];
	const from = performance.now();
	const open = await during(page, async () => {
		await page.getByRole('button', { name: /^huge\.ts/ }).click();
		await expect(lines.first()).toBeAttached();
		toLines = performance.now() - from;
		waiting = await drawing();
		await page.getByRole('button', { name: 'Diff options' }).click();
		await expect(options).toBeVisible();
	});
	logPerf('phone: open large file (to its lines)', toLines);
	logPerf('phone: parts still to draw at the tap', waiting, undefined, 'parts');
	logPerf('phone: open large file, and a tap while it draws (input to paint)', open.slowest, 200);
	logPerf('phone: open large file, longest task', open.longest, 250);
	await options.getByRole('button', { name: 'Close' }).click();
	await expect.poll(drawing, { timeout: 60_000 }).toBe(0);
	expect(await page.getByTestId('changes-diff').count(), 'only the open file is drawn').toBe(1);

	await lines.first().hover();
	const scroll = await during(page, async () => {
		for (let i = 0; i < 30; i++) await page.mouse.wheel(0, 900);
	});
	logPerf('phone: scrolling the large file, longest task', scroll.longest, 100);
	const next = await during(page, async () => {
		await page.getByRole('button', { name: 'Viewed, next file' }).click();
		await expect(page.getByTestId('changes-diff')).not.toHaveAttribute('data-path', 'zz/huge.ts');
		await expect(lines.first()).toBeVisible();
	});
	logPerf('phone: next file (input to paint)', next.slowest, 200);
	logPerf('phone: next file (to its lines)', next.wall);

	// The queue first: the large PR's desktop page would draw every file.
	await page.goto('/queue');
	await page.setViewportSize(desktop);
});

test('a timeline of 500 comments: render and reach its end', async ({ page }) => {
	logPerf('timeline: render 500+ items', await wall(page, async () => {
		await page.goto('/pr/team/big/2');
		await expect(page.getByText('Comment 500:')).toBeAttached({ timeout: 60_000 });
	}), 1500);
	logPerf('timeline: jump to the end', await wall(page, async () => {
		await page.getByText('Comment 500:').scrollIntoViewIfNeeded();
		await expect(page.getByText('Comment 500:')).toBeInViewport();
	}), 1000);
});

test('the heap after five more visits to the large PR, and a resize sweep on its diff', async ({ page }) => {
	const cdp = await page.context().newCDPSession(page);
	/** The JS heap in MB after garbage collection, collected until a pass frees under 1 MB. */
	const heap = async () => {
		let used = Infinity;
		for (let i = 0; i < 5; i++) {
			await cdp.send('HeapProfiler.collectGarbage');
			const next = (await cdp.send('Runtime.getHeapUsage')).usedSize;
			const freed = used - next;
			used = next;
			if (freed < 1_000_000) break;
		}
		return used / 1_000_000;
	};
	// In-app navigation, so the page and its heap stay the same: Queue, then the large PR's Changes, and back.
	const visit = async () => {
		await page.getByLabel('Search', { exact: true }).fill('A very large change');
		await rows(page).getByRole('link', { name: 'A very large change' }).click();
		await page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Changes/ }).click();
		await expect(page.getByTestId('tree-file')).toHaveCount(SMALL + 2, { timeout: 60_000 });
		await page.getByRole('link', { name: 'Pull requests', exact: true }).click();
		// Not `expect`, as above. How long leaving takes is the large PR's test's to measure.
		await rows(page).first().waitFor({ timeout: 60_000 });
	};
	await visit();
	const first = await heap();
	for (let i = 0; i < 5; i++) await visit();
	logPerf('heap kept by five more visits to the large PR', (await heap()) - first, 8, 'MB');

	// Resize: 32 steps from 1600 to 960 px on the large diff. The donor's guard is layouts and style recalcs per step.
	await page.getByLabel('Search', { exact: true }).fill('A very large change');
	await rows(page).getByRole('link', { name: 'A very large change' }).click();
	await page.getByRole('navigation', { name: 'Pull request' }).getByRole('link', { name: /^Changes/ }).click();
	await expect(page.getByTestId('tree-file')).toHaveCount(SMALL + 2, { timeout: 60_000 });
	await cdp.send('Performance.enable');
	const metric = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
	const steps: number[] = [];
	const before = await metric();
	for (let i = 0; i <= 32; i++) {
		const width = Math.round(1600 - (i * (1600 - 960)) / 32);
		const r = await during(page, () => page.setViewportSize({ width, height: 900 }));
		steps.push(r.longest);
	}
	const after = await metric();
	logPerf('resize: layouts per step', (after.LayoutCount - before.LayoutCount) / steps.length, 3.5, 'layouts');
	logPerf('resize: style recalcs per step', (after.RecalcStyleCount - before.RecalcStyleCount) / steps.length, 4.5, 'recalcs');
	logPerf('resize: longest task in a step', Math.max(...steps));
});

// Last: the push changes the large PR for whatever runs after it.
test('coming back to a big pull request: every file Viewed, then a push that touches them all', async ({ page }) => {
	// Every file's structure is read twice, in turn: about two minutes each in the container.
	test.setTimeout(600_000);
	const pr = { owner: 'team', repo: 'big', index: 1 };
	const paths = ['src/big.ts', ...Array.from({ length: SMALL }, (_, i) => smallPath(i)), 'zz/huge.ts'];
	const api = async (method: string, data: object) => {
		const r = await page.request.post(`/api/anvil.v1.PrService/${method}`, { data });
		expect(r.ok(), await r.text()).toBe(true);
		return (await r.json()) as { viewed?: { viewed?: boolean }; since?: { status: string } };
	};
	const tree = page.getByTestId('tree-file');
	/** Opens the PR's Changes, waits until every diff is drawn, scrolls src/big.ts and zz/huge.ts while the files' structure
	 * is read, then waits for all of it. */
	const read = async (when: string) => {
		const from = performance.now();
		const open = await during(page, async () => {
			await page.goto('/pr/team/big/1?tab=changes');
			await expect(tree).toHaveCount(SMALL + 2, { timeout: 60_000 });
		});
		logPerf(`${when}: open Changes (to its 600 files)`, open.wall);
		await expect
			.poll(
				() =>
					page.evaluate(() => {
						const diffs = [...document.querySelectorAll('[data-testid="changes-diff"]')];
						return document.querySelector('[data-pending]') ? 0 : diffs.length;
					}),
				{ timeout: 60_000, intervals: [100] }
			)
			.toBe(SMALL + 2);
		logPerf(`${when}: every diff drawn`, performance.now() - from);
		for (const path of ['src/big.ts', 'zz/huge.ts']) {
			await tree.filter({ hasText: path.split('/')[1] }).click();
			const line = page.getByRole('region', { name: path }).locator('[data-line]').first();
			await expect(line).toBeVisible({ timeout: 60_000 });
			await line.hover();
			const scroll = await during(page, async () => {
				for (let i = 0; i < 40; i++) await page.mouse.wheel(0, 600);
			});
			logPerf(`${when}: scrolling ${path}`, scroll.wall);
			logPerf(`${when}: scrolling ${path}, longest task`, scroll.longest, 100);
		}
		await expect(page.locator('[data-testid="changes-diff"][data-structured]')).toHaveCount(SMALL + 2, { timeout: 240_000 });
		logPerf(`${when}: every file's structure read`, performance.now() - from);
		logPerf(`${when}: longest task from opening to there`, await page.evaluate(() => Math.max(0, ...(window as unknown as { __perf: { tasks: { ms: number }[] } }).__perf.tasks.map((t) => t.ms))));
	};
	// The phone's test ticked one.
	await api('SetViewed', { pr, paths, viewed: false });
	await read('never read');

	await api('SetViewed', { pr, paths, viewed: true });
	pushed = true;
	try {
		await page.goto('/queue');
		await queue(page);
		// Reads the PR's new head.
		await api('GetPr', { pr });
		const again = await api('GetFileParts', { pr, path: 'src/big.ts', structure: true, sinceRead: true });
		expect(again.viewed?.viewed ?? false).toBe(false);
		// An Anvil from before "since your review" has no comparison to answer with.
		expect([undefined, 'changed']).toContain(again.since?.status);
		await read('coming back');
		await queue(page);
	} finally {
		pushed = false;
	}
});
