// Pair's console pane: opened from the switcher and split menus, the repository's pi chat shown live (thinking, tool
// calls, rendered Markdown) through the fake pi, the model picker, Clear, Stop, the last answer's sources and Unsourced
// flag, reload, and Quiet mode. Only the sources test stubs PairService's WatchPair; the rest runs on the server and
// the fake pi (tests/fake-pi), so no model, search or fetch is reached.
import { expect, streamsOverHttp, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';
import { editorText, typeIn } from './editor.ts';
import { api, repo } from './goal.ts';
import { longAnswer } from './long-answer.ts';
import type { Page, Route } from '@playwright/test';

const dock = (page: Page) => page.getByTestId('repo-side-panel');
const pane = (page: Page) => page.getByTestId('pair-pane');
const toggle = (page: Page) => page.getByTestId('mode-toggle');

const envelope = (flag: number, body: object) => {
	const json = Buffer.from(JSON.stringify(body));
	const head = Buffer.alloc(5);
	head.writeUInt8(flag, 0);
	head.writeUInt32BE(json.length, 1);
	return Buffer.concat([head, json]);
};

/** The first enveloped frame of a server stream's request. */
function streamPath(route: Route): string {
	const buf = route.request().postDataBuffer();
	if (!buf || buf.length < 5) return '';
	return String(JSON.parse(buf.subarray(5, 5 + buf.readUInt32BE(1)).toString('utf8')).path ?? '');
}

/** WatchPair answers with `turns` for `path`; every other Pair call reaches the server. */
async function stubWatch(page: Page, path: string, turns: object[]) {
	await streamsOverHttp(page);
	await page.route('**/api/anvil.v1.PairService/WatchPair', async (route) => {
		if (streamPath(route) !== path) return route.fallback();
		return route.fulfill({
			status: 200,
			contentType: 'application/connect+json',
			body: Buffer.concat([envelope(0, { turns, running: false, error: '' }), envelope(2, {})])
		});
	});
}

/** Settings › Pair model, which the pane opens with until the reader picks another. */
async function pairModel(page: Page, model: string) {
	const res = await api(page, 'SettingsService/UpdateSettings', {
		settings: { pair: { model, thinking: 'low', maxSearches: 3, maxFetches: 3 } }
	});
	if (!res.ok()) throw new Error(`UpdateSettings failed: ${await res.text()}`);
}

async function ask(page: Page, text: string) {
	await typeIn(page, pane(page), 'Message', text);
	await pane(page).getByRole('button', { name: 'Send', exact: true }).click();
}

async function addRepo(page: Page, dir: string): Promise<string> {
	const res = await api(page, 'LocalService/AddRepo', { path: dir });
	if (!res.ok()) throw new Error(`AddRepo failed: ${await res.text()}`);
	return (await res.json()).path as string;
}

async function openConsole(page: Page, path: string) {
	await page.goto(`/local/review?path=${encodeURIComponent(path)}`);
	const opener = page.getByRole('button', { name: 'Open the console' });
	await expect(opener.or(dock(page).filter({ visible: true }))).toBeVisible();
	if (await opener.isVisible()) await opener.click();
	await expect(dock(page)).toBeVisible();
}

async function openPairFromSwitcher(page: Page) {
	await dock(page).getByRole('button', { name: 'Switch session' }).click();
	await page.getByRole('menuitem', { name: /^Pair\b/ }).click();
	await expect(pane(page)).toBeVisible();
}

async function startShell(page: Page): Promise<string> {
	await dock(page).getByRole('button', { name: 'New session' }).click();
	await dock(page).getByLabel('Shell').check();
	await dock(page).getByRole('button', { name: 'Start', exact: true }).click();
	await expect(dock(page).getByTestId('terminal')).toBeVisible();
	const href = await dock(page).getByRole('link', { name: 'Session page' }).getAttribute('href');
	return new URL(href!, 'http://x').searchParams.get('id')!;
}

async function stopShell(page: Page, shell: string) {
	if (!shell) return;
	await api(page, 'TerminalService/StopTerminal', { id: shell });
	await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: shell })).ok()).toBe(true);
}

test('Pair opens from the switcher and split menus beside a real shell, with the last answer\'s sources', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const path = await addRepo(page, dir);
	let shell = '';
	try {
		await pairModel(page, 'local/fast');
		await stubWatch(page, path, [
			{ id: 'r1', role: 'PAIR_ROLE_READER', text: 'How do I retry a fetch?', state: 'PAIR_TURN_STATE_DONE' },
			{
				id: 'a1',
				role: 'PAIR_ROLE_PAIR',
				text: 'Use backoff, see [Rust docs](https://doc.rust-lang.org/).',
				state: 'PAIR_TURN_STATE_DONE',
				sources: [{ url: 'https://doc.rust-lang.org/', title: 'Rust documentation' }],
				links: [{ url: 'https://doc.rust-lang.org/', fetched: true, sourceIndex: 0 }]
			}
		]);
		await openConsole(page, path);
		await openPairFromSwitcher(page);
		await expect(pane(page)).toHaveAccessibleName('Pair');
		await expect(combobox(page, 'Pair model')).toHaveText('local/fast');
		// No search box: the pane is its conversation.
		await expect(pane(page).getByRole('searchbox')).toHaveCount(0);

		const sources = pane(page).getByTestId('pair-sources');
		await expect(sources).toContainText('Sources');
		await expect(sources.getByRole('link', { name: 'Rust documentation' })).toHaveAttribute('href', 'https://doc.rust-lang.org/');
		await expect(pane(page).getByTestId('pair-unsourced')).toHaveCount(0);

		// An unsent message survives the console's layout changing (a session starting remounts the pane).
		await typeIn(page, pane(page), 'Message', 'half a thought');

		// Start a real shell terminal and split Pair beside it from both split menus.
		shell = await startShell(page);
		await dock(page).getByRole('button', { name: 'Split right' }).click();
		await expect(page.getByRole('menuitem', { name: /^Pair\b/ })).toBeVisible();
		await page.getByRole('menuitem', { name: /^Pair\b/ }).click();
		const rowSplit = dock(page).getByTestId('console-split');
		await expect(rowSplit).toHaveAttribute('data-dir', 'row');
		await expect(rowSplit.getByTestId('pair-pane')).toBeVisible();
		await expect(rowSplit.getByTestId('terminal')).toBeVisible();
		await expect(dock(page).getByTestId('pair-pane')).toHaveCount(1);
		await expect.poll(() => editorText(pane(page), 'Message')).toBe('half a thought');

		await dock(page).getByRole('button', { name: 'Unsplit the group' }).click();
		await expect(dock(page).getByTestId('console-split')).toHaveCount(0);
		await dock(page).getByRole('tab', { name: /Shell/ }).click();
		await dock(page).getByRole('button', { name: 'Split down' }).click();
		await expect(page.getByRole('menuitem', { name: /^Pair\b/ })).toBeVisible();
		await page.getByRole('menuitem', { name: /^Pair\b/ }).click();
		const colSplit = dock(page).getByTestId('console-split');
		await expect(colSplit).toHaveAttribute('data-dir', 'col');
		await expect(colSplit.getByTestId('pair-pane')).toBeVisible();
		await expect(colSplit.getByTestId('terminal')).toBeVisible();
		await expect(dock(page).getByTestId('pair-pane')).toHaveCount(1);
	} finally {
		await stopShell(page, shell);
		await api(page, 'LocalService/RemoveRepo', { path });
	}
});

test('Pair shows its thinking, tool calls and rendered answer, picks a model, and Clear starts afresh', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const path = await addRepo(page, dir);
	try {
		await pairModel(page, 'local/fast');
		await openConsole(page, path);
		await openPairFromSwitcher(page);
		await expect(combobox(page, 'Pair model')).toHaveText('local/fast');

		// The fake pi replays a recorded run: a thinking block, a tool call, then "The answer is **42**."
		await ask(page, 'What is the answer? replay-tool');
		const transcript = pane(page).getByTestId('transcript');
		await expect(transcript.getByTestId('answer').locator('strong')).toHaveText('42', { timeout: 20_000 });
		await expect(transcript.getByTestId('thinking').first()).toBeAttached();
		await expect(transcript.getByTestId('tool').first()).toContainText('read');
		// No fetched page backs it.
		await expect(pane(page).getByTestId('pair-unsourced')).toHaveText('Unsourced');

		// Another model reopens the same conversation with it; the next answer runs on it.
		const opens: string[] = [];
		page.on('request', (r) => {
			if (r.url().endsWith('PairService/OpenPair')) opens.push(String(JSON.parse(r.postData() ?? '{}').model ?? ''));
		});
		await choose(page, 'Pair model', 'local/plain');
		await expect.poll(() => opens).toContain('local/plain');
		await expect(combobox(page, 'Pair model')).toHaveText('local/plain');
		await expect(transcript.getByTestId('answer').locator('strong')).toHaveText('42', { timeout: 15_000 });
		const asked = page.waitForRequest((r) => r.url().endsWith('PairService/Ask'));
		await ask(page, 'And again? replay-tool');
		expect(JSON.parse((await asked).postData() ?? '{}').model).toBe('local/plain');
		await expect(transcript.getByTestId('answer')).toHaveCount(2, { timeout: 20_000 });

		// A reload keeps the picked model (the open chat's), not Settings › Pair model.
		await page.reload();
		await expect(pane(page)).toBeVisible({ timeout: 15_000 });
		await expect(combobox(page, 'Pair model')).toHaveText('local/plain', { timeout: 15_000 });
		await expect(transcript.getByTestId('answer')).toHaveCount(2, { timeout: 15_000 });

		// Settings › Pair's budgets change under the open pane: the next answer reopens the chat (a new pi on the same
		// id), and the pane follows it instead of going quiet.
		const res = await api(page, 'SettingsService/UpdateSettings', {
			settings: { pair: { model: 'local/fast', thinking: 'low', maxSearches: 4, maxFetches: 3 } }
		});
		expect(res.ok()).toBe(true);
		await ask(page, 'Once more? replay-tool');
		await expect(transcript.getByTestId('answer')).toHaveCount(3, { timeout: 20_000 });
		await expect(combobox(page, 'Pair model')).toHaveText('local/plain');

		// Clear empties the conversation, here and on the server.
		await pane(page).getByRole('button', { name: 'Clear', exact: true }).click();
		await expect(transcript.getByTestId('turn')).toHaveCount(0, { timeout: 15_000 });
		await expect(transcript).toContainText('Ask pi anything');
		await expect(pane(page).getByTestId('pair-unsourced')).toHaveCount(0);
		await page.reload();
		await expect(pane(page)).toBeVisible({ timeout: 15_000 });
		await expect(pane(page).getByTestId('transcript')).toContainText('Ask pi anything', { timeout: 15_000 });
		await expect(pane(page).getByTestId('turn')).toHaveCount(0);
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path });
	}
});

test('a running Pair answer offers only Stop, stops through StopPair, and reload keeps the conversation', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const path = await addRepo(page, dir);
	try {
		await pairModel(page, 'local/fast');
		await openConsole(page, path);
		await openPairFromSwitcher(page);
		await expect(combobox(page, 'Pair model')).toHaveText('local/fast');

		await ask(page, 'Explain it slow-reply:3000');
		const stop = pane(page).getByRole('button', { name: 'Stop', exact: true });
		await expect(stop).toBeVisible({ timeout: 15_000 });
		await expect(pane(page).getByRole('button', { name: 'Steer' })).toHaveCount(0);
		await expect(pane(page).getByRole('button', { name: 'Follow up' })).toHaveCount(0);
		await expect(pane(page).getByRole('button', { name: 'Clear', exact: true })).toBeDisabled();
		const stopped = page.waitForRequest((r) => r.url().endsWith('PairService/StopPair'));
		await stop.click();
		expect(JSON.parse((await stopped).postData() ?? '{}').path).toBe(path);
		await expect(pane(page).getByText('Answer stopped.')).toBeVisible({ timeout: 15_000 });
		await expect(pane(page).getByRole('button', { name: 'Clear', exact: true })).toBeEnabled();

		// Reload reopens the same conversation.
		await page.reload();
		await expect(pane(page)).toBeVisible({ timeout: 15_000 });
		await expect(pane(page).getByTestId('turn').filter({ hasText: 'Explain it' })).toHaveCount(1, { timeout: 15_000 });
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path });
	}
});

test('Pair is hidden in Quiet, with its switcher and split menu entries, and returns in Assistant', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const path = await addRepo(page, dir);
	let shell = '';
	try {
		await pairModel(page, 'local/fast');
		await openConsole(page, path);
		shell = await startShell(page);

		await dock(page).getByRole('button', { name: 'Split right' }).click();
		await expect(page.getByRole('menuitem', { name: /^Pair\b/ })).toBeVisible();
		await page.getByRole('menuitem', { name: /^Pair\b/ }).click();
		await expect(dock(page).getByTestId('console-split')).toHaveAttribute('data-dir', 'row');
		await expect(pane(page)).toBeVisible();

		// Quiet: the Pair pane leaves the split tab, and the shell stays reachable in it.
		await toggle(page).click();
		await page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ }).click();
		await expect(toggle(page)).toHaveText('QUIET MODE');
		await expect(pane(page)).toHaveCount(0);
		await expect(dock(page).getByTestId('terminal')).toBeVisible();
		await expect(dock(page).getByRole('tab', { name: /Shell/ })).toBeVisible();

		// Pair is absent from the switcher and split menus; the shell remains.
		await dock(page).getByRole('button', { name: 'Switch session' }).click();
		await expect(page.getByRole('menuitem', { name: /^Search\b/ })).toBeVisible();
		await expect(page.getByRole('menuitem', { name: /^Pair\b/ })).toHaveCount(0);
		await page.keyboard.press('Escape');
		await dock(page).getByRole('button', { name: 'Split right' }).click();
		await expect(page.getByRole('menuitem', { name: /^Search\b/ })).toBeVisible();
		await expect(page.getByRole('menuitem', { name: /^Pair\b/ })).toHaveCount(0);
		await page.keyboard.press('Escape');

		// Assistant returns the Pair pane on its chat.
		await toggle(page).click();
		await page.getByRole('menuitem', { name: /^✓?\s*Assistant\b/ }).click();
		await expect(toggle(page)).toHaveText('ASSISTANT MODE');
		await expect(pane(page)).toBeVisible();
		await expect(pane(page).getByTestId('transcript')).toBeVisible({ timeout: 15_000 });
	} finally {
		await stopShell(page, shell);
		await api(page, 'LocalService/RemoveRepo', { path });
		await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
});

/** A new repository's Pair, open. */
async function openPair(page: Page) {
	await pairModel(page, 'local/fast');
	const path = await addRepo(page, repo());
	await page.goto(`/sessions?pair=${encodeURIComponent(path)}`);
	await expect(pane(page)).toContainText('Ask pi anything', { timeout: 20_000 });
}

test('a long answer stays in view as its thinking folds and its sources show', async ({ page }) => {
	test.setTimeout(120_000);
	await longAnswer(page, pane(page), () => openPair(page), (text) => ask(page, text));
});

test('a lost stream: the answer pi saved still shows once Pair\'s turn ends', async ({ page }) => {
	test.setTimeout(90_000);
	let streams = 0;
	await page.routeWebSocket(/AgentService\/WatchChat/, (ws) => {
		const server = ws.connectToServer();
		if (++streams > 1) return;
		// From the first tool result on, only the sign that the connection is alive comes through.
		let lost = false;
		server.onMessage((m) => {
			lost ||= typeof m !== 'string' && m.includes('"toolResult"');
			if (!lost || typeof m === 'string') ws.send(m);
		});
	});
	await openPair(page);
	await ask(page, 'Tell me replay-long');
	await expect(pane(page).getByTestId('answer').locator('strong').last()).toHaveText('last', { timeout: 40_000 });
	await expect(pane(page).getByTestId('tool')).toHaveCount(5);
	await expect(pane(page).getByRole('button', { name: 'Send', exact: true })).toBeVisible();
	expect(streams).toBe(2);
});

test('a stopped or failed answer is not read again, and keeps saying so', async ({ page }) => {
	test.setTimeout(90_000);
	let streams = 0;
	await page.routeWebSocket(/AgentService\/WatchChat/, (ws) => {
		streams++;
		ws.connectToServer();
	});
	await openPair(page);
	await ask(page, 'Explain it slow-reply:3000');
	await pane(page).getByRole('button', { name: 'Stop', exact: true }).click();
	const stopped = pane(page).getByText('Answer stopped.');
	await expect(stopped).toBeVisible({ timeout: 15_000 });
	const before = streams;
	// A page that lost an answer reads it again after a second.
	await page.waitForTimeout(2500);
	expect(streams).toBe(before);
	await expect(stopped).toBeVisible();

	await ask(page, 'exit 1');
	const failed = pane(page).getByRole('alert').filter({ hasText: 'Answer interrupted.' });
	await expect(failed).toBeVisible({ timeout: 15_000 });
	const then = streams;
	await page.waitForTimeout(2500);
	expect(streams).toBe(then);
	await expect(failed).toBeVisible();
});
