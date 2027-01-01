// Pair and web search on the phone, in WebKit, the engine an iPhone uses: both open from the Sessions tab. Pair runs on the
// fake pi (tests/fake-pi), but for the last answer's sources, which are stubbed; the search service is stubbed too, so
// no model and no search engine is reached.
import { devices, type Page } from '@playwright/test';
import { basename } from 'node:path';
import { showsNoAi } from './ai-free.ts';
import { expect, test } from './anvil.ts';
import { repo } from './goal.ts';
import { endInView, longAnswer } from './long-answer.ts';
import { back, ok, onComputer, stubPair, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const pane = (page: Page) => page.getByTestId('pair-pane');
const box = (page: Page) => page.getByRole('textbox', { name: 'Ask about your code' });
const answers = (page: Page) => pane(page).getByTestId('answer').locator('strong');
const menu = (page: Page) => page.getByRole('dialog', { name: 'Pair', exact: true });
const openMenu = (page: Page) => page.getByRole('button', { name: 'Pair menu' }).tap();
const ask = async (page: Page, text: string) => {
	await box(page).fill(text);
	await page.getByRole('button', { name: 'Send', exact: true }).tap();
};

test('Pair answers on the phone and can be stopped, cleared and given a model', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	await ok(page, 'SettingsService/UpdateSettings', { settings: { pair: { model: 'local/fast', thinking: 'low', maxSearches: 3, maxFetches: 3 } } });
	const { path } = await ok(page, 'LocalService/AddRepo', { path: dir });
	const { path: other } = await ok(page, 'LocalService/AddRepo', { path: repo() });

	// From the Sessions tab, a repository is picked first.
	await page.goto('/sessions');
	await page.getByRole('region', { name: 'Ask' }).getByRole('link', { name: /^Pair/ }).tap();
	await expect(title(page)).toHaveText('Pair');
	await expect(page.getByRole('main').locator('a[href*="?pair="]')).toHaveCount(2);
	await page.getByRole('main').getByRole('link', { name: new RegExp(`^${basename(path)}`) }).tap();
	const header = page.locator('header');
	await expect(header).toContainText(`${basename(path)} · local/fast`);

	// The answer comes with its thinking and its tool calls; no page backs it.
	await ask(page, 'What is the answer? replay-tool');
	await expect(answers(page)).toHaveText('42', { timeout: 20_000 });
	await expect(pane(page).getByTestId('thinking').first()).toBeAttached();
	await expect(pane(page).getByTestId('tool').first()).toContainText('read');
	await expect(pane(page).getByTestId('pair-unsourced')).toBeVisible();

	// While it answers there is Stop; the next question can be typed, not sent.
	await ask(page, 'Explain it slow-reply:3000');
	const stop = pane(page).getByRole('button', { name: 'Stop', exact: true });
	await expect(stop).toBeVisible({ timeout: 15_000 });
	await box(page).fill('half a thought');
	await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeDisabled();
	await openMenu(page);
	await expect(menu(page).getByRole('button', { name: 'Clear the conversation' })).toBeDisabled();
	await menu(page).getByRole('button', { name: 'Close' }).tap();
	await stop.tap();
	await expect(pane(page).getByText('Answer stopped.')).toBeVisible({ timeout: 15_000 });
	await expect(stop).toHaveCount(0);

	// What is typed is there again after leaving, and so is the conversation.
	await back(page).tap();
	await expect(title(page)).toHaveText('Sessions');
	await page.goBack();
	await expect(box(page)).toHaveValue('half a thought');
	await expect(answers(page)).toHaveText('42');

	// Another model goes on with the same conversation.
	await openMenu(page);
	await menu(page).getByLabel('Model').selectOption('local/plain');
	await menu(page).getByRole('button', { name: 'Close' }).tap();
	await expect(header).toContainText('local/plain');
	await expect(answers(page)).toHaveText('42');

	// Pair mode has it too, and the next answer runs on the picked model.
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_PAIR' });
	const asked = page.waitForRequest((r) => r.url().endsWith('PairService/Ask'));
	await ask(page, 'And again? replay-tool');
	expect((await asked).postDataJSON().model).toBe('local/plain');
	await expect(answers(page)).toHaveCount(2, { timeout: 20_000 });

	// The computer shows the same conversation, in its own pane.
	await onComputer(page, async () => {
		await expect(pane(page).getByRole('button', { name: 'Clear', exact: true })).toBeEnabled({ timeout: 15_000 });
		await expect(answers(page)).toHaveCount(2);
	});
	await expect(box(page)).toBeVisible();

	// Another repository has a conversation of its own.
	const goTo = async (repository: string) => {
		await openMenu(page);
		await menu(page).getByLabel('Repository').selectOption({ label: basename(repository) });
		await expect(header).toContainText(basename(repository));
		await expect(menu(page)).toBeHidden();
	};
	await goTo(other);
	await expect(pane(page)).toContainText('Ask pi anything');
	await goTo(path);
	await expect(answers(page)).toHaveCount(2);

	// One that opens only after the reader went back to the first never shows under the first's name.
	let go = () => {};
	const held = new Promise<void>((done) => (go = done));
	await page.route('**/anvil.v1.PairService/OpenPair', async (r) => {
		if ((r.request().postDataJSON() as { path: string }).path === other) await held;
		await r.continue();
	});
	const late = page.waitForResponse((r) => r.url().endsWith('PairService/OpenPair') && (r.request().postDataJSON() as { path: string }).path === other);
	await goTo(other);
	await goTo(path);
	await expect(answers(page)).toHaveCount(2);
	go();
	await late;
	// As long as its chat takes to show.
	await page.waitForTimeout(700);
	await expect(answers(page)).toHaveCount(2);
	await expect(header).toContainText(basename(path));
	await page.unroute('**/anvil.v1.PairService/OpenPair');

	await openMenu(page);
	await menu(page).getByRole('button', { name: 'Clear the conversation' }).tap();
	await expect(menu(page)).toBeHidden();
	await expect(pane(page)).toContainText('Ask pi anything', { timeout: 15_000 });
	await expect(answers(page)).toHaveCount(0);

	// The pages an answer rests on.
	const turns = [
		{ id: 'r1', role: 'PAIR_ROLE_READER', text: 'How?', state: 'PAIR_TURN_STATE_DONE' },
		{ id: 'a1', role: 'PAIR_ROLE_PAIR', text: 'So.', state: 'PAIR_TURN_STATE_DONE', sources: [{ url: 'https://doc.rust-lang.org/', title: 'Rust documentation' }] }
	];
	await stubPair(page, () => turns);
	await page.reload();
	await pane(page).getByText('Sources (1)').tap();
	await expect(pane(page).getByRole('link', { name: 'Rust documentation' })).toHaveAttribute('href', 'https://doc.rust-lang.org/');
	await expect(pane(page).getByTestId('pair-unsourced')).toHaveCount(0);

	// What the server refuses is said, and tried again: the page's own second try is refused too.
	let refused = 0;
	await page.route('**/anvil.v1.PairService/OpenPair', async (r) => {
		await r.fulfill({ status: 412, json: { code: 'failed_precondition', message: 'No model is set' } });
		refused++;
	});
	await page.reload();
	await expect.poll(() => refused).toBe(2);
	await expect(pane(page).getByRole('alert').first()).toContainText('No model is set');
	await page.unroute('**/anvil.v1.PairService/OpenPair');
	await page.getByRole('button', { name: 'Try again' }).tap();
	await expect(box(page)).toBeVisible();
	await expect(pane(page).getByRole('alert')).toHaveCount(0);
});

/** A new repository's Pair, open. */
async function openPair(page: Page) {
	await ok(page, 'SettingsService/UpdateSettings', { settings: { pair: { model: 'local/fast', thinking: 'low', maxSearches: 3, maxFetches: 3 } } });
	const { path } = await ok(page, 'LocalService/AddRepo', { path: repo() });
	await page.goto(`/sessions?pair=${encodeURIComponent(path)}`);
	await expect(pane(page)).toContainText('Ask pi anything', { timeout: 20_000 });
}

test('a long answer stays in view on the phone as its thinking folds and its sources show', async ({ page }) => {
	test.setTimeout(120_000);
	await longAnswer(page, pane(page), () => openPair(page), (text) => ask(page, text));
});

test('five short answers in a row each end in view', async ({ page }) => {
	test.setTimeout(120_000);
	await openPair(page);
	for (let n = 1; n <= 5; n++) {
		await ask(page, `Question ${n} replay-tool`);
		await expect(answers(page)).toHaveCount(n, { timeout: 20_000 });
		await expect(pane(page).getByRole('button', { name: 'Stop', exact: true })).toHaveCount(0);
		await endInView(pane(page), `answer ${n}`);
	}
});

test('a web search gives links without any AI', async ({ page }) => {
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' });
	const results = Array.from({ length: 30 }, (_, i) => ({ title: `Result ${i + 1}`, url: `https://example.com/${i + 1}`, snippet: 'What it says.', engines: ['ENGINE_BING'] }));
	const benched = [{ engine: 'ENGINE_RIGHTDAO', reason: 'BENCH_REASON_CAPTCHA', retrySeconds: 30 }];
	let go = () => {};
	const held = new Promise<void>((done) => (go = done));
	await page.route('**/anvil.v1.SearchService/Search', async (r) => {
		const { query } = r.request().postDataJSON() as { query: string };
		if (query === 'broken') return r.fulfill({ status: 500, json: { code: 'internal', message: 'search failed upstream' } });
		if (query === 'nothing') return r.fulfill({ json: { results: [], answered: ['ENGINE_BING'], benched: [] } });
		if (query === 'benched') return r.fulfill({ json: { results: [], answered: [], benched } });
		if (query === 'first') await held;
		return r.fulfill({ json: { results, answered: ['ENGINE_BING'], benched } });
	});
	const input = page.getByRole('textbox', { name: 'Search the web' });
	const turns = page.getByTestId('turn');
	const search = async (words: string) => {
		await input.fill(words);
		await page.getByRole('button', { name: 'Send', exact: true }).tap();
	};

	await page.goto('/sessions');
	await page.getByRole('button', { name: 'Sessions menu' }).tap();
	await page.getByRole('dialog', { name: 'Sessions' }).getByRole('button', { name: 'Search the web' }).tap();
	await expect(title(page)).toHaveText('Search the web');

	await showsNoAi(page, 'Search the web');

	await search('first');
	await expect(turns.getByText('Searching…')).toBeVisible();
	// The next one can be typed meanwhile, not sent.
	await input.fill('second');
	await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeDisabled();
	go();
	const link = turns.getByRole('link', { name: 'Result 1', exact: true });
	await expect(link).toHaveAttribute('href', 'https://example.com/1');
	await expect(link).toHaveAttribute('target', '_blank');
	await expect(turns.getByTestId('search-status')).toContainText('Benched: RightDao (Captcha, retry 30s)');

	// A long answer shows from its top, below the one before.
	await page.getByRole('button', { name: 'Send', exact: true }).tap();
	const second = turns.nth(1);
	await expect(second.getByRole('link', { name: 'Result 1', exact: true })).toBeInViewport();
	await expect(second.getByText('second', { exact: true })).toBeInViewport();
	await expect(second.getByRole('link', { name: 'Result 30' })).not.toBeInViewport();

	await search('nothing');
	await expect(turns.last()).toContainText('No results for “nothing”.');
	await search('benched');
	await expect(turns.last()).toContainText('All engines are benched');
	await search('broken');
	await expect(turns.last().getByRole('alert')).toContainText('search failed upstream');

	// Earlier searches and what is typed are there again after leaving.
	await input.fill('half a thought');
	await back(page).tap();
	await expect(title(page)).toHaveText('Sessions');
	await page.getByRole('region', { name: 'Ask' }).getByRole('link', { name: /^Search the web/ }).tap();
	await expect(turns).toHaveCount(5);
	await expect(input).toHaveValue('half a thought');
});

test("a pasted address and a result's Read here open the page on the phone", async ({ page }) => {
	const wide = `<table><tbody><tr>${'<td>a wide cell</td>'.repeat(30)}</tr></tbody></table><pre><code>${'x'.repeat(600)}</code></pre><p>${'y'.repeat(600)}</p>`;
	const html = `<p>The first line.</p>${wide}${'<p>More of it.</p>'.repeat(80)}<p>The last line.</p>`;
	const opened: string[] = [];
	await page.route('**/anvil.v1.SearchService/Fetch', (r) => {
		const { url } = r.request().postDataJSON() as { url: string };
		opened.push(url);
		return r.fulfill({ json: { page: { title: 'T'.repeat(200), url: `${url}?${'q'.repeat(200)}`, markdown: 'text', html } } });
	});
	const results = Array.from({ length: 30 }, (_, i) => ({ title: `Result ${i + 1}`, url: `https://example.com/${i + 1}`, snippet: 'What it says.', engines: ['ENGINE_BING'] }));
	await page.route('**/anvil.v1.SearchService/Search', (r) => r.fulfill({ json: { results, answered: ['ENGINE_BING'], benched: [] } }));
	const turns = page.getByTestId('turn');
	const send = async (text: string) => {
		await page.getByRole('textbox', { name: 'Search the web' }).fill(text);
		await page.getByRole('button', { name: 'Send', exact: true }).tap();
	};
	/** The last turn is the page, from its top, no wider than the screen. */
	const reads = async () => {
		const shown = turns.last().getByTestId('fetched-page');
		await expect(shown.getByText('The first line.')).toBeInViewport();
		await expect(shown.getByText('The last line.')).not.toBeInViewport();
		const over = await page.getByTestId('search-pane').evaluate((pane) => [pane, ...pane.querySelectorAll('ol, li, article'), document.documentElement].map((e) => e.scrollWidth - e.clientWidth));
		expect(Math.max(...over)).toBeLessThanOrEqual(0);
	};

	await page.goto('/sessions?search');
	await send('guides');
	const read = turns.first().getByRole('button', { name: 'Read here' }).first();
	expect((await read.boundingBox())!.height).toBeGreaterThanOrEqual(44);
	await read.tap();
	await reads();
	await send('https://site.example/guide');
	await expect(turns).toHaveCount(3);
	await reads();
	expect((await turns.last().getByRole('button', { name: 'Copy as Markdown' }).boundingBox())!.height).toBeGreaterThanOrEqual(44);
	expect(opened).toEqual(['https://example.com/1', 'https://site.example/guide']);
});
