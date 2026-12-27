// The phone's frame, in WebKit, the engine an iPhone uses: its tabs and Back, the AI that runs, and the pages it can't
// draw yet.
import { devices, type Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, test } from './anvil.ts';
import { editorText, typeIn } from './editor.ts';
import { api, fake, repo, setCommands } from './goal.ts';

test.use({ ...devices['iPhone 15'] });

// A Forgejo with one pull request, for the guide, the AI review and the briefing. What pi is given says `slow-reply`, so
// the fake pi never finishes before it is stopped.
const TOKEN = 'e2e-phone-token-2b9e';
const SLOW = 'slow-reply:20000';
let forgejo: Server;
let base = '';
const diff = `diff --git a/a.ts b/a.ts\nindex 1111111..2222222 100644\n--- a/a.ts\n+++ b/a.ts\n@@ -1 +1 @@\n-1\n+${SLOW}\n`;
const pr = () => {
	const repository = { full_name: 'team/phone', name: 'phone', owner: { login: 'team' } };
	const at = new Date(Date.now() - 3_600_000).toISOString();
	return {
		number: 1,
		html_url: `${base}/team/phone/pulls/1`,
		title: `Retry uploads ${SLOW}`,
		body: 'Uploads retry.',
		user: { login: 'ana' },
		state: 'open',
		merged: false,
		draft: false,
		mergeable: true,
		created_at: at,
		updated_at: at,
		labels: [],
		requested_reviewers: [{ login: 'me' }],
		comments: 0,
		review_comments: 0,
		additions: 1,
		deletions: 1,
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
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (req.headers.authorization !== `token ${TOKEN}`) {
			res.statusCode = 401;
			return json({ message: 'user does not exist' });
		}
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') {
			const hits = query.includes('review_requested=true') ? [{ number: 1, updated_at: pr().updated_at, repository: { full_name: 'team/phone' } }] : [];
			return json(hits, hits.length);
		}
		if (path === '/api/v1/repos/team/phone/pulls/1') return json(pr());
		if (path === '/api/v1/repos/team/phone/pulls/1.diff') return res.end(diff);
		if (/\/(reviews|comments)$/.test(path)) return json([], 0);
		if (path.endsWith('/status')) return json({ statuses: [] });
		if (path.includes('/git/commits/')) return json({ author: { login: 'x' }, committer: { login: 'x' }, commit: {} });
		res.statusCode = 404;
		json({ message: 'not found' });
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

/** Calls Anvil; its answer. */
async function ok(page: Page, method: string, data: object) {
	const r = await api(page, method, data);
	expect(r.ok(), `${method}: ${await r.text()}`).toBe(true);
	return (await r.json()) as Record<string, any>;
}

const tabs = (page: Page) => page.getByRole('navigation', { name: 'Main' });
const tab = (page: Page, name: string) => tabs(page).getByRole('link', { name: new RegExp(`^${name}`) });
const title = (page: Page) => page.locator('header').getByRole('heading', { level: 1 });
const back = (page: Page) => page.getByRole('link', { name: 'Back', exact: true });

/** Settings as a computer has them: a phone has no page for them yet. */
async function useFakeAgents(page: Page) {
	const phone = page.viewportSize()!;
	await page.setViewportSize({ width: 1280, height: 720 });
	await setCommands(page, fake);
	await page.setViewportSize(phone);
}

/** The thread's one message is Anvil's own, which waits for the reader (as `Inbox::notice` stores one: no RPC does). */
function asksReader(thread: string) {
	const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
	try {
		db.prepare("UPDATE inbox_messages SET author = 'anvil', author_name = 'Anvil', sender = 'Anvil' WHERE thread_id = ?").run(thread);
		db.prepare("UPDATE inbox_threads SET settles = 'branch', settles_on = 'o/r:notice' WHERE id = ?").run(thread);
	} finally {
		db.close();
	}
}

test("five tabs, the inbox's live count, and Back", async ({ page, browser, baseURL }) => {
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	await useFakeAgents(page);

	await page.goto('/inbox');
	await expect(tabs(page).getByRole('link')).toHaveText(['Inbox', 'Work', 'Review', 'Sessions', 'More']);
	await expect(tab(page, 'Inbox')).toHaveAttribute('aria-current', 'page');
	await expect(back(page)).toHaveCount(0);
	// None of the desktop's bars.
	await expect(page.getByRole('navigation', { name: 'Anvil' })).toHaveCount(0);
	await expect(page.getByRole('tablist', { name: 'Open tabs' })).toHaveCount(0);
	await expect(page.getByTestId('mode-toggle')).toHaveCount(0);

	// The count follows the server while the page stays open.
	const session = async (prompt: string, kind = 'claude') =>
		((await (await api(page, 'TerminalService/StartTerminal', { kind, cwd: dir, prompt, purpose: '' })).json()) as { session: { id: string } }).session.id;
	const asks = await session('needs-an-answer');
	const shell = await session('', 'shell');
	const thread = async (subject: string) => ((await (await api(page, 'InboxService/StartThread', { repo: dir, subject, body: 'Which one?', tags: [] })).json()) as { threadId: string }).threadId;
	asksReader(await thread('A question'));
	await expect(tab(page, 'Inbox')).toHaveText('Inbox');
	// Any write publishes the inbox again.
	await thread('Another');
	await expect(tab(page, 'Inbox')).toHaveText(/1 waiting/);

	// Every tab opens its own page; Work has its sections.
	const sections = page.getByRole('navigation', { name: 'Sections' });
	for (const [name, url] of [['Work', '/issues'], ['Review', '/queue'], ['Sessions', '/sessions'], ['More', '/more']]) {
		await tab(page, name).click();
		await expect(page).toHaveURL(url);
		await expect(title(page)).toHaveText(name);
		await expect(tab(page, name)).toHaveAttribute('aria-current', 'page');
		await expect(back(page)).toHaveCount(0);
		await expect(sections).toHaveCount(name === 'Work' ? 1 : 0);
	}
	await tab(page, 'Work').click();
	for (const [name, url] of [['Goals', '/goals'], ['Queue', '/work'], ['Issues', '/issues']]) {
		await sections.getByRole('link', { name }).click();
		await expect(page).toHaveURL(url);
		await expect(title(page)).toHaveText('Work');
		await expect(sections.getByRole('link', { name })).toHaveAttribute('aria-current', 'page');
	}

	// A page opened from a tab: Back instead of the tabs, and it goes where you came from.
	await tab(page, 'Sessions').click();
	await expect(page.getByRole('link', { name: /Shell/ })).toContainText('running');
	await page.getByRole('link', { name: /needs-an-answer/ }).click();
	await expect(page).toHaveURL(`/local/terminal?id=${asks}`);
	await expect(tabs(page)).toHaveCount(0);
	await back(page).click();
	await expect(page).toHaveURL('/sessions');
	await expect(tabs(page)).toBeVisible();

	// Opened by a link from outside, it goes to its tab's own page.
	const fresh = await browser.newContext({ ...devices['iPhone 15'], baseURL });
	const other = await fresh.newPage();
	await other.goto(`/local/terminal?id=${shell}`);
	await back(other).click();
	await expect(other).toHaveURL('/sessions');
	await fresh.close();

	// More: the pages without a tab, the mode, and whether the Mac answers.
	await tab(page, 'More').click();
	await expect(page.getByText('Connected')).toBeVisible();
	await page.getByRole('link', { name: /^Overview/ }).click();
	await expect(title(page)).toHaveText('Overview');
	await back(page).click();
	await expect(page).toHaveURL('/more');
	await page.getByRole('button', { name: /Assistant mode/ }).click();
	await page.getByRole('dialog', { name: 'Mode' }).getByRole('button', { name: /^Quiet/ }).click();
	const ask = page.getByRole('dialog', { name: 'Go quiet?' });
	await expect(ask.getByTestId('mode-preview')).toContainText('needs-an-answer');
	await ask.getByRole('button', { name: 'Go quiet' }).click();
	await expect(page.getByRole('button', { name: /Quiet mode/ })).toBeVisible();
	// Quiet mode shows no goals and no agent sessions, as on the desktop.
	await tab(page, 'Sessions').click();
	await expect(page.getByRole('link', { name: /Shell/ })).toBeVisible();
	await expect(page.getByRole('link', { name: /needs-an-answer/ })).toHaveCount(0);
	await tab(page, 'Work').click();
	await expect(sections.getByRole('link')).toHaveText(['Issues', 'Queue']);
	expect((await api(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' })).ok()).toBe(true);
	await api(page, 'TerminalService/StopAllTerminals', {});
});

test('the top bar counts running AI on every page, and Stop stops each kind', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	const model = { model: 'local/fast', thinking: 'low' };
	const { path } = await ok(page, 'LocalService/AddRepo', { path: dir });
	await ok(page, 'SettingsService/UpdateSettings', {
		settings: { forgejoBaseUrl: base, ai: model, briefings: model, pair: { ...model, maxSearches: 0, maxFetches: 0 }, modelCalls: { atOnce: 8 }, terminals: { claudeCommand: fake, piCommand: fake } }
	});
	await ok(page, 'AuthService/SetToken', { token: TOKEN });
	await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: `Fix the parser ${SLOW}`, body: 'x' });

	await page.goto('/queue');
	const count = page.getByRole('button', { name: /AI running$/ });
	await expect(tabs(page)).toBeVisible();
	await page.waitForTimeout(1000);
	await expect(count, 'nothing runs').toHaveCount(0);

	const prRef = { owner: 'team', repo: 'phone', index: 1 };
	const ordinary = (await ok(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: 'an-ordinary-one', purpose: '' })).session.id as string;
	const purpose = (await ok(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: '', purpose: 'repo' })).session.id as string;
	await ok(page, 'TerminalService/StartTerminal', { kind: 'shell', cwd: dir, prompt: '', purpose: '' });
	const { chatId } = await ok(page, 'AgentService/OpenChat', model);
	await ok(page, 'AgentService/Send', { chatId, text: SLOW });
	await ok(page, 'GuideService/Generate', { pr: prRef, options: { style: 'concise', ...model } });
	await ok(page, 'AiReviewService/StartAiReview', { pr: prRef, options: { ...model, prompt: 'standard' } });
	await ok(page, 'QueueService/Brief', { url: pr().html_url });
	await ok(page, 'QueueService/BriefOverview', { window: 'BRIEFING_WINDOW_DAY' });
	await ok(page, 'PairService/Ask', { path, text: `Explain it ${SLOW}`, attachments: [] });

	// Two sessions (a shell is no AI) and six model runs, on a tab's page and on one opened from it.
	await expect(count).toHaveText('8', { timeout: 30_000 });
	for (const url of ['/inbox', '/issues', '/goals', '/work', '/sessions', '/more', '/overview', '/', `/local/terminal?id=${ordinary}`]) {
		await page.goto(url);
		await expect(count, url).toHaveText('8');
	}

	await count.click();
	const sheet = page.getByRole('dialog', { name: 'AI running' });
	const stop = (name: string | RegExp) => sheet.getByRole('button', { name });
	await expect(sheet.getByText(/^\d+[sm]$/), 'how long each session has run').toHaveCount(2);

	// A Stop Anvil refuses says so, and the run stays.
	await page.route('**/anvil.v1.AgentService/Stop', (route) => route.fulfill({ status: 503, json: { code: 'unavailable', message: 'try again' } }));
	await stop(/^Stop Chat · /).click();
	await expect(sheet.getByRole('alert')).toContainText("wasn't stopped: try again");
	await expect(stop(/^Stop Chat · /)).toBeEnabled();
	await page.unroute('**/anvil.v1.AgentService/Stop');

	// Each leaves the list once Anvil's server says it is over, and none of the others with it.
	const kinds = [/^Stop Chat · /, /^Stop Guide · /, /^Stop Review · /, 'Stop Briefing', "Stop The Overview's briefing", /^Stop Pair · /, /^Stop an-ordinary-one/];
	let left = 8;
	for (const name of kinds) {
		await stop(name).click();
		await expect(stop(name)).toHaveCount(0, { timeout: 15_000 });
		await expect(sheet.getByRole('button', { name: /^Stop / })).toHaveCount(--left);
	}
	await stop(/^Stop /).click();
	await expect(sheet).toContainText('Nothing is running.', { timeout: 15_000 });
	await sheet.getByRole('button', { name: 'Close' }).click();
	await expect(count).toHaveCount(0);
	// A session with a purpose pauses, to go on later; an ordinary one ends.
	await page.goto('/sessions');
	const row = (id: string) => page.locator(`a[href$="?id=${id}"]`);
	await expect(row(purpose)).toContainText('paused');
	await expect(row(ordinary)).toContainText('ended');
	await api(page, 'TerminalService/StopAllTerminals', {});
});

test('a page without a phone layout says so and opens its desktop version; VS Code only says so', async ({ page }) => {
	const phone = page.viewportSize()!;
	const computer = { width: 1280, height: 720 };
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	const issue = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Sort the notes', body: 'x' })).issue as { id: string };
	const note = page.getByTestId('no-phone-layout');
	const open = note.getByRole('button', { name: 'Open the desktop version' });

	// A tab's own page: the note, with the tabs. Nothing of the page is asked of Anvil before its desktop version opens.
	const asked: string[] = [];
	page.on('request', (r) => r.url().includes('IssueService/') && asked.push(r.url()));
	await page.goto('/issues');
	await expect(note).toContainText('This page has no phone layout yet');
	await expect(tabs(page)).toBeVisible();
	await page.waitForTimeout(1000);
	expect(asked).toEqual([]);

	// Its desktop version, inside the phone's frame: as wide as the app's smallest window, and it scrolls sideways.
	await open.click();
	await expect(note).toHaveCount(0);
	const card = page.getByRole('link', { name: 'Sort the notes' }).first();
	await expect(card).toBeVisible();
	await expect(title(page)).toHaveText('Work');
	await expect(tabs(page)).toHaveCount(0);
	const scrolled = await card.evaluate((e) => {
		for (let box = e.parentElement; box; box = box.parentElement) {
			if (box.scrollWidth < 980 || box.clientWidth > innerWidth || getComputedStyle(box).overflowX !== 'auto') continue;
			box.scrollLeft = 300;
			return box.scrollLeft;
		}
	});
	expect(scrolled).toBe(300);
	expect(await page.evaluate(() => document.documentElement.scrollWidth), 'the window itself never scrolls').toBe(phone.width);
	// The reader may zoom it: nothing holds the page's scale.
	expect(await page.locator('meta[name=viewport]').getAttribute('content')).not.toMatch(/maximum-scale|user-scalable/);

	// Back: the note again, with the tabs.
	await back(page).click();
	await expect(open).toBeVisible();
	await expect(page).toHaveURL('/issues');
	await expect(tabs(page)).toBeVisible();

	// A page opened from there is left by Back, and leaving a desktop version returns to the phone's layout.
	await open.click();
	await card.click();
	await expect(page).toHaveURL(new RegExp(`/local/issue\\?id=${issue.id}`));
	await expect(title(page)).toHaveText('Issue');
	await open.click();
	await expect(page.getByText('Sort the notes').first()).toBeVisible();
	await back(page).click();
	await expect(page).toHaveURL('/issues');
	await expect(open).toBeVisible();

	// No tab, and nothing under More, leads to a broken page.
	for (const url of ['/goals', '/work', '/queue', '/overview', '/local', '/', `/local/review?path=${encodeURIComponent(dir)}`, '/pr/team/phone/1']) {
		await page.goto(url);
		await expect(open, url).toBeVisible();
	}

	// A computer's window made small keeps the page behind the note: what was typed in it stays, either way.
	await page.setViewportSize(computer);
	await page.goto('/issues');
	const find = page.getByRole('searchbox').or(page.getByPlaceholder(/find|search/i)).first();
	await find.fill('notes to sort');
	await page.setViewportSize(phone);
	await expect(open).toBeVisible();
	await expect(find).toBeHidden();
	await page.setViewportSize(computer);
	await expect(find).toHaveValue('notes to sort');
	await page.setViewportSize(phone);
	await open.click();
	await expect(find).toHaveValue('notes to sort');

	// VS Code only says so.
	await page.goto(`/workbench?path=${encodeURIComponent(dir)}`);
	await expect(page.getByTestId('open-on-computer')).toContainText('Open VS Code on a computer');
	await expect(page.getByRole('button')).toHaveCount(0);
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('the frame downloads no terminal on a phone, and Sessions and More show in a computer-sized window too', async ({ page }) => {
	const dir = repo();
	await ok(page, 'TerminalService/StartTerminal', { kind: 'shell', cwd: dir, prompt: '', purpose: '' });
	// A class name only the terminal's own code has.
	const terminals: string[] = [];
	page.on('response', async (r) => {
		if (/\.js(\?|$)/.test(r.url()) && (await r.text().catch(() => '')).includes('xterm-helper-textarea')) terminals.push(r.url());
	});
	const shows = { '/sessions': page.getByRole('main').getByRole('link', { name: /^Shell · .*running/ }).first(), '/more': page.getByRole('main').getByText('Where everything stands') };
	for (const [url, content] of Object.entries(shows)) {
		await page.goto(url);
		await expect(content).toBeVisible();
	}
	await page.goto('/issues');
	await expect(page.getByTestId('no-phone-layout')).toBeVisible();
	await page.waitForTimeout(1000);
	expect(terminals).toEqual([]);

	// The same window at a computer's size loads the console, and neither page sends it elsewhere.
	await page.setViewportSize({ width: 1280, height: 720 });
	await expect.poll(() => terminals.length).toBeGreaterThan(0);
	for (const [url, content] of Object.entries(shows)) {
		await page.goto(url);
		await expect(content).toBeVisible();
		await page.waitForTimeout(1000);
		await expect(page).toHaveURL(url);
	}
	await api(page, 'TerminalService/StopAllTerminals', {});
});

test("the window's size picks the layout, and a change keeps the page and the typed text", async ({ page }) => {
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	const started = await api(page, 'InboxService/StartThread', { repo: dir, subject: 'Where the notes go', body: 'Hi', tags: [] });
	const url = `/inbox?thread=${((await started.json()) as { threadId: string }).threadId}`;
	const upright = page.viewportSize()!;
	const sizes = [upright, { width: upright.height, height: upright.width }, { width: 1280, height: 720 }, upright];
	const desktop = ({ width }: { width: number }) => width === 1280;
	const back = page.getByRole('link', { name: 'Back', exact: true });
	const box = page.getByRole('textbox', { name: 'Write a reply' });

	await page.goto(url);
	let text = 'Half a reply';
	await box.fill(text);
	for (const size of sizes) {
		await page.setViewportSize(size);
		await expect(back).toHaveCount(desktop(size) ? 0 : 1);
		await expect(page.getByTestId('mode-toggle')).toHaveCount(desktop(size) ? 1 : 0);
		await expect(page).toHaveURL(url);
		if (desktop(size)) {
			await expect.poll(() => editorText(page, 'Message')).toBe(text);
			// What is typed there comes back to the phone.
			text = 'Half a reply, and more';
			await typeIn(page, page, 'Message', text);
		} else await expect(box).toHaveValue(text);
	}

	// A page of the phone's own keeps its address too.
	await page.goto('/sessions');
	for (const size of sizes) {
		await page.setViewportSize(size);
		await expect(page.getByTestId('mode-toggle')).toHaveCount(desktop(size) ? 1 : 0);
		await expect(page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: 'Sessions' })).toHaveCount(desktop(size) ? 0 : 1);
		await expect(page).toHaveURL('/sessions');
	}
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});
