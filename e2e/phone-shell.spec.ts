// The phone's frame, in WebKit, the engine an iPhone uses: its tabs and Back, the AI that runs, and the pages it can't
// draw yet.
import { devices, type Locator, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, test } from './anvil.ts';
import { editorText, typeIn } from './editor.ts';
import { api, fake, PLAN, repo, say, screen, setCommands } from './goal.ts';
import { agents, fits, keyboard, onComputer, start } from './phone.ts';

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

/** Typed into Settings on a computer. */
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
	const question = await thread('A question');
	asksReader(question);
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
	// Settings: a list, whose sections go back to it, and it to More, in this order however often one was opened.
	await page.getByRole('link', { name: /^Settings/ }).click();
	await expect(title(page)).toHaveText('Settings');
	for (const name of ['Diagnostics', 'Features']) {
		await page.getByRole('link', { name, exact: true }).click();
		await expect(title(page)).toHaveText(name);
		await back(page).click();
		await expect(page).toHaveURL('/');
	}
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
	// The later tests count what waits too.
	expect((await api(page, 'InboxService/CloseThread', { threadId: question })).ok()).toBe(true);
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
	await agents(page);
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title: 'Sort the notes', body: 'x' });
	const note = page.getByTestId('no-phone-layout');
	const open = note.getByRole('button', { name: 'Open the desktop version' });

	// The note, with Back to its tab. Nothing of the page is asked of Anvil before its desktop version opens.
	const asked: string[] = [];
	page.on('request', (r) => r.url().includes('OverviewService/') && asked.push(r.url()));
	await page.goto('/overview');
	await expect(note).toContainText('This page has no phone layout yet');
	await expect(back(page)).toHaveAttribute('href', '/more');
	await page.waitForTimeout(1000);
	expect(asked).toEqual([]);

	// Its desktop version, inside the phone's frame: as wide as the app's smallest window, and it scrolls sideways.
	await open.click();
	await expect(note).toHaveCount(0);
	const card = page.getByRole('link', { name: /Sort the notes/ }).first();
	await expect(card).toBeVisible();
	await expect(title(page)).toHaveText('Overview');
	expect(asked).not.toEqual([]);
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

	// A page opened from there shows its phone layout, and Back returns to the note.
	await card.click();
	await expect(page).toHaveURL(`/local/issue?id=${issue.id}`);
	await expect(title(page)).toHaveText('Sort the notes');
	await expect(page.getByTestId('issue-body')).toBeVisible();
	await expect(open).toHaveCount(0);
	await back(page).click();
	await expect(page).toHaveURL('/overview');
	await expect(open).toBeVisible();

	// Nothing under More leads to a broken page.
	for (const url of ['/overview', '/local']) {
		await page.goto(url);
		await expect(open, url).toBeVisible();
	}

	// A computer's window made small keeps the page behind the note: what was typed in it stays, either way.
	await page.setViewportSize(computer);
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	const find = page.getByLabel('Repository folder');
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
	await page.goto('/overview');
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

const inbox = (session: string) => `/inbox?proposal=${encodeURIComponent(session)}`;

/** Types `line` to the session on a computer; its proposal then waits. */
const propose = (page: Page, session: string, line: string) =>
	onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(session)}`);
		await expect(screen(page)).toHaveText(/\S/);
		await say(page, line);
		await expect(screen(page)).toContainText('proposed, waiting');
	});

/** A goal in setup in `dir`; its session. */
async function setUp(page: Page, dir: string, title: string) {
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'x' });
	return (await ok(page, 'GoalService/StartSetup', { issueId: issue.id, kind: 'claude' })).sessionId as string;
}

/** A plan with a diagram, a table and a link, proposed by a goal's session whose facts are accepted here. */
async function plan(page: Page, dir: string) {
	const session = await setUp(page, dir, 'Faster reviews');
	await propose(page, session, 'facts');
	await page.goto(inbox(session));
	await page.getByRole('button', { name: 'Accept all', exact: true }).tap();
	await fits(page, 'facts');
	await page.getByRole('button', { name: 'Change fact 2', exact: true }).tap();
	await fits(page, 'changing a fact');
	await page.getByRole('dialog', { name: 'Fact 2' }).getByRole('button', { name: 'Close' }).tap();
	await page.getByRole('button', { name: 'Accept facts', exact: true }).tap();
	await expect(page.getByTestId('proposal-decided')).toBeVisible();
	const rich = 'See the [diff](https://example.test/diff) as it is.\n\n| Size | A long heading | Another long heading | And one more |\n| --- | --- | --- | --- |\n| Big | Slow | Slow | Slow |\n\n```mermaid\ngraph LR\n  a --> b\n```\n';
	writeFileSync(join(dir, 'rich.md'), PLAN.replace('Virtualise the diff.\n', rich));
	await propose(page, session, `plan ${join(dir, 'rich.md')}`);
	return session;
}

test("targets are 44 px, nothing scrolls sideways and fields don't zoom, at three phone sizes", async ({ page }) => {
	test.setTimeout(300_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const button = (name: string | RegExp) => page.getByRole('button', { name, exact: true });

	const planner = await plan(page, dir);
	await page.goto(inbox(planner));
	const diagram = page.getByTestId('proposal-body').getByRole('group', { name: 'Diagram' });
	await expect(diagram).toBeVisible();
	await fits(page, 'a plan');
	await diagram.tap();
	await expect(page.getByRole('dialog', { name: 'Diagram' })).toBeVisible();
	await fits(page, 'a diagram');
	await page.getByRole('dialog', { name: 'Diagram' }).getByRole('button', { name: 'Close' }).tap();
	await page.getByTestId('proposal-title').scrollIntoViewIfNeeded();
	await page.getByTestId('proposal-body').getByText('Render only the visible rows').first().tap();
	const comment = page.getByRole('dialog', { name: 'Comment on this part' });
	await comment.getByLabel('Comment').fill('Which ones?');
	await fits(page, 'a comment');
	await comment.getByRole('button', { name: 'Save comment' }).tap();
	await button('Approve').tap();
	await expect(page.getByRole('dialog', { name: 'Approve with 1 comment?' })).toBeVisible();
	await fits(page, 'approving with comments');

	const asker = await setUp(page, dir, 'Sort the notes');
	await propose(page, asker, 'interview');
	await page.goto(inbox(asker));
	await expect(page.getByText('Question 1 of 4')).toBeVisible();
	await fits(page, 'a question');
	await button('All answers').tap();
	await fits(page, 'the answers');

	const writer = await start(page, dir, { purpose: 'issue', issueType: 'work', prompt: 'an-issue' });
	await propose(page, writer, 'propose Print the notes');
	await page.goto(inbox(writer));
	await button('Approve').tap();
	await expect(page.getByRole('region', { name: 'Approved issue' })).toBeVisible();
	await fits(page, 'an approved issue');

	// A session that can be tagged, and one more repository for the Inbox's filter.
	const agent = await start(page, dir, { purpose: 'repo' });
	const other = repo();
	await ok(page, 'LocalService/AddRepo', { path: other });
	const { threadId } = await ok(page, 'InboxService/StartThread', { repo: dir, subject: `A subject ${'as long as they get '.repeat(6)}`, body: `A path/${'without-a-break'.repeat(12)}`, tags: [agent] });

	const { issues } = await ok(page, 'IssueService/ListIssues', {});
	const { goals } = await ok(page, 'GoalService/ListGoals', {});
	const pages: Record<string, () => Promise<unknown>> = {
		'/inbox': () => expect(page.getByRole('link', { name: /^Read it: Plan/ })).toBeVisible(),
		[`/inbox?thread=${threadId}`]: () => expect(page.getByRole('group', { name: 'Tag sessions' })).toBeVisible(),
		'/inbox?new': () => expect(page.getByLabel('Subject')).toBeVisible(),
		'/new-issue': () => expect(page.getByLabel('Agent', { exact: true })).toBeVisible(),
		'/issues': () => expect(page.getByTestId('board-card').first()).toBeVisible(),
		[`/local/issue?id=${issues[0].id}`]: () => expect(page.getByTestId('issue-body')).toBeVisible(),
		[`/local/goal?id=${goals[0].id}`]: () => expect(page.getByTestId('goal-waits')).toBeVisible(),
		'/sessions': () => expect(page.locator('a[href^="/local/terminal"]').first()).toBeVisible(),
		'/': () => expect(page.getByRole('link', { name: 'Terminals', exact: true })).toBeVisible(),
		// Last: the sheets below open from it.
		'/more': () => expect(page.getByText('Connected')).toBeVisible()
	};
	for (const [url, ready] of Object.entries(pages)) {
		await page.goto(url);
		await ready();
		await fits(page, url);
	}

	// The sheets that open from a page.
	await button(/Assistant mode/).tap();
	await fits(page, 'the modes');
	await page.getByRole('dialog', { name: 'Mode' }).getByRole('button', { name: /^Quiet/ }).tap();
	await expect(page.getByRole('dialog', { name: 'Go quiet?' })).toBeVisible();
	await fits(page, 'going quiet');
	await page.goto('/inbox');
	await button('New').tap();
	await fits(page, "the +'s menu");
	await page.goto('/inbox');
	await button(/AI running$/).tap();
	await fits(page, 'AI running');

	for (const id of [planner, asker, writer, agent]) await ok(page, 'TerminalService/CancelSession', { id });
	for (const path of [dir, other]) await api(page, 'LocalService/RemoveRepo', { path });
});

test('every Work page fits the phone', async ({ page }) => {
	test.setTimeout(300_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const heavy: string[] = [];
	const watch = async (r: { url(): string; text(): Promise<string> }) => {
		if (!/\.js(\?|$)/.test(r.url())) return;
		const code = await r.text().catch(() => '');
		heavy.push(...['xterm-helper-textarea', 'monaco-editor', 'monaco-workbench'].filter((word) => code.includes(word)));
	};
	const button = (name: string | RegExp) => page.getByRole('button', { name, exact: true });
	const sheet = (name: string) => page.getByRole('dialog', { name, exact: true });

	// What is long: titles, a word with no break, a path, a table.
	const long = `Sort ${'the notes by the day they were written '.repeat(4)}`.trim();
	const word = 'without-a-break'.repeat(12);
	const body = `In \`packages/${word}/state.svelte.ts\` and /Users/${word}.\n\n| Size | A long heading | Another long heading | And one more |\n| --- | --- | --- | --- |\n| Big | ${word} | Slow | Slow |\n\n\`\`\`\n${word}\n\`\`\`\n`;
	const lane = (await ok(page, 'IssueService/CreateLane', { cwd: dir, name: `Finding ${word}` })).lane.id as string;
	await ok(page, 'IssueService/SetLaneGoal', { id: lane, goal: body });
	const issue = async (title: string, type: string) => {
		const id = (await ok(page, 'IssueService/CreateIssue', { cwd: dir, type, title, body })).issue.id as string;
		await ok(page, 'IssueService/SetIssueLane', { id, laneId: lane });
		return id;
	};
	const work = await issue(long, 'work');
	for (const title of [`Fix ${word}`, `Fix ${long}`]) {
		const id = await issue(title, 'bug');
		await ok(page, 'IssueService/SetIssueReady', { id, ready: true });
		await ok(page, 'WorkService/AddWork', { issueId: id, oneShot: true });
	}
	const session = (await ok(page, 'GoalService/StartSetup', { issueId: work, kind: 'claude' })).sessionId as string;
	const goals = (await ok(page, 'GoalService/ListGoals', {})).goals as { id: string; issueId: string }[];
	const goal = goals.find((g) => g.issueId === work)!.id;
	// Its plan, with a diagram and a wide table, waits.
	const planner = await plan(page, dir);
	const planned = ((await ok(page, 'GoalService/ListGoals', {})).goals as { id: string; sessionId: string }[]).find((g) => g.sessionId === planner)!.id;

	page.on('response', watch);
	const issuePage = `/local/issue?id=${work}`;
	const goalPage = `/local/goal?id=${goal}`;
	const pages: Record<string, Locator> = {
		'/issues': page.getByTestId('board-card').first(),
		'/goals': page.getByTestId('goal-row').first(),
		'/work': page.getByTestId('work-item').first(),
		'/new-issue': page.getByRole('textbox', { name: 'The problem' }),
		[issuePage]: page.getByTestId('issue-body'),
		[goalPage]: page.getByTestId('goal-waits'),
		[`${goalPage}&tab=decisions`]: button('Add a correction'),
		[`/local/goal?id=${planned}`]: page.getByRole('link', { name: 'Read it' }),
		[`/lane?id=${lane}`]: page.getByTestId('lane-goal'),
		[`/lane?id=${lane}&tab=issues`]: button('Add an issue'),
		[`/lane?id=${lane}&tab=progress`]: page.getByTestId('lane-section'),
		[`/lane?id=${lane}&tab=activity`]: page.getByTestId('lane-section')
	};
	for (const [url, shows] of Object.entries(pages)) {
		await page.goto(url);
		await expect(shows, url).toBeVisible();
		await fits(page, url);
	}
	await page.goto(`/local/goal?id=${planned}`);
	await page.getByRole('link', { name: 'Read it' }).tap();
	await expect(page.getByTestId('goal-card')).toBeVisible();
	await fits(page, "a goal's plan");
	await page.goto('/issues');
	await button('View and filters').tap();
	await sheet('View and filters').getByLabel('Show as').selectOption({ label: 'Board' });
	await sheet('View and filters').getByRole('button', { name: 'Done' }).tap();
	await expect(page.locator('[data-pager]')).toBeVisible();
	await fits(page, 'the board');

	// Each form, with the keyboard up: its field and its button can be reached above it.
	const above = async (form: string, field: Locator, go: Locator) => {
		await field.focus();
		await keyboard(page, 300);
		// The sheet's slide.
		await page.waitForTimeout(350);
		const line = page.viewportSize()!.height - 300;
		for (const [what, at] of [['field', field], ['button', go]] as const) {
			await at.scrollIntoViewIfNeeded();
			const { y, height } = (await at.boundingBox())!;
			expect.soft(y, `${form}: its ${what} is under the top`).toBeGreaterThanOrEqual(0);
			// A tall text box: its first lines.
			expect.soft(y + Math.min(height, 96), `${form}: its ${what} is above the keyboard`).toBeLessThanOrEqual(line);
		}
		await keyboard(page, 0);
	};
	/** The form in the sheet that `open` leads to. */
	const inSheet = async (url: string, open: Locator[], name: string, field: string, go: string) => {
		await page.goto(url);
		for (const tapped of open) await tapped.tap();
		await above(name, sheet(name).getByLabel(field, { exact: true }), sheet(name).getByRole('button', { name: go, exact: true }));
	};
	await page.goto('/new-issue');
	await above('New issue', page.getByRole('textbox', { name: 'The problem' }), button('Save as written'));
	await page.goto(issuePage);
	await above('a comment', page.getByRole('textbox', { name: 'Write a comment' }), button('Send'));
	await page.goto(`/lane?id=${lane}`);
	await button('Edit').tap();
	await above("a lane's goal", page.getByLabel('Lane goal (markdown)'), button('Save'));
	const issueMenu = button('Issue actions');
	await inSheet(issuePage, [issueMenu, button('Edit title and text')], 'Edit issue', 'Title', 'Save');
	await inSheet(issuePage, [issueMenu, button('Park…')], 'Park issue', 'Reason', 'Park');
	await inSheet(issuePage, [button('Link a pull request')], 'Link a pull request', 'Pull request url', 'Link');
	await inSheet(issuePage, [button(/^Lane/)], 'Lane', 'New lane', 'Add lane');
	await inSheet('/issues', [button(`Repository actions: ${basename(dir)}`).first(), button('New lane')], 'New lane', 'Name', 'Save');
	await inSheet(`${goalPage}&tab=decisions`, [button('Add a correction')], 'Add a correction', 'Correction', 'Add');
	// A goal in setup is ended in its session; once cancelled, on its page.
	await ok(page, 'TerminalService/CancelSession', { id: session });
	await inSheet(goalPage, [button('Goal actions'), button('End goal here…')], 'End goal here', 'Why it ends here', 'End goal');

	expect(heavy, 'no terminal, editor or VS Code code').toEqual([]);
	await ok(page, 'TerminalService/CancelSession', { id: planner });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test("the phone's pages load no VS Code, editor or terminal code", async ({ page }) => {
	test.setTimeout(150_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	await ok(page, 'SettingsService/UpdateSettings', { settings: { pair: { model: 'local/fast', thinking: 'low', maxSearches: 3, maxFetches: 3 } } });
	const planner = await plan(page, dir);
	const { threadId } = await ok(page, 'InboxService/StartThread', { repo: dir, subject: 'Where the notes go', body: 'Hi', tags: [] });
	execFileSync('sh', ['-c', 'git checkout -q -b feature && git commit -q --allow-empty -m notes && git checkout -q main'], { cwd: dir });
	await ok(page, 'LocalService/CreateLocalPr', { path: dir, head: 'feature', base: 'main', title: 'Notes', body: 'Why.' });

	const { issues } = await ok(page, 'IssueService/ListIssues', {});
	const { goals } = await ok(page, 'GoalService/ListGoals', {});

	// Words only that code has: the terminal's, Monaco's, and VS Code's workbench.
	const words = ['xterm-helper-textarea', 'monaco-editor', 'monaco-workbench'];
	const heavy: string[] = [];
	let scripts = 0;
	page.on('response', async (r) => {
		if (!/\.js(\?|$)/.test(r.url())) return;
		scripts++;
		const code = await r.text().catch(() => '');
		for (const word of words) if (code.includes(word)) heavy.push(word);
	});
	// Not the first link: the tab bar's come before the sessions do.
	const session = page.locator('a[href^="/local/terminal"]').first();
	const shows: Record<string, Locator> = {
		'/inbox': page.getByRole('link', { name: /^Read it: Plan/ }),
		[`/inbox?thread=${threadId}`]: page.getByRole('textbox', { name: 'Write a reply' }),
		[inbox(planner)]: page.getByTestId('proposal-body').getByRole('group', { name: 'Diagram' }),
		'/new-issue': page.getByRole('textbox', { name: 'The problem' }),
		'/issues': page.getByTestId('board-card').first(),
		[`/local/issue?id=${issues[0].id}`]: page.getByTestId('issue-body'),
		[`/local/goal?id=${goals[0].id}`]: page.getByTestId('goal-waits'),
		'/queue': page.getByTestId('review-list'),
		[`/local/pr?${new URLSearchParams({ path: dir, n: '1' })}`]: page.getByTestId('description'),
		'/sessions': session,
		[`/sessions?${new URLSearchParams({ pair: dir })}`]: page.getByRole('textbox', { name: 'Ask about your code' }),
		'/sessions?search': page.getByRole('textbox', { name: 'Search the web' }),
		'/more': page.getByText('Connected'),
		'/': page.getByRole('link', { name: 'Terminals', exact: true }),
		'/?section=terminals': page.getByLabel('Claude Code command')
	};
	for (const [url, content] of Object.entries(shows)) {
		await page.goto(url);
		await expect(content).toBeVisible();
		// What a page loads once it shows, too.
		await page.waitForTimeout(1000);
	}
	expect(scripts).toBeGreaterThan(0);
	expect(heavy).toEqual([]);

	// Only a session's own page brings the terminal, and nothing else with it.
	await page.goto('/sessions');
	await session.tap();
	await expect(screen(page)).toHaveText(/\S/);
	await page.waitForTimeout(1000);
	expect(new Set(heavy)).toEqual(new Set(['xterm-helper-textarea']));

	// The same words are found when that code does come: the editor and the console, on a computer.
	await onComputer(page, async () => {
		await page.goto('/new-issue');
		await expect(page.getByTestId('editor').first()).toBeVisible();
		await expect.poll(() => new Set(heavy)).toEqual(new Set(words));
	});
	await ok(page, 'TerminalService/CancelSession', { id: planner });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('Quiet and Pair modes hide what the desktop hides', async ({ page }) => {
	test.setTimeout(150_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const writer = await start(page, dir, { purpose: 'issue', issueType: 'work', prompt: 'an-issue' });
	await propose(page, writer, 'propose Sort the notes');
	const shell = await start(page, dir, { kind: 'shell' });
	await ok(page, 'InboxService/StartThread', { repo: dir, subject: 'Which notes stay in every mode', body: 'Hi', tags: [] });

	// What each page shows of the agents in Assistant mode, and that the page itself is there in every mode.
	const main = page.getByRole('main');
	const session = (id: string) => main.locator(`a[href$="?id=${encodeURIComponent(id)}"]`);
	const button = (name: string | RegExp) => page.getByRole('button', { name, exact: true });
	const agentsOwn: Record<string, { there: Locator; ai: Locator[] }> = {
		'/inbox': { there: page.getByRole('link', { name: /Which notes stay in every mode/ }), ai: [page.getByRole('link', { name: /^Read it/ }), tab(page, 'Inbox').getByText(/waiting/), button(/AI running$/)] },
		[inbox(writer)]: { there: title(page), ai: [button('Approve'), button(/AI running$/)] },
		'/new-issue': { there: button('Save as written'), ai: [button('Write it up'), page.getByLabel('Agent', { exact: true }), page.getByText(/An agent/), button(/AI running$/)] },
		'/issues': { there: page.getByRole('navigation', { name: 'Sections' }), ai: [page.getByRole('link', { name: 'Goals' }), button(/AI running$/)] },
		'/sessions': { there: session(shell), ai: [session(writer), button(/AI running$/)] }
	};
	for (const [mode, shown] of [['MODE_ASSISTANT', true], ['MODE_PAIR', false], ['MODE_QUIET', false]] as const) {
		await ok(page, 'SettingsService/SetMode', { mode });
		for (const [url, { there, ai }] of Object.entries(agentsOwn)) {
			await page.goto(url);
			await expect(there, `${url} in ${mode}`).toBeVisible();
			// As long as what is hidden takes to come.
			if (!shown) await page.waitForTimeout(700);
			for (const what of ai) {
				if (shown) await expect(what.first(), `${what} on ${url} in ${mode}`).toBeVisible();
				else await expect(what, `${what} on ${url} in ${mode}`).toHaveCount(0);
			}
		}
	}
	// The + works without the agents: an issue is saved as written.
	await page.goto('/inbox');
	await button('New').tap();
	await page.getByRole('link', { name: 'New issue' }).tap();
	// The words first: the Inbox has a Repository of its own, which a pick before the page opens would set.
	await page.getByRole('textbox', { name: 'The problem' }).fill('Print the notes');
	await page.getByLabel('Repository', { exact: true }).selectOption({ label: basename(dir) });
	await button('Save as written').tap();
	await expect(page.getByRole('status')).toContainText('Saved: Print the notes');

	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	await ok(page, 'TerminalService/CancelSession', { id: writer });
	await api(page, 'TerminalService/StopAllTerminals', {});
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});
