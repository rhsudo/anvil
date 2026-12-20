// Pair's console pane (goal "Pair programmer", group 3): opened from the switcher and split menus, sourced answers
// with typed links and attachments, History across repositories, running/Stop/error, reload, and Quiet mode. The
// PairService RPCs are stubbed; no model, search or fetch is reached.
import { expect, test } from './anvil.ts';
import { api, repo } from './goal.ts';
import type { Page, Route } from '@playwright/test';

const dock = (page: Page) => page.getByTestId('repo-side-panel');
const pane = (page: Page) => page.getByTestId('pair-pane');
const askInput = (page: Page) => pane(page).getByLabel('Ask Pair');
const toggle = (page: Page) => page.getByTestId('mode-toggle');

type WireAttachment = { path: string; startLine?: number; endLine?: number; text?: string };
type WireSource = { url: string; title?: string };
type WireLink = { url: string; fetched: boolean; sourceIndex: number };
type WireTurn = {
	id: string;
	role: string;
	text: string;
	attachments: WireAttachment[];
	sources: WireSource[];
	links: WireLink[];
	unsourced: boolean;
	state: string;
	createdMs: string;
	updatedMs: string;
};
type RepoStub = { turns: WireTurn[]; running: boolean; error: string };
type WireHit = { path: string; turnId: string; snippet: string; createdMs: string };

const turn = (id: string, role: string, text: string, state = 'PAIR_TURN_STATE_DONE', extra: Partial<WireTurn> = {}): WireTurn => ({
	id,
	role,
	text,
	attachments: [],
	sources: [],
	links: [],
	unsourced: false,
	state,
	createdMs: '1',
	updatedMs: '1',
	...extra
});

const envelope = (flag: number, body: object) => {
	const json = Buffer.from(JSON.stringify(body));
	const head = Buffer.alloc(5);
	head.writeUInt8(flag, 0);
	head.writeUInt32BE(json.length, 1);
	return Buffer.concat([head, json]);
};

/** The request's message: plain Connect JSON unary, or the first enveloped frame of a server stream. */
function requestMessage(route: Route): Record<string, any> {
	const buf = route.request().postDataBuffer();
	if (!buf || !buf.length) return {};
	try {
		return JSON.parse(buf.toString('utf8'));
	} catch {
		// A streaming request body is a flag byte, a 4-byte big-endian length, then the JSON.
	}
	if (buf.length >= 5) {
		try {
			return JSON.parse(buf.subarray(5, 5 + buf.readUInt32BE(1)).toString('utf8'));
		} catch {
			// Fall through to an empty message.
		}
	}
	return {};
}

type Stub = {
	watchPaths: string[];
	asks: Record<string, any>[];
	stops: Record<string, any>[];
	archiveQueries: string[];
};

async function stubPair(page: Page, repos: Record<string, RepoStub>, hits: WireHit[] = []): Promise<Stub> {
	const stub: Stub = { watchPaths: [], asks: [], stops: [], archiveQueries: [] };
	await page.route('**/api/anvil.v1.PairService/**', async (route) => {
		const req = requestMessage(route);
		const method = new URL(route.request().url()).pathname.split('/').pop();
		if (method === 'WatchPair') {
			const path = String(req.path ?? '');
			stub.watchPaths.push(path);
			const st = repos[path] ?? { turns: [], running: false, error: '' };
			const snap = { turns: st.turns, running: st.running, error: st.error ?? '' };
			return route.fulfill({
				status: 200,
				contentType: 'application/connect+json',
				body: Buffer.concat([envelope(0, snap), envelope(2, {})])
			});
		}
		if (method === 'Ask') {
			stub.asks.push(req);
			const path = String(req.path ?? '');
			const st = (repos[path] ??= { turns: [], running: false, error: '' });
			const text = String(req.text ?? '');
			if (text === 'refuse me') {
				return route.fulfill({ status: 500, json: { code: 'failed_precondition', message: 'Pair is unavailable' } });
			}
			const readerId = `r${st.turns.length + 1}`;
			st.turns.push(turn(readerId, 'PAIR_ROLE_READER', text, 'PAIR_TURN_STATE_DONE', { attachments: req.attachments ?? [] }));
			if (text === 'fail answer') {
				st.turns.push(turn(`a${st.turns.length}`, 'PAIR_ROLE_PAIR', 'The model failed.', 'PAIR_TURN_STATE_ERROR'));
				st.running = false;
			} else {
				st.turns.push(turn(`a${st.turns.length + 1}`, 'PAIR_ROLE_PAIR', '', 'PAIR_TURN_STATE_RUNNING'));
				st.running = true;
			}
			return route.fulfill({ json: {} });
		}
		if (method === 'StopPair') {
			stub.stops.push(req);
			const st = repos[String(req.path ?? '')];
			if (st) {
				const runningTurn = st.turns.findLast((t) => t.state === 'PAIR_TURN_STATE_RUNNING');
				if (runningTurn) runningTurn.state = 'PAIR_TURN_STATE_STOPPED';
				st.running = false;
			}
			return route.fulfill({ json: {} });
		}
		if (method === 'SearchArchive') {
			stub.archiveQueries.push(String(req.query ?? ''));
			return route.fulfill({ json: { hits } });
		}
		return route.fulfill({ json: {} });
	});
	return stub;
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

const sourcedHistory = (): WireTurn[] => [
	turn('r1', 'PAIR_ROLE_READER', 'How do I retry a fetch?', 'PAIR_TURN_STATE_DONE', {
		attachments: [
			{
				path: 'src/retry.ts',
				startLine: 12,
				endLine: 18,
				text: 'export async function fetchWithRetry() {\n  // ...\n}'
			}
		]
	}),
	turn('a1', 'PAIR_ROLE_PAIR', 'Use backoff, and see [Rust docs](https://doc.rust-lang.org/) and https://unfetched.example/page for details.', 'PAIR_TURN_STATE_DONE', {
		sources: [{ url: 'https://doc.rust-lang.org/', title: 'Rust documentation' }],
		links: [
			{ url: 'https://doc.rust-lang.org/', fetched: true, sourceIndex: 0 },
			{ url: 'https://unfetched.example/page', fetched: false, sourceIndex: -1 }
		]
	}),
	turn('r2', 'PAIR_ROLE_READER', 'And a link you did not fetch?'),
	turn('a2', 'PAIR_ROLE_PAIR', 'No fetched page: https://unknown.example/x', 'PAIR_TURN_STATE_DONE', {
		links: [{ url: 'https://unknown.example/x', fetched: false, sourceIndex: -1 }],
		unsourced: true
	})
];

test('Pair opens from the switcher and split menus beside a real shell, rendering attachments and sourced answers', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const path = await addRepo(page, dir);
	let shell = '';
	const repos: Record<string, RepoStub> = { [path]: { turns: sourcedHistory(), running: false, error: '' } };
	try {
		await stubPair(page, repos);
		await openConsole(page, path);
		await openPairFromSwitcher(page);
		await expect(pane(page)).toHaveAccessibleName('Pair');

		// The reader turn carries the typed attachment.
		const attachment = pane(page).getByTestId('pair-attachment');
		await expect(attachment).toContainText('src/retry.ts');
		await expect(attachment).toContainText('12–18');
		await expect(attachment).toContainText('fetchWithRetry');

		// Fetched link, struck-through unfetched link (not an anchor), sources list.
		await expect(pane(page).getByRole('link', { name: 'Rust docs' })).toHaveAttribute('href', 'https://doc.rust-lang.org/');
		const unfetched = pane(page).getByText('https://unfetched.example/page', { exact: true });
		await expect(unfetched).toHaveCSS('text-decoration-line', 'line-through');
		expect(await unfetched.evaluate((el) => el.tagName)).toBe('SPAN');
		await expect(pane(page).getByRole('link', { name: 'https://unfetched.example/page' })).toHaveCount(0);
		const sources = pane(page).getByTestId('pair-sources');
		await expect(sources).toContainText('Sources');
		await expect(sources.getByRole('link', { name: 'Rust documentation' })).toHaveAttribute('href', 'https://doc.rust-lang.org/');

		// An answer with no fetched cited page is marked unsourced.
		await expect(pane(page).getByTestId('pair-unsourced')).toContainText('Unsourced');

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

test('a running Pair answer shows Stop, stops through StopPair, shows inline errors, and reload keeps the conversation', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const path = await addRepo(page, dir);
	const repos: Record<string, RepoStub> = {
		[path]: {
			turns: [
				turn('r1', 'PAIR_ROLE_READER', 'First question'),
				turn('a1', 'PAIR_ROLE_PAIR', 'First answer.'),
				turn('r2', 'PAIR_ROLE_READER', 'Break it'),
				turn('a2', 'PAIR_ROLE_PAIR', 'The model failed.', 'PAIR_TURN_STATE_ERROR')
			],
			running: false,
			error: ''
		}
	};
	try {
		const stub = await stubPair(page, repos);
		await openConsole(page, path);
		await openPairFromSwitcher(page);
		await expect(pane(page).getByText('First answer.')).toBeVisible();
		await expect(pane(page).getByRole('alert').filter({ hasText: 'The model failed.' })).toBeVisible();

		// Ask starts an answer; the snapshot shows it running with a Stop button.
		await askInput(page).fill('slow question');
		await askInput(page).press('Enter');
		await expect(pane(page).getByTestId('pair-stop')).toBeVisible({ timeout: 10_000 });
		await expect(pane(page).getByRole('status').filter({ hasText: 'Answering…' })).toBeVisible();
		expect(stub.asks.at(-1)?.path).toBe(path);
		expect(stub.asks.at(-1)?.text).toBe('slow question');

		// Stop calls StopPair and the answer becomes stopped.
		await pane(page).getByTestId('pair-stop').click();
		await expect(pane(page).getByText('Answer stopped.')).toBeVisible({ timeout: 10_000 });
		await expect(pane(page).getByTestId('pair-stop')).toHaveCount(0);
		expect(stub.stops.at(-1)?.path).toBe(path);

		// An Ask refusal shows inline as an alert.
		await askInput(page).fill('refuse me');
		await askInput(page).press('Enter');
		await expect(pane(page).getByRole('alert').filter({ hasText: 'Pair is unavailable' })).toBeVisible();

		// Reload reopens the same conversation: stopped answer and the earlier error stay, no Stop button.
		await page.reload();
		await expect(pane(page)).toBeVisible({ timeout: 15_000 });
		await expect(pane(page).getByText('First answer.')).toBeVisible({ timeout: 15_000 });
		await expect(pane(page).getByText('Answer stopped.')).toBeVisible();
		await expect(pane(page).getByRole('alert').filter({ hasText: 'The model failed.' })).toBeVisible();
		await expect(pane(page).getByTestId('pair-stop')).toHaveCount(0);
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path });
	}
});

test('History searches across repositories and a hit opens its repository focused on the turn', async ({ page }) => {
	test.setTimeout(90_000);
	const dirA = repo();
	const dirB = repo();
	const pathA = await addRepo(page, dirA);
	const pathB = await addRepo(page, dirB);
	const nameA = pathA.split('/').filter(Boolean).pop()!;
	const nameB = pathB.split('/').filter(Boolean).pop()!;
	const bTurns: WireTurn[] = [];
	for (let i = 0; i < 20; i++) {
		bTurns.push(turn(`r-${i}`, 'PAIR_ROLE_READER', `Question ${i} in repository B`));
		bTurns.push(i === 5 ? turn('hit-turn', 'PAIR_ROLE_PAIR', 'Answer from repository B') : turn(`a-${i}`, 'PAIR_ROLE_PAIR', `Answer ${i} in repository B`));
	}
	const hits: WireHit[] = [
		{ path: pathA, turnId: 'a1', snippet: 'How do I [retry] uploads in repo A?', createdMs: '1' },
		{ path: pathB, turnId: 'hit-turn', snippet: 'How do I [retry] uploads in repo B?', createdMs: '2' }
	];
	const repos: Record<string, RepoStub> = {
		[pathA]: { turns: [turn('r1', 'PAIR_ROLE_READER', 'Question in A'), turn('a1', 'PAIR_ROLE_PAIR', 'Answer in A')], running: false, error: '' },
		[pathB]: { turns: bTurns, running: false, error: '' }
	};
	try {
		const stub = await stubPair(page, repos, hits);
		await openConsole(page, pathA);
		await openPairFromSwitcher(page);
		await expect.poll(() => stub.watchPaths.includes(pathA)).toBe(true);

		const historyInput = pane(page).getByLabel('Search Pair history');
		await historyInput.fill('retry');
		await historyInput.press('Enter');
		const list = pane(page).getByTestId('pair-history');
		await expect(list).toBeVisible();
		await expect(list).toContainText(nameA);
		await expect(list).toContainText(nameB);
		await expect(list).toContainText('uploads in repo A');
		await expect(list).toContainText('uploads in repo B');
		expect(stub.archiveQueries).toEqual(['retry']);

		// Selecting the other repository's hit opens that repository's Pair pane at the hit turn.
		await pane(page).getByTestId('pair-history-hit').filter({ hasText: 'repo B' }).click();
		await expect.poll(() => stub.watchPaths.includes(pathB)).toBe(true);
		await expect(pane(page)).toBeVisible();
		const focused = pane(page).locator('[data-turn-id="hit-turn"]');
		await expect(focused).toHaveAttribute('data-focused', 'true');
		await expect(focused).toContainText('Answer from repository B');
		await expect(focused).toBeInViewport();
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: pathA });
		await api(page, 'LocalService/RemoveRepo', { path: pathB });
	}
});

test('Pair is hidden in Quiet, and switching to Quiet stops a running answer that shows stopped on return', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const path = await addRepo(page, dir);
	const repos: Record<string, RepoStub> = {
		[path]: {
			turns: [turn('r1', 'PAIR_ROLE_READER', 'Why is it slow?'), turn('a1', 'PAIR_ROLE_PAIR', '', 'PAIR_TURN_STATE_RUNNING')],
			running: true,
			error: ''
		}
	};
	let shell = '';
	try {
		await stubPair(page, repos);
		await openConsole(page, path);
		shell = await startShell(page);

		// Pair splits beside the running shell in one tab.
		await dock(page).getByRole('button', { name: 'Split right' }).click();
		await expect(page.getByRole('menuitem', { name: /^Pair\b/ })).toBeVisible();
		await page.getByRole('menuitem', { name: /^Pair\b/ }).click();
		const split = dock(page).getByTestId('console-split');
		await expect(split).toHaveAttribute('data-dir', 'row');
		await expect(pane(page).getByRole('status').filter({ hasText: 'Answering…' })).toBeVisible();
		await expect(pane(page).getByTestId('pair-stop')).toBeVisible();

		// Quiet: the server's StopAll marks the running Pair turn stopped. The hidden Pair pane leaves the
		// split shell+Pair tab, and the shell stays reachable in that tab.
		await toggle(page).click();
		await page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ }).click();
		await expect(toggle(page)).toHaveText('QUIET MODE');
		repos[path].running = false;
		const runningTurn = repos[path].turns.findLast((t) => t.state === 'PAIR_TURN_STATE_RUNNING');
		if (runningTurn) runningTurn.state = 'PAIR_TURN_STATE_STOPPED';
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

		// Assistant returns the Pair pane with the answer stopped and no Stop button.
		await toggle(page).click();
		await page.getByRole('menuitem', { name: /^✓?\s*Assistant\b/ }).click();
		await expect(toggle(page)).toHaveText('ASSISTANT MODE');
		await expect(pane(page)).toBeVisible();
		await expect(pane(page).getByText('Answer stopped.')).toBeVisible({ timeout: 10_000 });
		await expect(pane(page).getByTestId('pair-stop')).toHaveCount(0);
	} finally {
		await stopShell(page, shell);
		await api(page, 'LocalService/RemoveRepo', { path });
		await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	}
});
