// The built-in Search pane in the console: a model-free list from the search service, opened from the switcher or a
// split menu in every mode, Quiet included. The RPC is stubbed with proto3 JSON enum names; no engine is reached.
import { expect, test } from './anvil.ts';
import { showsNoAi } from './ai-free.ts';
import { api, repo } from './goal.ts';
import type { Page, Route } from '@playwright/test';

const SEARCH = '**/api/anvil.v1.SearchService/Search';
const FETCH = '**/api/anvil.v1.SearchService/Fetch';
const dock = (page: Page) => page.getByTestId('repo-side-panel');
const pane = (page: Page) => page.getByTestId('search-pane');
const input = (page: Page) => pane(page).getByLabel('Search the web');
const turns = (page: Page) => pane(page).getByTestId('turn');

/** The request's query, from the Connect unary JSON body. */
function queryOf(route: Route): string {
	try {
		return String((JSON.parse(route.request().postData() ?? '{}') as { query?: string }).query ?? '');
	} catch {
		return '';
	}
}

/** Stubs both calls and keeps what each was asked: a search gives 40 results, an address the page `pages` has for it. */
async function stub(page: Page, pages: Record<string, object>) {
	const asked = { searched: [] as string[], opened: [] as string[] };
	const results = Array.from({ length: 40 }, (_, i) => ({ title: `Result ${i + 1}`, url: `https://example.com/${i + 1}`, snippet: 'What it says.', engines: ['ENGINE_BING'] }));
	await page.route(SEARCH, (route) => {
		asked.searched.push(queryOf(route));
		return route.fulfill({ json: { results, answered: ['ENGINE_BING'], benched: [] } });
	});
	await page.route(FETCH, (route) => {
		const { url } = route.request().postDataJSON() as { url: string };
		asked.opened.push(url);
		return route.fulfill({ json: pages[url] ?? { failure: { reason: 'FETCH_FAILURE_REASON_HTTP_STATUS', message: 'HTTP 404' } } });
	});
	return asked;
}
const ask = async (page: Page, text: string) => {
	await input(page).fill(text);
	await input(page).press('Enter');
};
const longPage = (url: string) => ({
	page: { title: 'The long guide', url, markdown: '# Guide\n\nAll of it, as *Markdown*.\n', html: Array.from({ length: 80 }, (_, i) => `<p>Paragraph ${i + 1}.</p>`).join('') }
});

/** Opens the console if it is folded, then opens the switcher's Search item. */
async function openSearch(page: Page) {
	await page.goto('/local');
	const opener = page.getByRole('button', { name: 'Open the console' });
	await expect(opener.or(dock(page).filter({ visible: true }))).toBeVisible();
	if (await opener.isVisible()) await opener.click();
	await expect(dock(page)).toBeVisible();
	await dock(page).getByRole('button', { name: 'Switch session' }).click();
	await page.getByRole('menuitem', { name: /^Search\b/ }).click();
	await expect(pane(page)).toBeVisible();
}

test('the Search item opens a pane: empty state, loading, a result turn, history, error, no results and all benched', async ({ page }) => {
	test.setTimeout(60_000);
	let releaseFirst = () => {};
	const firstGate = new Promise<void>((resolve) => (releaseFirst = resolve));
	await page.route(SEARCH, async (route) => {
		const query = queryOf(route);
		if (query === 'rust vec') await firstGate;
		if (query === 'broken query') {
			return route.fulfill({ status: 500, json: { code: 'internal', message: 'search failed upstream' } });
		}
		if (query === 'nothing here') {
			return route.fulfill({ json: { results: [], answered: ['ENGINE_BING'], benched: [] } });
		}
		if (query === 'all benched') {
			return route.fulfill({
				json: {
					results: [],
					answered: [],
					benched: [
						{ engine: 'ENGINE_BING', reason: 'BENCH_REASON_CAPTCHA', retrySeconds: 30 },
						{ engine: 'ENGINE_RIGHTDAO', reason: 'BENCH_REASON_REFUSED', retrySeconds: 0 },
						{ engine: 'ENGINE_DUCKDUCKGO', reason: 'BENCH_REASON_UNREACHABLE', retrySeconds: 120 }
					]
				}
			});
		}
		if (query === 'second query') {
			return route.fulfill({
				json: {
					results: [
						{
							title: 'Second result',
							url: 'https://example.com/second',
							snippet: 'The second answer.',
							engines: ['ENGINE_DUCKDUCKGO']
						}
					],
					answered: ['ENGINE_DUCKDUCKGO'],
					benched: []
				}
			});
		}
		return route.fulfill({
			json: {
				results: [
					{
						title: 'Rust Vec documentation',
						url: 'https://doc.rust-lang.org/std/vec/',
						snippet: 'A contiguous growable array type.',
						engines: ['ENGINE_BING']
					}
				],
				answered: ['ENGINE_BING', 'ENGINE_DUCKDUCKGO'],
				benched: [{ engine: 'ENGINE_RIGHTDAO', reason: 'BENCH_REASON_UNREACHABLE', retrySeconds: 120 }]
			}
		});
	});

	await openSearch(page);
	await expect(pane(page)).toHaveAccessibleName('Search');
	await expect(pane(page).getByRole('heading', { name: 'Search the web' })).toBeVisible();
	await expect(input(page)).toHaveAttribute('placeholder', 'Ask a question or paste a link');
	// Blank input does not submit; disabled until there is text.
	await expect(pane(page).getByRole('button', { name: 'Search', exact: true })).toBeDisabled();
	await input(page).fill('   ');
	await expect(input(page)).toHaveValue('   ');
	await expect(pane(page).getByRole('button', { name: 'Search', exact: true })).toBeDisabled();
	await input(page).press('Enter');
	await expect(turns(page)).toHaveCount(0);

	// Enter submits, showing loading while the unary call is held.
	await input(page).fill('rust vec');
	await input(page).press('Enter');
	await expect(pane(page).getByText('Searching…')).toBeVisible();
	await expect(input(page)).toHaveValue('');
	await expect(pane(page).getByRole('button', { name: 'Search', exact: true })).toBeDisabled();
	releaseFirst();

	const first = turns(page).last();
	await expect(first).toContainText('rust vec');
	const link = first.getByRole('link', { name: 'Rust Vec documentation' });
	await expect(link).toBeVisible();
	await expect(link).toHaveAttribute('href', 'https://doc.rust-lang.org/std/vec/');
	await expect(link).toHaveAttribute('target', '_blank');
	await expect(link).toHaveAttribute('rel', 'noreferrer');
	await expect(first).toContainText('https://doc.rust-lang.org/std/vec/');
	await expect(first).toContainText('A contiguous growable array type.');
	await expect(first).toContainText('Bing');
	await expect(first.getByTestId('search-status')).toContainText('Answered: Bing, DuckDuckGo');
	await expect(first.getByTestId('search-status')).toContainText('Benched: RightDao (Unreachable, retry 120s)');

	// A second query appends after the first: oldest first in the scrolling history.
	await input(page).fill('second query');
	await input(page).press('Enter');
	await expect(turns(page)).toHaveCount(2);
	await expect(turns(page).nth(0)).toContainText('rust vec');
	await expect(turns(page).nth(0)).toContainText('Rust Vec documentation');
	await expect(turns(page).nth(1)).toContainText('second query');
	await expect(turns(page).nth(1).getByRole('link', { name: 'Second result' })).toBeVisible();
	const box0 = await turns(page).nth(0).boundingBox();
	const box1 = await turns(page).nth(1).boundingBox();
	expect(box0!.y).toBeLessThan(box1!.y);

	// Error: the ConnectError message, in an alert.
	await input(page).fill('broken query');
	await input(page).press('Enter');
	await expect(turns(page).last().getByRole('alert')).toContainText('search failed upstream');

	// No results names the submitted query.
	await input(page).fill('nothing here');
	await input(page).press('Enter');
	const none = turns(page).last();
	await expect(none.getByRole('heading', { name: 'No results' })).toBeVisible();
	await expect(none).toContainText('nothing here');

	// All benched names every engine and its reason, with retry seconds only when positive.
	await input(page).fill('all benched');
	await input(page).press('Enter');
	const benched = turns(page).last();
	await expect(benched.getByRole('heading', { name: 'All engines are benched' })).toBeVisible();
	const status = benched.getByTestId('search-status');
	await expect(status).toContainText('Bing (Captcha, retry 30s)');
	await expect(status).toContainText('RightDao (Refused)');
	await expect(status).toContainText('DuckDuckGo (Unreachable, retry 120s)');
});

test('a new turn shows from its top: a long answer does not scroll the box to its end', async ({ page }) => {
	const results = Array.from({ length: 40 }, (_, i) => ({
		title: `Long result ${i + 1}`,
		url: `https://example.com/long/${i + 1}`,
		snippet: 'A result long enough to push the list well past the pane.',
		engines: ['ENGINE_BING']
	}));
	await page.route(SEARCH, (route) => route.fulfill({ json: { results, answered: ['ENGINE_BING'], benched: [] } }));
	await openSearch(page);
	await input(page).fill('long answer');
	await input(page).press('Enter');
	const last = turns(page).last();
	await expect(last.getByRole('link', { name: 'Long result 40' })).toBeAttached();
	// The query and the first result are in view; the last result is below the fold, not scrolled to.
	await expect(last.getByText('long answer', { exact: true })).toBeInViewport();
	await expect(last.getByRole('link', { name: 'Long result 1', exact: true })).toBeInViewport();
	await expect(last.getByRole('link', { name: 'Long result 40' })).not.toBeInViewport();
});

test('Split right and Split down offer Search beside a shell terminal and render both panes', async ({ page }) => {
	test.setTimeout(60_000);
	const dir = repo();
	let shell = '';
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		await page.goto(`/local/review?path=${encodeURIComponent(dir)}`);
		await page.getByRole('button', { name: 'Open the console' }).click();
		await expect(dock(page)).toBeVisible();
		await dock(page).getByRole('button', { name: 'New session' }).click();
		await dock(page).getByLabel('Shell').check();
		await dock(page).getByRole('button', { name: 'Start', exact: true }).click();
		await expect(dock(page).getByTestId('terminal')).toBeVisible();
		await expect(dock(page).getByRole('tab')).toHaveCount(1);
		const href = await dock(page).getByRole('link', { name: 'Session page' }).getAttribute('href');
		shell = new URL(href!, 'http://x').searchParams.get('id')!;

		// Split right offers Search beside the shell terminal.
		const splitRight = dock(page).getByRole('button', { name: 'Split right' });
		await splitRight.click();
		await expect(page.getByRole('menuitem', { name: /^Search\b/ })).toBeVisible();
		await page.getByRole('menuitem', { name: /^Search\b/ }).click();
		const split = dock(page).getByTestId('console-split');
		await expect(split).toHaveAttribute('data-dir', 'row');
		await expect(split.getByTestId('search-pane')).toBeVisible();
		await expect(split.getByTestId('terminal')).toBeVisible();
		await expect(dock(page).getByTestId('search-pane')).toHaveCount(1);

		// Unsplit puts each in a tab; Split down moves the same single Search pane beside the shell.
		await dock(page).getByRole('button', { name: 'Unsplit the group' }).click();
		await expect(split).toHaveCount(0);
		await dock(page).getByRole('tab', { name: /Shell/ }).click();
		const splitDown = dock(page).getByRole('button', { name: 'Split down' });
		await splitDown.click();
		await expect(page.getByRole('menuitem', { name: /^Search\b/ })).toBeVisible();
		await page.getByRole('menuitem', { name: /^Search\b/ }).click();
		const col = dock(page).getByTestId('console-split');
		await expect(col).toHaveAttribute('data-dir', 'col');
		await expect(col.getByTestId('search-pane')).toBeVisible();
		await expect(col.getByTestId('terminal')).toBeVisible();
		await expect(dock(page).getByTestId('search-pane')).toHaveCount(1);
		await expect(dock(page).getByRole('tab')).toHaveCount(1);
	} finally {
		if (shell) {
			await api(page, 'TerminalService/StopTerminal', { id: shell });
			await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: shell })).ok()).toBe(true);
		}
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

test('in Quiet mode the console opens, Search works, results show, no AI shows, and no agent or review request is sent', async ({ page }) => {
	test.setTimeout(60_000);
	try {
		expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' })).ok()).toBe(true);
		const queries: string[] = [];
		await page.route(SEARCH, (route) => {
			const query = queryOf(route);
			queries.push(query);
			return route.fulfill({
				json: {
					results: [
						{
							title: 'Quiet result',
							url: 'https://example.com/quiet',
							snippet: 'A quiet search answer.',
							engines: ['ENGINE_BING']
						}
					],
					answered: ['ENGINE_BING'],
					benched: []
				}
			});
		});
		const forbidden: string[] = [];
		page.on('request', (req) => {
			if (/StartTerminal|OpenChat|AgentService\/Send|GuideService|AiReviewService/.test(req.url())) forbidden.push(req.url());
		});

		await page.goto('/local');
		await expect(page.getByTestId('mode-toggle')).toHaveText('QUIET MODE');
		await openSearch(page);
		await expect(pane(page)).toHaveAccessibleName('Search');
		await input(page).fill('quiet search');
		await input(page).press('Enter');
		await expect(pane(page).getByRole('link', { name: 'Quiet result' })).toBeVisible();
		await expect(pane(page).getByTestId('search-status')).toContainText('Answered: Bing');
		expect(queries).toEqual(['quiet search']);
		await showsNoAi(page, 'the Search pane in Quiet mode');
		expect(forbidden).toEqual([]);
	} finally {
		await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
});

test('a pasted address opens the page as text, and anything else is searched', async ({ page }) => {
	const thin = { page: { title: 'App', url: 'https://app.example/', markdown: 'Loading', html: '<p>Loading</p>', thin: true } };
	const asked = await stub(page, { 'https://site.example/start': longPage('https://site.example/docs/guide'), 'HTTP://app.example': thin });
	await openSearch(page);
	await expect(pane(page)).toContainText('paste a link to read that page here');

	// Anything that isn't one whole address is searched.
	const words = ['example.com', 'what is https://site.example/start', 'https://site.example/start down?'];
	for (const [i, text] of words.entries()) {
		await ask(page, text);
		await expect(turns(page).nth(i).getByTestId('search-status')).toBeVisible();
	}
	expect(asked).toEqual({ searched: words, opened: [] });

	// The page reads from its top, below the long answers before it.
	await ask(page, '  https://site.example/start ');
	const opened = turns(page).last().getByTestId('fetched-page');
	await expect(opened.getByRole('heading', { name: 'The long guide' })).toBeInViewport();
	await expect(opened.getByText('Paragraph 1.', { exact: true })).toBeInViewport();
	await expect(opened.getByText('Paragraph 80.')).not.toBeInViewport();
	const address = opened.getByRole('link', { name: 'https://site.example/docs/guide' });
	await expect(address).toHaveAttribute('href', 'https://site.example/docs/guide');
	await expect(address).toHaveAttribute('target', '_blank');

	// A page that needs its scripts says so, with what there is and the original.
	await ask(page, 'HTTP://app.example');
	await expect(turns(page).last()).toContainText('It may need its own scripts to fill in.');
	await expect(turns(page).last().getByText('Loading', { exact: true })).toBeVisible();
	await expect(turns(page).last().getByRole('link', { name: 'Open the original' })).toHaveAttribute('href', 'https://app.example/');

	// One that can't be opened says why, and keeps its link.
	await ask(page, 'https://site.example/gone');
	await expect(turns(page).last().getByRole('alert')).toHaveText('Couldn’t open this page: HTTP 404');
	await expect(turns(page).last().getByRole('link', { name: 'https://site.example/gone' })).toHaveAttribute('href', 'https://site.example/gone');
	expect(asked).toEqual({ searched: words, opened: ['https://site.example/start', 'HTTP://app.example', 'https://site.example/gone'] });
});

test('Read here opens a result in the pane', async ({ page }) => {
	const asked = await stub(page, {});
	let release = () => {};
	const gate = new Promise<void>((done) => (release = done));
	await page.route(FETCH, async (route) => {
		const { url } = route.request().postDataJSON() as { url: string };
		asked.opened.push(url);
		await gate;
		await route.fulfill({ json: longPage(url) });
	});
	await openSearch(page);
	await ask(page, 'guides');
	const result = turns(page).first().getByTestId('search-result').nth(1);
	const read = result.getByRole('button', { name: 'Read here' });
	await read.click();
	// One answer at a time.
	await expect(turns(page).last()).toContainText('Opening the page…');
	await expect(read).toBeDisabled();
	release();
	await expect(turns(page)).toHaveCount(2);
	await expect(turns(page).last().getByRole('heading', { name: 'The long guide' })).toBeInViewport();
	await expect(turns(page).last().getByText('Paragraph 1.', { exact: true })).toBeInViewport();
	await expect(read).toBeEnabled();
	expect(asked.opened).toEqual(['https://example.com/2']);
	// The title still leaves for the site.
	const title = result.getByRole('link', { name: 'Result 2' });
	await expect(title).toHaveAttribute('href', 'https://example.com/2');
	await expect(title).toHaveAttribute('target', '_blank');
});

test('Copy on an opened page copies its Markdown', async ({ page }) => {
	await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
	const url = 'https://site.example/guide';
	const guide = longPage(url);
	await stub(page, { [url]: guide });
	await openSearch(page);
	await ask(page, url);
	await turns(page).getByRole('button', { name: 'Copy as Markdown' }).click();
	await expect(turns(page).getByRole('button', { name: 'Copied' })).toBeVisible();
	expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(guide.page.markdown);
});

test('in Quiet mode a page opens, and no agent is asked', async ({ page }) => {
	try {
		expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' })).ok()).toBe(true);
		const url = 'https://site.example/quiet';
		await stub(page, { [url]: longPage(url) });
		const forbidden: string[] = [];
		page.on('request', (req) => {
			if (/StartTerminal|OpenChat|OpenPair|AgentService\/Send|PairService|GuideService|AiReviewService/.test(req.url())) forbidden.push(req.url());
		});
		await openSearch(page);
		await expect(page.getByTestId('mode-toggle')).toHaveText('QUIET MODE');
		await ask(page, url);
		await expect(turns(page).getByRole('heading', { name: 'The long guide' })).toBeVisible();
		await showsNoAi(page, 'an opened page in Quiet mode');
		expect(forbidden).toEqual([]);
	} finally {
		await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
});
