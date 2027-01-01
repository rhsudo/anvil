import { expect, test } from './anvil.ts';
import type { Locator, Page } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { settingsSaved } from './goal.ts';

// The Summary tab against a Forgejo whose PR timeline is a real capture (this repository's PR #9: pushes, a force
// push, the merge) plus one review, which a one-person repository could not produce.
const TOKEN = 'e2e-summary-token-81a2';
const data = (name: string) => JSON.parse(readFileSync(new URL(`../crates/server/tests/data/${name}`, import.meta.url), 'utf8'));
const timeline = [
	...data('forgejo-timeline.json'),
	{ id: 9001, type: 'review', review_id: 77, body: '', user: { login: 'bo' }, created_at: '2026-12-02T01:00:00Z' }
];
const reviews = [{ id: 77, state: 'APPROVED', body: 'Looks **right**.', user: { login: 'bo' }, submitted_at: '2026-12-02T01:00:00Z' }];
const commits = data('forgejo-pr-commits.json');

let forgejo: Server;
let base = '';
const leaks: string[] = [];

const description = [
	'# Why',
	'',
	'| Area | Change |',
	'|---|---|',
	'| queue | faster |',
	'',
	'- [ ] check the tree',
	'',
	'<script>window.pwned = true</script>',
	'',
	'See [the notes](docs/notes.md).',
	'',
	'```d2',
	'queue -> worker: dispatch',
	'steps: { next: { worker.style.stroke-width: 4 } }',
	'```',
	'',
	'```mermaid',
	'flowchart LR',
	'  Sync --> Queue',
	'```',
	'',
	'```mermaid',
	'flowchart LR',
	'  A -->',
	'```',
	...[
		// Each names an image on another host: the image shape, its key escaped, an actor's icon, a label's HTML.
		['flowchart LR', '  Shape@{ img: "https://tracker.invalid/shape.png" }'],
		['flowchart LR', '  Escaped@{ "\\x69mg": "https://tracker.invalid/escaped.png" }'],
		['sequenceDiagram', '  participant Ann', '  properties Ann: {"icon": "https://tracker.invalid/icon.png"}', '  Ann->>Ann: hi'],
		[
			'%%{init: {"dompurifyConfig": {"FORBID_TAGS": ["b"]}}}%%',
			'flowchart LR',
			`  Label["kept <a href='https://example.invalid/'>link</a> <img src='https://tracker.invalid/label.png'><svg><image href='https://tracker.invalid/svg.png'/><filter id='f'><feImage href='https://tracker.invalid/filter.png'/></filter><rect width='9' height='9' filter='url(#f)'/></svg><video poster='https://tracker.invalid/poster.png'></video><table background='https://tracker.invalid/table.png'><tr><td>cell</td></tr></table>"]`
		],
		// CSS that requests a file (BASE is the fake Forgejo), and a button that opens a panel over the whole page.
		['%%{init: {"themeCSS": ".label{background-image:url(BASE/leak/theme)}"}}%%', 'flowchart LR', '  Themed --> Done'],
		['flowchart LR', `  Styled["<b style='background:url(BASE/leak/label)'>styled</b>"]`],
		[
			'flowchart LR',
			`  Cover["<button popovertarget='cover'>Details</button><div id='cover' popover='manual' style='position:fixed;inset:0;width:100vw;height:100vh;background:red'>FAKE</div>"]`
		]
	].flatMap((fence) => ['', '```mermaid', ...fence, '```'])
].join('\n');

const pr = () => {
	const repository = { full_name: 'team/sum', name: 'sum', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/sum/pulls/1`,
		title: 'A PR with a story',
		body: description.replaceAll('BASE', base),
		user: { login: 'ana' },
		state: 'closed',
		merged: true,
		draft: false,
		mergeable: false,
		created_at: '2026-12-01T21:00:00Z',
		updated_at: '2026-12-02T01:00:00Z',
		labels: [],
		requested_reviewers: [],
		comments: 0,
		review_comments: 0,
		additions: 2,
		deletions: 1,
		changed_files: 1,
		base: { ref: 'main', sha: 'base', repo: repository },
		head: { ref: 'story', sha: 'headsum', repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const path = req.url?.split('?')[0] ?? '';
		if (path.startsWith('/leak/')) leaks.push(path);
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
		if (path === '/api/v1/repos/issues/search') return json([], 0);
		if (path === '/api/v1/repos/team/sum/pulls/1') return json(pr());
		if (path === '/api/v1/repos/team/sum/pulls/1.diff')
			return res.end(
				['diff --git a/a.ts b/a.ts', 'index 1..2 100644', '--- a/a.ts', '+++ b/a.ts', '@@ -1,1 +1,2 @@', '-a', '+b', '+c', ''].join('\n')
			);
		if (path === '/api/v1/repos/team/sum/issues/1/timeline') return json(timeline, timeline.length);
		if (path === '/api/v1/repos/team/sum/pulls/1/reviews') return json(reviews, reviews.length);
		if (path === '/api/v1/repos/team/sum/pulls/1/commits') return json(commits, commits.length);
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
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

test('a PR opens on Summary: its description rendered safely, then its timeline', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/sum/1');
	await expect(page.getByRole('link', { name: 'Summary' })).toHaveAttribute('aria-current', 'page');

	const text = page.getByTestId('description');
	// The author's `# Why` sits under the page's title, not beside it.
	await expect(text.getByRole('heading', { name: 'Why', level: 3 })).toBeVisible();
	await expect(text.getByRole('table')).toBeVisible();
	const box = text.getByRole('checkbox', { name: 'check the tree' });
	await expect(box).toBeDisabled();
	await expect(text.locator('script')).toHaveCount(0);
	expect(await page.evaluate(() => (window as unknown as { pwned?: boolean }).pwned)).toBeUndefined();
	await expect(text.getByRole('link', { name: 'the notes' })).toHaveAttribute('href', `${base}/team/sum/src/commit/headsum/docs/notes.md`);

	const rail = page.getByRole('list', { name: 'Timeline' });
	await expect(rail).toContainText('force-pushed');
	await expect(rail).toContainText('merged this pull request');
	// Pushes carry their subjects from the PR's commits; a push of more than 8 previews 4 until Show all.
	await expect(rail).toContainText('G4b: tree and outline without checkboxes');
	await expect(rail).not.toContainText('G4b review');
	await rail.getByRole('button', { name: 'Show all 10' }).click();
	await expect(rail).toContainText('G4b review: v marks files, not symbols');
	await expect(rail.getByText('Approved', { exact: true })).toBeVisible();
	await expect(rail).toContainText('Looks right.');
	// Its stats: opened, then merged, with its lead time. Merged is the final state, a point in time: it has no total
	// (no "Merged 0s").
	const totals = page.getByTestId('stats').getByTestId('stats-total');
	await expect(totals.first()).toHaveText(/^Open /);
	await expect(totals.filter({ hasText: /^Merged/ })).toHaveCount(0);
	await expect(page.getByTestId('stats-lead')).toBeVisible();

	// Changes shows the diff; back on Summary the page is as it was.
	await page.getByRole('link', { name: /^Changes/ }).click();
	await expect(page).toHaveURL(/\?tab=changes$/);
	await expect(page.getByTestId('tree-file')).toHaveCount(1);
	await page.getByRole('link', { name: 'Summary' }).click();
	await expect(page.getByTestId('description')).toBeVisible();
});

test('d2 and mermaid fences in a description are drawn; a broken one shows its error and source', async ({ page }) => {
	await signIn(page);
	await page.goto('/pr/team/sum/1');
	const text = page.getByTestId('description');
	const d2 = text.locator('[data-testid="fence-diagram"][data-lang="d2"]');
	await expect(d2.frameLocator('iframe').locator('svg').first()).toContainText('dispatch', { timeout: 20000 });
	// Its step is a frame of its own.
	await d2.getByRole('button', { name: 'next', exact: true }).click();
	await expect(d2.getByRole('button', { name: 'next', exact: true })).toHaveAttribute('aria-pressed', 'true');
	const [drawn, broken] = [text.locator('[data-lang="mermaid"]').first(), text.locator('[data-lang="mermaid"]').nth(1)];
	await expect(drawn.frameLocator('iframe').locator('svg').first()).toBeVisible({ timeout: 20000 });
	// The label is drawn inside its box, not only present somewhere in the SVG's text.
	await expect(drawn.frameLocator('iframe').locator('foreignObject').getByText('Queue', { exact: true })).toBeVisible();
	await expect(broken.getByRole('alert')).toContainText('Could not draw this diagram');
	await expect(broken.locator('pre')).toContainText('A -->');
	// The expanded view opens in a dialog and closes.
	await drawn.getByRole('button', { name: 'Expand diagram' }).click();
	await expect(page.getByRole('dialog')).toBeVisible();
	await page.getByRole('dialog').getByRole('button', { name: 'Close' }).click();
	await expect(page.getByRole('dialog')).toBeHidden();
	// mermaid pan keys (donor browser check): the focused canvas zooms with +, pans with an arrow, and 0 puts it back.
	// In the page, not the dialog: there this small diagram fits whole even at the largest zoom, so it never pans.
	const canvas = drawn.getByRole('group', { name: 'Diagram', exact: true });
	const art = canvas.locator('div').first();
	const transform = () => art.evaluate((e) => e.style.transform);
	const start = await transform();
	await canvas.focus();
	const zoomIn = drawn.getByRole('button', { name: 'Zoom in' });
	while (await zoomIn.isEnabled()) await page.keyboard.press('+');
	const zoomed = await transform();
	// The drawing grows with its frame.
	const width = async (of: Locator) => (await of.boundingBox())!.width;
	const frame = drawn.locator('iframe');
	await expect.poll(async () => (await width(frame.contentFrame().locator('svg').first())) / (await width(frame))).toBeCloseTo(1, 1);
	await page.keyboard.press('ArrowRight');
	await page.keyboard.press('ArrowDown');
	await expect.poll(transform).not.toBe(zoomed);
	await expect(drawn.getByRole('button', { name: 'Reset view' })).toBeEnabled();
	await page.keyboard.press('0');
	await expect.poll(transform).toBe(start);
});

test('a mermaid fence never requests an image from another host', async ({ page }) => {
	const requested: string[] = [];
	page.on('request', (r) => {
		if (new URL(r.url()).hostname === 'tracker.invalid') requested.push(r.url());
	});
	await signIn(page);
	await page.goto('/pr/team/sum/1');
	const fences = page.getByTestId('description').locator('[data-lang="mermaid"]');
	await expect(fences).toHaveCount(9);
	// Each fence ends drawn or refused. An image is requested before that: the drawing waits for it, or is in the page.
	for (const fence of await fences.all()) await expect(fence.locator('iframe, [role="alert"]').first()).toBeVisible({ timeout: 20000 });
	// A link in a label keeps its text only, as the last pass over the SVG drops every <a>.
	await expect(fences.nth(5).frameLocator('iframe').locator('foreignObject')).toContainText('kept link');
	await expect(fences.nth(5).frameLocator('iframe').locator('foreignObject a')).toHaveCount(0);
	expect(requested).toEqual([]);
	for (const [i, source] of [[2, 'shape.png'], [3, 'escaped.png'], [4, 'icon.png']] as const) {
		await expect(fences.nth(i).getByRole('alert')).toContainText('images are disabled');
		await expect(fences.nth(i).locator('pre')).toContainText(source);
	}
});

test("a fence's CSS and HTML stay out of the page: no request, and nothing drawn over it", async ({ page }) => {
	// Watched from the start: Mermaid could put a fence in the page only while it draws.
	await page.addInitScript(() => {
		const entered: string[] = ((window as unknown as { entered: string[] }).entered = []);
		new MutationObserver((changes) => {
			for (const node of changes.flatMap((c) => [...c.addedNodes])) {
				if (!(node instanceof Element)) continue;
				for (const e of [node, ...node.querySelectorAll('*')]) {
					if (e.localName === 'foreignObject' || (e.localName === 'style' && e.textContent?.includes('/leak/'))) entered.push(e.localName);
				}
			}
		}).observe(document, { childList: true, subtree: true });
		// A drawing counts only from the frame that draws it: these come from the page itself.
		if (window === top) setInterval(() => postMessage({ svg: '<svg viewBox="0 0 9 9"><text>FORGED</text></svg>' }, '*'), 5);
	});
	leaks.length = 0;
	await signIn(page);
	await page.goto('/pr/team/sum/1');
	const fences = page.getByTestId('description').locator('[data-lang="mermaid"]');
	await expect(fences).toHaveCount(9);
	for (const fence of await fences.all()) await expect(fence.locator('iframe, [role="alert"]').first()).toBeVisible({ timeout: 20000 });
	await expect.soft(fences.nth(6).frameLocator('iframe').locator('svg').first()).toContainText('Themed');
	// A request goes out as the diagram is laid out: it would have arrived by now.
	await page.waitForTimeout(1000);
	expect.soft(leaks).toEqual([]);
	expect.soft([...new Set(await page.evaluate(() => (window as unknown as { entered: string[] }).entered))]).toEqual([]);

	// Tab from the canvas reaches the page's next control, never the label's button, and the page stays uncovered.
	const cover = fences.nth(8);
	await cover.getByRole('group', { name: 'Diagram', exact: true }).focus();
	await page.keyboard.press('Tab');
	await expect.soft(cover.getByText('Diagram source')).toBeFocused();
	await page.keyboard.press('Enter');
	await page.getByRole('link', { name: 'Summary' }).click({ trial: true, timeout: 5000 });
});
