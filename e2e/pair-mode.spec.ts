// Pair as the third mode (goal "Pair programmer", group 2): the three-mode picker, Pair mode hiding every non-Pair
// AI surface while model-free Search stays, its switch effects (pause terminals, stop other AI, keep a running Pair
// answer, Quiet stops it), and Settings › Pair. Fake pi and fake CLI only; no model or network is reached.
import { choose, combobox } from './combobox.ts';
import { cookieHeader, expect, test } from './anvil.ts';
import { api, fake, repo, setCommands } from './goal.ts';
import { showsNoAi } from './ai-free.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'e2e-pair-token-7a3f';
let forgejo: Server;
let base = '';
const texts: Record<string, [string, string]> = {
	'src/retry.ts': ['export function attempts() {\n\treturn 3;\n}\n', 'export function attempts() {\n\treturn 1;\n}\n'],
	'src/fmt.ts': ['export const sum = (a: number, b: number) => a + b;\n', 'export const sum = (a: number, b: number) => a+b;\n']
};
const diff = Object.entries(texts)
	.map(([path, [after, before]]) =>
		[`diff --git a/${path} b/${path}`, 'index 1111111..2222222 100644', `--- a/${path}`, `+++ b/${path}`, '@@ -1,1 +1,1 @@', `-${before.split('\n')[0]}`, `+${after.split('\n')[0]}`].join('\n')
	)
	.join('\n')
	.concat('\n');
const pr = () => {
	const repository = { full_name: 'team/pair', name: 'pair', owner: { login: 'team' } };
	return {
		number: 1,
		html_url: `${base}/team/pair/pulls/1`,
		title: 'Pair fixture',
		body: 'Pair fixture body.',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: new Date(Date.now() - 86_400_000).toISOString(),
		updated_at: new Date(Date.now() - 3_600_000).toISOString(),
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 2,
		deletions: 2,
		merge_base: 'mb',
		base: { ref: 'main', sha: 'mb', repo: repository },
		head: { ref: 'retry', sha: 'head1', repo: repository }
	};
};

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const [path, query = ''] = (req.url ?? '').split('?');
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
		if (path === '/api/v1/repos/team/pair/pulls/1') return json(pr());
		if (path === '/api/v1/repos/team/pair/pulls/1.diff') return res.end(diff);
		const raw = decodeURIComponent(path).match(/^\/api\/v1\/repos\/team\/pair\/raw\/(.+)$/);
		if (raw && texts[raw[1]]) return res.end(texts[raw[1]][new URLSearchParams(query).get('ref') === 'head1' ? 0 : 1]);
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [] });
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

test.afterEach(async ({ page }) => {
	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' })).ok()).toBe(true);
});

const toggle = (page: Page) => page.getByTestId('mode-toggle');
const dock = (page: Page) => page.getByTestId('repo-side-panel');

async function pickMode(page: Page, name: 'Assistant' | 'Pair' | 'Quiet') {
	await toggle(page).click();
	await page.getByRole('menuitem', { name: new RegExp(`^✓?\\s*${name}\\b`) }).click();
}

async function ok(page: Page, method: string, data: object): Promise<Record<string, any>> {
	const res = await api(page, method, data);
	if (!res.ok()) throw new Error(`${method} → ${res.status()}: ${await res.text()}`);
	const text = await res.text();
	return text ? (JSON.parse(text) as Record<string, any>) : {};
}

async function signIn(page: Page) {
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(base);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
}

async function configurePair(page: Page, extra: Record<string, unknown> = {}) {
	await ok(page, 'SettingsService/UpdateSettings', {
		settings: {
			...extra,
			pair: { model: 'local/fast', thinking: 'low', maxSearches: 3, maxFetches: 3 }
		}
	});
}

/** Reads a Connect JSON server stream until `ok` holds, through the 5-byte envelope framing. */
async function watchUntil(
	baseURL: string,
	method: string,
	body: unknown,
	ok: (msg: any) => boolean,
	timeoutMs = 25_000
): Promise<any> {
	const controller = new AbortController();
	const timer = setTimeout(() => controller.abort(), timeoutMs);
	try {
		const payload = new TextEncoder().encode(JSON.stringify(body));
		const envelope = new Uint8Array(5 + payload.length);
		envelope[0] = 0;
		new DataView(envelope.buffer).setUint32(1, payload.length);
		envelope.set(payload, 5);
		const res = await fetch(`${baseURL}/api/anvil.v1.${method}`, {
			method: 'POST',
			headers: { 'content-type': 'application/connect+json', cookie: cookieHeader() },
			body: envelope,
			signal: controller.signal
		});
		if (!res.ok) throw new Error(`${method} stream → ${res.status()}`);
		const reader = res.body!.getReader();
		let buf = new Uint8Array(0);
		for (;;) {
			const { value, done } = await reader.read();
			if (done) break;
			if (value) {
				const next = new Uint8Array(buf.length + value.length);
				next.set(buf);
				next.set(value, buf.length);
				buf = next;
			}
			while (buf.length >= 5) {
				const flags = buf[0];
				const len = new DataView(buf.buffer, buf.byteOffset + 1, 4).getUint32(0);
				if (buf.length < 5 + len) break;
				const msg = JSON.parse(new TextDecoder().decode(buf.slice(5, 5 + len)));
				buf = buf.slice(5 + len);
				if (msg.error) throw new Error(`${method}: ${JSON.stringify(msg)}`);
				if (flags & 2) continue;
				if (ok(msg)) {
					await reader.cancel().catch(() => {});
					return msg;
				}
			}
		}
		throw new Error(`${method} stream ended before the condition`);
	} finally {
		clearTimeout(timer);
	}
}

async function waitTerminalRunning(baseURL: string, id: string, want: boolean) {
	await watchUntil(baseURL, 'TerminalService/WatchTerminals', {}, (m) =>
		(m.sessions ?? []).some((s: any) => s.id === id && (s.running === true) === want)
	);
}

test('the three-mode picker switches, confirms with PreviewMode, and keeps Pair across reloads and windows', async ({
	page,
	browser,
	baseURL
}) => {
	test.setTimeout(90_000);
	await setCommands(page, fake);
	const dir = repo();
	const added = await ok(page, 'LocalService/AddRepo', { path: dir });
	const repoPath = added.path as string;
	let session = '';
	let chatId = '';
	let other: Page | undefined;
	try {
		await page.goto('/overview');
		await expect(toggle(page)).toHaveText('ASSISTANT MODE');
		await expect(toggle(page)).toHaveClass(/text-primary/);

		// With nothing running, Pair switches at once, persists across a reload and reaches another window.
		await pickMode(page, 'Pair');
		await expect(toggle(page)).toHaveText('PAIR MODE');
		other = await browser.newPage({ baseURL });
		await other.goto('/overview');
		await expect(toggle(other)).toHaveText('PAIR MODE');
		await page.reload();
		await expect(toggle(page)).toHaveText('PAIR MODE');

		// The picker lists all three modes.
		await toggle(page).click();
		await expect(page.getByRole('menuitem', { name: /^✓?\s*Assistant\b/ })).toBeVisible();
		await expect(page.getByRole('menuitem', { name: /^✓?\s*Pair\b/ })).toBeVisible();
		await expect(page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ })).toBeVisible();
		await page.getByRole('menuitem', { name: /^✓?\s*Assistant\b/ }).click();
		await expect(toggle(page)).toHaveText('ASSISTANT MODE');
		await expect(toggle(other)).toHaveText('ASSISTANT MODE');

		// With a session and a chat running, Quiet asks first with PreviewMode's pause/stop lists; Cancel keeps Assistant.
		await ok(page, 'SettingsService/UpdateSettings', {
			settings: { modelCalls: { atOnce: 4 }, terminals: { claudeCommand: fake, piCommand: fake } }
		});
		const started = await ok(page, 'TerminalService/StartTerminal', {
			kind: 'claude',
			cwd: repoPath,
			prompt: '',
			cols: 100,
			rows: 30
		});
		session = started.session.id as string;
		await waitTerminalRunning(baseURL, session, true);
		const chat = await ok(page, 'AgentService/OpenChat', { model: 'local/fast' });
		chatId = chat.chatId as string;
		await ok(page, 'AgentService/Send', { chatId, text: 'slow-reply:6000' });
		await watchUntil(baseURL, 'AgentService/WatchChat', { chatId }, (m) => m.running === true);

		await toggle(page).click();
		await page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ }).click();
		const dialog = page.getByRole('dialog', { name: 'Go quiet?' });
		await expect(dialog).toBeVisible();
		const preview = dialog.getByTestId('mode-preview');
		await expect(preview).toContainText('claude in');
		await expect(preview).toContainText('Chat ·');
		await dialog.getByRole('button', { name: 'Cancel' }).click();
		await expect(dialog).toBeHidden();
		await expect(toggle(page)).toHaveText('ASSISTANT MODE');
	} finally {
		await other?.close();
		if (chatId) await api(page, 'AgentService/Stop', { chatId });
		if (session) {
			await api(page, 'TerminalService/CancelSession', { id: session });
			await api(page, 'TerminalService/StopTerminal', { id: session });
		}
		await api(page, 'LocalService/RemoveRepo', { path: repoPath });
	}
});

test('Pair mode hides every non-Pair AI surface while keeping shells and Search', async ({ page }) => {
	test.setTimeout(120_000);
	await signIn(page);
	const dir = repo();
	await setCommands(page, fake);
	const added = await ok(page, 'LocalService/AddRepo', { path: dir });
	const repoPath = added.path as string;
	const made = await ok(page, 'IssueService/CreateIssue', {
		cwd: repoPath,
		type: 'work',
		title: 'Pair hides AI',
		body: 'No non-Pair AI shows.'
	});
	const issueId = made.issue.id as string;
	const lane = await ok(page, 'IssueService/CreateLane', { cwd: repoPath, name: 'Pair lane' });
	const laneId = lane.lane.id as string;
	await ok(page, 'IssueService/SetIssueLane', { id: issueId, laneId });
	// A Claude Code session started in Assistant mode is hidden/paused in Pair; a shell stays.
	const claude = await ok(page, 'TerminalService/StartTerminal', {
		kind: 'claude',
		cwd: repoPath,
		prompt: '',
		cols: 100,
		rows: 30
	});
	const shell = await ok(page, 'TerminalService/StartTerminal', {
		kind: 'shell',
		cwd: repoPath,
		prompt: '',
		cols: 100,
		rows: 30
	});
	try {
		expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_PAIR' })).ok()).toBe(true);
		await page.goto('/pr/team/pair/1');
		await expect(page.getByRole('link', { name: /^Changes\b/ })).toBeVisible();
		await expect(page.getByRole('link', { name: /^(Guide|Review)\b/ })).toHaveCount(0);

		await page.goto(`/local/review?path=${encodeURIComponent(repoPath)}`);
		await expect(page.getByRole('link', { name: /^Commits\b/ })).toBeVisible();
		await expect(page.getByRole('link', { name: /^(Guide|Review)\b/ })).toHaveCount(0);

		await page.goto('/overview');
		await expect(page.getByTestId('briefing-box')).toHaveCount(0);
		await expect(page.getByRole('link', { name: /^Goals\b/ })).toHaveCount(0);

		await page.goto('/queue');
		await expect(page.getByRole('button', { name: /^(Brief|Brief all|Brief again)$/ })).toHaveCount(0);
		await showsNoAi(page, '/queue in Pair mode');

		await page.goto('/work');
		await expect(page.getByRole('button', { name: /^(Start|Stop|Orchestrate|Stop orchestrating)$/ })).toHaveCount(0);
		await showsNoAi(page, '/work in Pair mode');

		await page.goto('/goals');
		await expect(page.getByText('Goals are hidden in Pair mode.')).toBeVisible();
		await page.goto('/local/goal?id=none');
		await expect(page.getByText('Goals are hidden in Pair mode.')).toBeVisible();

		await page.goto(`/local/issue?id=${issueId}`);
		await expect(page.getByRole('heading', { name: 'Pair hides AI' })).toBeVisible();
		await expect(page.getByRole('button', { name: /^(Start with|Set up goal with)/ })).toHaveCount(0);

		await page.goto(`/lane?id=${laneId}`);
		await expect(page.getByRole('tablist', { name: 'Lane sections' })).toBeVisible();
		await expect(page.getByRole('button', { name: /^Set up goal with/ })).toHaveCount(0);
		await expect(page.getByTestId('lane-goal-panel')).toHaveCount(0);

		await showsNoAi(page, '/inbox in Pair mode');
		await showsNoAi(page, '/local/review in Pair mode');

		// Settings omits AI/Briefings/Terminals/Session tools and the Models adapter, and shows Settings › Pair.
		await page.goto('/');
		await expect(page.getByTestId('adapter-models')).toHaveCount(0);
		const sections = page.getByRole('navigation', { name: 'Settings sections' });
		await expect(sections).toContainText('Pair');
		for (const name of ['AI', 'Briefings', 'Terminals', 'Session tools']) await expect(sections).not.toContainText(name);
		await sections.getByRole('link', { name: 'Pair', exact: true }).click();
		await expect(page.getByRole('heading', { name: 'Pair', exact: true })).toBeVisible();
		await expect(page.getByTestId('pair-copy')).toContainText('built-in search needs no search-server setup');
		await expect(combobox(page, 'Pair model')).toBeVisible();
		await expect(page.getByLabel('Max searches per answer')).toBeVisible();
		// A link to a hidden section falls back to the first shown one.
		await page.goto('/?section=ai');
		await expect(page.getByRole('heading', { name: 'Adapters', exact: true })).toBeVisible();

		// The console shows only shells, New session offers Shell only, and the hidden claude session says so.
		await page.goto(`/local/review?path=${encodeURIComponent(repoPath)}`);
		const opener = page.getByRole('button', { name: 'Open the console' });
		await expect(opener.or(dock(page).filter({ visible: true }))).toBeVisible();
		if (await opener.isVisible()) await opener.click();
		await expect(dock(page)).toBeVisible();
		await dock(page).getByRole('button', { name: 'Switch session' }).click();
		await expect(page.getByRole('menuitem', { name: /Shell/ }).first()).toBeVisible();
		await expect(page.getByRole('menuitem', { name: /Claude Code/ })).toHaveCount(0);
		await page.keyboard.press('Escape');
		await dock(page).getByRole('button', { name: 'New session', exact: true }).click();
		const newSession = page.getByRole('form', { name: 'New session' });
		await expect(newSession).toBeVisible();
		await expect(newSession.getByRole('radio')).toHaveCount(1);
		await expect(newSession.getByText('Shell', { exact: true })).toBeVisible();
		await expect(newSession.getByText('Claude Code')).toHaveCount(0);

		await page.goto(`/local/terminal?id=${claude.session.id}`);
		await expect(page.getByText('This session is hidden in Pair mode.')).toBeVisible();
		await page.goto(`/local/terminal?id=${shell.session.id}`);
		await expect(page.getByTestId('terminal')).toBeVisible();
	} finally {
		for (const id of [claude.session.id, shell.session.id]) {
			await api(page, 'TerminalService/CancelSession', { id });
			await api(page, 'TerminalService/StopTerminal', { id });
		}
		await api(page, 'LocalService/RemoveRepo', { path: repoPath });
	}
});

test('model-free Search works in Pair and Quiet modes', async ({ page }) => {
	test.setTimeout(90_000);
	const dir = repo();
	const added = await ok(page, 'LocalService/AddRepo', { path: dir });
	const repoPath = added.path as string;
	const SEARCH = '**/api/anvil.v1.SearchService/Search';
	await page.route(SEARCH, (route) => {
		const query = String((JSON.parse(route.request().postData() ?? '{}') as { query?: string }).query ?? '');
		return route.fulfill({
			json: {
				results: [
					{
						title: `Result for ${query}`,
						url: `https://example.com/${encodeURIComponent(query)}`,
						snippet: 'Search stays model-free.',
						engines: ['ENGINE_BING']
					}
				],
				answered: ['ENGINE_BING'],
				benched: []
			}
		});
	});
	const search = async (modeLabel: string, query: string) => {
		await page.goto('/local');
		await expect(toggle(page)).toHaveText(modeLabel);
		const opener = page.getByRole('button', { name: 'Open the console' });
		if (await opener.isVisible()) await opener.click();
		await expect(dock(page)).toBeVisible();
		if ((await dock(page).getByTestId('search-pane').count()) === 0) {
			await dock(page).getByRole('button', { name: 'Switch session' }).click();
			await page.getByRole('menuitem', { name: /^Search\b/ }).click();
		}
		const pane = dock(page).getByTestId('search-pane');
		await expect(pane).toBeVisible();
		await pane.getByLabel('Search the web').fill(query);
		await pane.getByLabel('Search the web').press('Enter');
		await expect(pane.getByRole('link', { name: `Result for ${query}` })).toBeVisible();
	};
	try {
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_PAIR' });
		await search('PAIR MODE', 'pair search');
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' });
		await search('QUIET MODE', 'quiet search');
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: repoPath });
	}
});

test('Pair mode pauses terminals, stops other AI and keeps a running Pair answer stoppable', async ({
	page,
	baseURL
}) => {
	test.setTimeout(120_000);
	await setCommands(page, fake);
	const dir = repo();
	const added = await ok(page, 'LocalService/AddRepo', { path: dir });
	const repoPath = added.path as string;
	await configurePair(page, { modelCalls: { atOnce: 4 }, terminals: { claudeCommand: fake, piCommand: fake } });
	const started = await ok(page, 'TerminalService/StartTerminal', {
		kind: 'claude',
		cwd: repoPath,
		prompt: '',
		cols: 100,
		rows: 30
	});
	const sessionId = started.session.id as string;
	const chat = await ok(page, 'AgentService/OpenChat', { model: 'local/fast' });
	const chatId = chat.chatId as string;
	try {
		await waitTerminalRunning(baseURL, sessionId, true);
		await ok(page, 'PairService/Ask', {
			path: repoPath,
			text: 'Explain slowly slow-reply:8000',
			attachments: []
		});
		await watchUntil(baseURL, 'PairService/WatchPair', { path: repoPath }, (m) => m.running === true);
		await ok(page, 'AgentService/Send', { chatId, text: 'slow-reply:8000' });
		await watchUntil(baseURL, 'AgentService/WatchChat', { chatId }, (m) => m.running === true);

		await page.goto('/overview');
		await toggle(page).click();
		await page.getByRole('menuitem', { name: /^✓?\s*Pair\b/ }).click();
		const dialog = page.getByRole('dialog', { name: 'Switch to Pair mode?' });
		await expect(dialog).toBeVisible();
		const preview = dialog.getByTestId('mode-preview');
		await expect(preview).toContainText('claude in');
		await expect(preview).toContainText('Chat ·');
		await expect(preview).not.toContainText('Pair ·');
		await dialog.getByRole('button', { name: 'Switch to Pair' }).click();
		await expect(toggle(page)).toHaveText('PAIR MODE');

		const still = await watchUntil(
			baseURL,
			'PairService/WatchPair',
			{ path: repoPath },
			(m) => m.running === true
		);
		expect(still.turns.at(-1).state).toBe('PAIR_TURN_STATE_RUNNING');

		await watchUntil(baseURL, 'AgentService/WatchChat', { chatId }, (m) => m.running !== true);
		await page.goto(`/local/terminal?id=${sessionId}`);
		await expect(page.getByText('This session is hidden in Pair mode.')).toBeVisible();

		// Assistant relaunches the paused agent session.
		await pickMode(page, 'Assistant');
		await expect(toggle(page)).toHaveText('ASSISTANT MODE');
		await waitTerminalRunning(baseURL, sessionId, true);

		// StopPair still ends the kept Pair answer as stopped.
		await ok(page, 'PairService/StopPair', { path: repoPath });
		const stopped = await watchUntil(
			baseURL,
			'PairService/WatchPair',
			{ path: repoPath },
			(m) => m.running !== true && m.turns?.at(-1)?.state === 'PAIR_TURN_STATE_STOPPED'
		);
		expect(stopped.turns.at(-1).state).toBe('PAIR_TURN_STATE_STOPPED');
	} finally {
		await api(page, 'AgentService/Stop', { chatId });
		await api(page, 'TerminalService/CancelSession', { id: sessionId });
		await api(page, 'TerminalService/StopTerminal', { id: sessionId });
		await api(page, 'LocalService/RemoveRepo', { path: repoPath });
	}
});

test('Quiet mode asks before stopping a running Pair answer, stops it visibly, and keeps the conversation', async ({
	page,
	baseURL
}) => {
	test.setTimeout(90_000);
	const dir = repo();
	const added = await ok(page, 'LocalService/AddRepo', { path: dir });
	const repoPath = added.path as string;
	await configurePair(page);
	try {
		await ok(page, 'PairService/Ask', {
			path: repoPath,
			text: 'Explain slowly slow-reply:8000',
			attachments: []
		});
		await watchUntil(baseURL, 'PairService/WatchPair', { path: repoPath }, (m) => m.running === true);

		await page.goto('/overview');
		await toggle(page).click();
		await page.getByRole('menuitem', { name: /^✓?\s*Quiet\b/ }).click();
		const dialog = page.getByRole('dialog', { name: 'Go quiet?' });
		await expect(dialog).toBeVisible();
		await expect(dialog.getByTestId('mode-preview')).toContainText('Pair ·');
		await dialog.getByRole('button', { name: 'Go quiet' }).click();
		await expect(toggle(page)).toHaveText('QUIET MODE');

		const stopped = await watchUntil(
			baseURL,
			'PairService/WatchPair',
			{ path: repoPath },
			(m) => m.running !== true && m.turns?.at(-1)?.state === 'PAIR_TURN_STATE_STOPPED'
		);
		const answer = stopped.turns.at(-1);
		expect(answer.state).toBe('PAIR_TURN_STATE_STOPPED');
		expect(answer.state).not.toBe('PAIR_TURN_STATE_ERROR');
		expect(stopped.error ?? '').toBe('');

		// Assistant keeps the conversation.
		await pickMode(page, 'Assistant');
		await expect(toggle(page)).toHaveText('ASSISTANT MODE');
		const kept = await watchUntil(
			baseURL,
			'PairService/WatchPair',
			{ path: repoPath },
			(m) => Array.isArray(m.turns) && m.turns.length >= 2
		);
		expect(kept.turns.at(-1).state).toBe('PAIR_TURN_STATE_STOPPED');
		expect(kept.turns[0].text).toContain('Explain slowly');
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: repoPath });
	}
});

test('Settings › Pair saves its model, thinking and budgets, survives reload and hides in Quiet', async ({ page }) => {
	test.setTimeout(60_000);
	await page.goto('/?section=pair');
	await expect(page.getByRole('heading', { name: 'Pair', exact: true })).toBeVisible();
	await expect(page.getByTestId('pair-copy')).toContainText('built-in search needs no search-server setup');
	await expect(combobox(page, 'Pair model')).toBeEnabled();
	await choose(page, 'Pair model', /· local\/fast$/);
	await expect(combobox(page, 'Pair thinking')).toBeEnabled();
	await choose(page, 'Pair thinking', 'low');
	await page.getByLabel('Max searches per answer').fill('5');
	await page.getByLabel('Max fetches per answer').fill('0');
	await expect(page.getByTestId('unsaved')).toBeVisible();
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');

	const got = await ok(page, 'SettingsService/GetSettings', {});
	expect(got.settings.pair.model).toBe('local/fast');
	expect(got.settings.pair.thinking).toBe('low');
	expect(got.settings.pair.maxSearches).toBe(5);
	expect(got.settings.pair.maxFetches ?? 0).toBe(0);

	await page.reload();
	await expect(combobox(page, 'Pair model')).toContainText('local/fast');
	await expect(combobox(page, 'Pair thinking')).toHaveText('low');
	await expect(page.getByLabel('Max searches per answer')).toHaveValue('5');
	await expect(page.getByLabel('Max fetches per answer')).toHaveValue('0');
	// Unsaved changes are tracked.
	await page.getByLabel('Max searches per answer').fill('2');
	await expect(page.getByTestId('unsaved')).toBeVisible();

	// Hidden in Quiet, with ?section=pair falling back to the first shown section.
	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_QUIET' })).ok()).toBe(true);
	await page.goto('/?section=pair');
	await expect(toggle(page)).toHaveText('QUIET MODE');
	await expect(page.getByRole('heading', { name: 'Adapters', exact: true })).toBeVisible();
	await expect(page.getByRole('heading', { name: 'Pair', exact: true })).toHaveCount(0);
	await expect(page.getByRole('navigation', { name: 'Settings sections' })).not.toContainText('Pair');
});
