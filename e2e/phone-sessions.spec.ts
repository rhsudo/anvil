// The phone's Sessions tab, in WebKit, the engine an iPhone uses: what runs, in what order, and starting, stopping and
// clearing sessions from it.
import { devices, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { mkdirSync, renameSync, rmSync } from 'node:fs';
import { basename, join } from 'node:path';
import { expect, test } from './anvil.ts';
import { api, buildApprovedPlan, repo, say, screen, setUpGoal, startGoal } from './goal.ts';
import { agents, fits, ok, onComputer, start, stubPair } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const group = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const sheet = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
const url = (id: string) => `/local/terminal?id=${encodeURIComponent(id)}`;
/** A session's row in the list. */
const row = (page: Page, id: string) => page.getByRole('main').locator(`a[href$="?id=${encodeURIComponent(id)}"]`);
/** The names in one group of the list, in order. */
const names = (page: Page, name: string) => group(page, name).getByRole('link').evaluateAll((rows) => rows.map((r) => r.querySelector('span span')!.textContent));
const menuOf = async (page: Page, name: string) => {
	await button(page, `Menu of ${name}`).tap();
	return sheet(page, name);
};

/** Types `line` to a session in a computer's window of its own; the phone's page stays where it is. */
async function type(page: Page, id: string, line: string, then: string | RegExp) {
	const other = await page.context().newPage();
	await other.setViewportSize({ width: 1280, height: 800 });
	await other.goto(url(id));
	await expect(screen(other)).toHaveText(/\S/);
	await say(other, line);
	await expect(screen(other)).toContainText(then);
	await other.close();
}

// Each test starts as a new Anvil: no session, no repository.
test.afterEach(async ({ page }) => {
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	await page.goto('/sessions');
	const rows = page.getByRole('main').locator('a[href*="/local/terminal?id="]');
	await expect(rows.or(page.getByText('No sessions yet.')).first()).toBeVisible();
	const ids = await rows.evaluateAll((all) => all.map((a) => new URL((a as HTMLAnchorElement).href).searchParams.get('id')!));
	for (const id of ids) for (const end of ['StopTerminal', 'CancelSession']) await api(page, `TerminalService/${end}`, { id });
	for (const id of ids) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id }), row(page, id).count())).toBe(0);
	for (const { path } of (await ok(page, 'LocalService/GetLocal', {})).repos ?? []) await ok(page, 'LocalService/RemoveRepo', { path });
});

test('the list puts sessions that want you first and follows them live', async ({ page }) => {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	await page.goto('/sessions');
	await expect(page.getByText('No sessions yet.')).toBeVisible();
	await fits(page, 'no sessions');

	// What starts and ends elsewhere shows here, in its group: its name, its state, what it is for and where it runs.
	const shell = await start(page, dir, { kind: 'shell' });
	const writer = await start(page, dir, { purpose: 'issue', issueType: 'work', prompt: 'Sort them' });
	const plain = await start(page, dir, { prompt: 'an-ordinary-one' });
	const done = await start(page, dir, { prompt: 'an-ended-one' });
	await expect(row(page, plain)).toHaveText(new RegExp(`an-ordinary-one\\s*running · Claude Code · ${basename(dir)}`));
	await expect(row(page, shell)).toHaveText(new RegExp(`Shell · ${basename(dir)}\\s*running`));
	await expect(row(page, writer)).toContainText(`running · new issue · Claude Code · ${basename(dir)}`);
	await expect(group(page, 'Ended')).toHaveCount(0);
	await ok(page, 'TerminalService/StopTerminal', { id: done });
	await expect(group(page, 'Ended').getByRole('link')).toContainText(/an-ended-one\s*ended/);
	await expect(group(page, 'Running').getByRole('link')).toHaveCount(3);

	// Two want the reader: one proposed an issue, the oldest rang its bell. They come first at once, and go back once seen to.
	await type(page, writer, 'propose Sort the notes', 'proposed, waiting');
	await expect(group(page, 'Wants you').getByRole('link')).toContainText([/wants you · new issue/]);
	await type(page, shell, "echo wait; sleep 2; printf '\\a'", 'wait');
	await expect(group(page, 'Wants you').getByRole('link')).toHaveCount(2);
	await expect(row(page, shell)).toContainText('wants you');
	expect(await names(page, 'Running')).toEqual(['an-ordinary-one']);
	const headings = page.getByRole('main').getByRole('heading', { level: 2 });
	await expect(headings).toHaveText(['Wants you', 'Running', 'Ended', 'Ask']);
	await fits(page, 'the list');
	await ok(page, 'TerminalService/MarkTerminalSeen', { id: shell });
	await expect(group(page, 'Running').getByRole('link')).toHaveCount(2);

	// One that ended doesn't ask any more, though its bell rang.
	await type(page, shell, "echo wait; sleep 2; printf '\\a'", 'wait');
	await expect(row(page, shell)).toContainText('wants you');
	await ok(page, 'TerminalService/StopTerminal', { id: shell });
	await expect(group(page, 'Ended').getByRole('link')).toHaveCount(2);
	await expect(group(page, 'Wants you').getByRole('link')).toHaveCount(1);
});

test('a session is stopped, resumed and dismissed from the list', async ({ page }) => {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const plain = await start(page, dir, { prompt: 'an-ordinary-one' });
	const own = await start(page, dir, { purpose: 'repo' });
	await page.goto('/sessions');
	await expect(row(page, plain)).toContainText('running');

	let menu = await menuOf(page, 'an-ordinary-one');
	await expect(menu.getByRole('button', { name: /Resume|Dismiss/ })).toHaveCount(0);
	await fits(page, "a session's menu");
	await menu.getByRole('button', { name: 'Stop' }).tap();
	await expect(menu).toBeHidden();
	await expect(row(page, plain)).toContainText('ended');
	menu = await menuOf(page, 'an-ordinary-one');
	await expect(menu.getByRole('button', { name: 'Stop' })).toHaveCount(0);
	// While it resumes, it can't be dismissed too.
	let release!: () => void;
	const held = new Promise<void>((r) => (release = r));
	await page.route(/TerminalService\/Resume(Session|Terminal)$/, async (route) => (await held, await route.continue()), { times: 1 });
	await menu.getByRole('button', { name: 'Resume' }).tap();
	await expect(menu.getByRole('button', { name: 'Resume' })).toHaveAttribute('aria-busy', 'true');
	await expect(menu.getByRole('button', { name: /^Dismiss/ })).toBeDisabled();
	release();
	await expect(menu).toBeHidden();
	await expect(row(page, plain)).toContainText('running');

	// The repository's own pauses, to go on later.
	const name = (await row(page, own).locator('span span').first().textContent())!;
	menu = await menuOf(page, name);
	await menu.getByRole('button', { name: 'Pause' }).tap();
	await expect(menu).toBeHidden();
	await expect(row(page, own)).toContainText('paused');
	menu = await menuOf(page, name);
	await menu.getByRole('button', { name: 'Resume' }).tap();
	await expect(menu).toBeHidden();
	await expect(row(page, own)).toContainText('running');

	// Stop all asks first, and leaves those with a purpose.
	const shells = [await start(page, dir, { kind: 'shell' }), await start(page, dir, { kind: 'shell' })];
	await expect(row(page, shells[1])).toBeVisible();
	const tabMenu = sheet(page, 'Sessions');
	const ask = sheet(page, 'Stop all sessions?');
	await button(page, 'Sessions menu').tap();
	await expect(tabMenu.getByRole('button', { name: /^Dismiss ended/ })).toHaveCount(0);
	await fits(page, "the tab's menu");
	await tabMenu.getByRole('button', { name: 'Stop all…' }).tap();
	await expect(ask).toContainText('This ends the 3 sessions you started yourself.');
	for (const kept of ['an issue', 'a goal', 'a review', 'a plan council', 'a repository']) await expect(ask).toContainText(kept);
	await fits(page, 'Stop all');
	await ask.getByRole('button', { name: 'Keep them' }).tap();
	await page.waitForTimeout(700);
	await expect(group(page, 'Ended')).toHaveCount(0);
	await button(page, 'Sessions menu').tap();
	await tabMenu.getByRole('button', { name: 'Stop all…' }).tap();
	await ask.getByRole('button', { name: 'Stop all' }).tap();
	await expect(group(page, 'Ended').getByRole('link')).toHaveCount(3);
	await expect(row(page, own)).toContainText('running');

	// Ended ones go: one, then all, from the tab's menu or beside them.
	await (await menuOf(page, 'an-ordinary-one')).getByRole('button', { name: /^Dismiss/ }).tap();
	await expect(row(page, plain)).toHaveCount(0);
	await button(page, 'Sessions menu').tap();
	await tabMenu.getByRole('button', { name: 'Dismiss ended (2)' }).tap();
	await expect(group(page, 'Ended')).toHaveCount(0);
	const last = await start(page, dir, { kind: 'shell' });
	await ok(page, 'TerminalService/StopTerminal', { id: last });
	await group(page, 'Ended').getByRole('button', { name: 'Dismiss ended (1)' }).tap();
	await expect(row(page, last)).toHaveCount(0);
	await expect(row(page, own)).toBeVisible();

	// What Anvil refuses is said.
	await page.route('**/anvil.v1.TerminalService/PauseSession', (r) => r.fulfill({ status: 412, contentType: 'application/json', body: '{"code":"failed_precondition","message":"It can’t pause now"}' }));
	await (await menuOf(page, name)).getByRole('button', { name: 'Pause' }).tap();
	await expect(page.getByRole('main').getByRole('alert')).toHaveText('It can’t pause now');
});

test('a new session starts with each choice the computer has', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	const other = repo();
	const tree = join(dir, '..', `${basename(dir)}-side`);
	execFileSync('git', ['worktree', 'add', '-q', '-b', 'side', tree], { cwd: dir });
	await agents(page);
	const form = sheet(page, 'New session');
	const press = (name: string) => form.getByRole('button', { name, exact: true }).tap();
	const field = (name: string) => form.getByLabel(name, { exact: true });
	const add = async () => {
		await page.goto('/sessions');
		await button(page, 'New session').tap();
	};
	const where = page.locator('header');
	/** The session's page opened at once, and shows `text`. */
	const opened = async (text: string | RegExp, folder: string) => {
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		await expect(screen(page)).toContainText(text);
		await expect(where).toContainText(basename(folder));
	};
	try {
		// No repository yet: it is added here.
		await add();
		await expect(form.getByRole('button', { name: 'Start' })).toHaveCount(0);
		await field('Repository folder').fill('/nowhere/at/all');
		await press('Add repository');
		await expect(form.getByRole('alert')).toBeVisible();
		await fits(page, 'Add repository');
		// Opened again, it says nothing of what failed before.
		await press('Close');
		await button(page, 'New session').tap();
		await expect(field('Repository folder')).toBeVisible();
		await expect(form.getByRole('alert')).toHaveCount(0);
		await field('Repository folder').fill(dir);
		await press('Add repository');
		await expect(field('Repository')).toHaveValue(/./);
		await expect(form.getByRole('alert')).toHaveCount(0);
		await ok(page, 'LocalService/AddRepo', { path: other });

		// Claude Code in a worktree, with a first prompt.
		await add();
		await field('Repository').selectOption({ label: basename(dir) });
		await field('Worktree').selectOption({ label: 'side' });
		await field('First prompt').fill('sort-the-notes');
		await fits(page, 'New session');
		await press('Start');
		await opened(/argv:.*sort-the-notes/, tree);

		// Another repository: its own folder again. A conversation by its id takes no prompt.
		await add();
		await field('Repository').selectOption({ label: basename(other) });
		await expect(field('Worktree')).toHaveCount(0);
		await press('Resume by id…');
		await expect(field('Resume a conversation')).toHaveAttribute('type', 'url');
		await field('Resume a conversation').fill('conv-42');
		await expect(field('First prompt')).toHaveCount(0);
		await press('Start');
		await opened(/--resume\|conv-42/, other);

		// pi on a model, which Claude Code and a resumed conversation have none of.
		await add();
		await field('Repository').selectOption({ label: basename(dir) });
		await expect(field('pi model')).toHaveCount(0);
		await press('pi');
		await field('pi model').selectOption('local/fast');
		await fits(page, 'New session with pi');
		await press('Start');
		await opened(/--model\|local\/fast\|/, dir);

		// A shell: no prompt, no conversation.
		await add();
		await field('Repository').selectOption({ label: basename(dir) });
		await press('Shell');
		await expect(field('First prompt')).toHaveCount(0);
		await expect(form.getByRole('button', { name: 'Resume by id…' })).toHaveCount(0);
		await press('Start a shell');
		await opened(/\S/, dir);

		// The repository's own: started, opened while it runs, and resumed.
		await add();
		await field('Repository').selectOption({ label: basename(dir) });
		await press('Start with Claude Code');
		await opened(/claude-repo-settings\.json/, dir);
		const own = page.url();
		await add();
		await field('Repository').selectOption({ label: basename(dir) });
		await press('Open the Claude Code session');
		await expect(page).toHaveURL(own);
		await ok(page, 'TerminalService/CancelSession', { id: new URL(own).searchParams.get('id') });
		await add();
		await field('Repository').selectOption({ label: basename(dir) });
		await expect(form.getByRole('region', { name: 'Repository session' })).toContainText(/Claude Code\s*ended/);
		await press('Resume the Claude Code session');
		await expect(page).toHaveURL(own);
		await expect(screen(page)).toContainText('--resume|');

		await add();
		await field('Repository').selectOption({ label: basename(dir) });
		await field("pi session's model").selectOption('local/fast');
		await press('Start with pi');
		await opened(/--model\|local\/fast\|/, dir);
	} finally {
		rmSync(tree, { recursive: true, force: true });
	}
});

test('Quiet and Pair modes hide what the computer hides', async ({ page }) => {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const writer = await start(page, dir, { purpose: 'issue', issueType: 'work', prompt: 'an-issue' });
	const shell = await start(page, dir, { kind: 'shell' });
	const ended = await start(page, dir, { prompt: 'an-ended-one' });
	await ok(page, 'TerminalService/StopTerminal', { id: ended });
	await type(page, writer, 'propose Sort the notes', 'proposed, waiting');
	const form = sheet(page, 'New session');
	const asked = page.getByRole('link', { name: /^Read it/ });

	const asks = group(page, 'Ask');
	const tabMenu = sheet(page, 'Sessions');

	for (const [mode, shown] of [['MODE_ASSISTANT', true], ['MODE_PAIR', false], ['MODE_QUIET', false]] as const) {
		await ok(page, 'SettingsService/SetMode', { mode });
		await page.goto('/inbox');
		// As long as what is hidden takes to come.
		if (shown) await expect(asked).toBeVisible();
		else await page.waitForTimeout(700);
		await expect(asked, mode).toHaveCount(shown ? 1 : 0);

		await page.goto('/sessions');
		await expect(row(page, shell), mode).toBeVisible();
		for (const id of [writer, ended]) await expect(row(page, id), mode).toHaveCount(shown ? 1 : 0);
		for (const name of ['Wants you', 'Ended']) await expect(group(page, name), mode).toHaveCount(shown ? 1 : 0);
		// Pair goes in Quiet alone; web search has no AI and stays.
		const pair = mode === 'MODE_QUIET' ? 0 : 1;
		await expect(asks.getByRole('link', { name: /^Search the web/ }), mode).toBeVisible();
		await expect(asks.getByRole('link', { name: /^Pair/ }), mode).toHaveCount(pair);
		await button(page, 'Sessions menu').tap();
		await expect(tabMenu.getByRole('button', { name: 'Search the web' }), mode).toBeVisible();
		await expect(tabMenu.getByRole('button', { name: 'Pair' }), mode).toHaveCount(pair);
		await tabMenu.getByRole('button', { name: 'Close' }).tap();
		await button(page, 'New session').tap();
		await expect(form.getByLabel('Repository', { exact: true })).toBeVisible();
		await expect(form.getByRole('button', { name: shown ? 'Start' : 'Start a shell', exact: true })).toBeVisible();
		for (const what of [form.getByRole('group', { name: 'Run' }), form.getByLabel('First prompt'), form.getByRole('button', { name: 'Resume by id…' }), form.getByRole('region', { name: 'Repository session' })])
			await expect(what, mode).toHaveCount(shown ? 1 : 0);
	}

	// Its page, opened by its address, says why it is empty.
	await page.goto('/sessions?pair');
	await expect(page.getByText('Pair is hidden in Quiet mode.')).toBeVisible();
	await page.goto('/sessions');
	await button(page, 'New session').tap();

	// A shell starts in Quiet mode, and the agents' sessions are back with Assistant mode.
	await form.getByRole('button', { name: 'Start a shell' }).tap();
	await expect(page).toHaveURL(/\/local\/terminal\?id=/);
	await expect(screen(page)).toHaveText(/\S/);
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	await page.goto('/sessions');
	await expect(row(page, writer)).toContainText('Sort the notes');
	await expect(row(page, ended)).toBeVisible();
});

test('every sessions screen fits three phone sizes', async ({ page }) => {
	test.setTimeout(300_000);
	// Names and paths that don't break and are far wider than a phone.
	const long = 'a-name-nobody-would-choose-but-somebody-has-'.repeat(3);
	const first = repo();
	const dir = join(first, '..', 'a-folder-with-a-long-name-of-its-own'.repeat(2), `${long}repository`);
	mkdirSync(join(dir, '..'));
	renameSync(first, dir);
	const { path } = await ok(page, 'LocalService/AddRepo', { path: dir });
	await ok(page, 'LocalService/AddRepo', { path: repo() });
	await agents(page);
	const tap = (scope: Page | ReturnType<typeof sheet>, name: string | RegExp) => scope.getByRole('button', { name, exact: true }).tap();
	const session = sheet(page, 'Session');
	const show = async (id: string) => {
		await page.goto(url(id));
		await expect(screen(page)).toHaveText(/\S/);
	};

	// The list, with each group, and what opens over it.
	const plain = await start(page, dir, { prompt: long });
	const own = await start(page, dir, { purpose: 'repo' });
	const ended = await start(page, dir, { prompt: `${long}ended` });
	await ok(page, 'TerminalService/StopTerminal', { id: ended });
	const writer = await start(page, dir, { purpose: 'issue', issueType: 'work', prompt: 'an-issue' });
	await type(page, writer, `propose ${long}`, 'proposed, waiting');
	await page.goto('/sessions');
	for (const name of ['Wants you', 'Running', 'Ended', 'Ask']) await expect(group(page, name)).toBeVisible();
	await fits(page, 'the list');
	await row(page, plain).locator('xpath=ancestor::div[2]').getByRole('button').tap();
	await fits(page, "a session's menu in the list");
	await page.locator('dialog[open]').getByRole('button', { name: 'Close' }).tap();
	await tap(page, 'Sessions menu');
	await fits(page, "the tab's menu");
	await tap(sheet(page, 'Sessions'), 'Stop all…');
	await fits(page, 'Stop all');
	await tap(sheet(page, 'Stop all sessions?'), 'Keep them');
	await tap(page, 'New session');
	const form = sheet(page, 'New session');
	await form.getByLabel('Repository', { exact: true }).selectOption({ label: basename(dir) });
	await tap(form, 'Resume by id…');
	for (const kind of ['Claude Code', 'pi', 'Shell']) {
		await tap(form, kind);
		await fits(page, `New session with ${kind}`);
	}

	// A session: running, its menu and text, what it proposed, and ended.
	await show(plain);
	await fits(page, 'a session');
	await tap(page, 'Session menu');
	await fits(page, 'its menu');
	await tap(session, 'Select text');
	await expect(page.getByTestId('terminal-text')).toBeVisible();
	await fits(page, 'its text');
	await show(own);
	await tap(page, 'Session menu');
	await fits(page, "the repository's session's menu");
	await show(writer);
	await page.getByRole('link', { name: 'It waits for your answer' }).tap();
	await expect(button(page, 'Approve')).toBeVisible();
	await fits(page, 'the issue it proposed');
	await tap(page, 'Approve');
	await expect(group(page, 'Approved issue')).toBeVisible();
	await show(writer);
	await expect(group(page, 'Approved issue')).toBeVisible();
	await fits(page, 'the approved issue');
	await page.goto(url(ended));
	await expect(page.getByTestId('last-screen')).toBeVisible();
	await fits(page, 'an ended session');

	// A goal's group: its steps, and Cancel's question.
	const sessions: string[] = [];
	const builder = await onComputer(page, async () => {
		await setUpGoal(page, repo(), sessions);
		await startGoal(page, sessions);
		return buildApprovedPlan(page, 1, ['1'], [`- [ ] ${long} — verify: \`cat ${long}\``, '- [ ] Look at it — verify: evidence']);
	});
	await show(builder);
	await button(page, /^Steps 0\/2/).tap();
	await tap(page, 'Tick with a reason…');
	await fits(page, 'the steps');
	await tap(sheet(page, 'Steps'), 'Close');
	await tap(page, 'Session menu');
	await fits(page, "a goal's session's menu");
	await tap(session, 'Cancel group 1');
	await expect(sheet(page, 'Cancel group 1?')).toBeVisible();
	await fits(page, "Cancel's question");

	// Pair: picking a repository, a new conversation, its menu, an answer with its steps open, and one being written.
	await ok(page, 'SettingsService/UpdateSettings', { settings: { pair: { model: 'local/fast', thinking: 'low', maxSearches: 3, maxFetches: 3 } } });
	await page.goto('/sessions?pair');
	const pair = page.getByTestId('pair-pane');
	await expect(page.getByRole('heading', { name: 'Ask about which repository?' })).toBeVisible();
	await fits(page, "Pair's repositories");
	await page.goto(`/sessions?pair=${encodeURIComponent(path)}`);
	await expect(pair).toContainText('Ask pi anything');
	await fits(page, 'Pair');
	await tap(page, 'Pair menu');
	await fits(page, "Pair's menu");
	await tap(sheet(page, 'Pair'), 'Close');
	const ask = async (text: string) => {
		await page.getByRole('textbox', { name: 'Ask about your code' }).fill(text);
		await tap(page, 'Send');
	};
	await ask(`${long} replay-tool`);
	await expect(pair.getByTestId('answer').locator('strong')).toHaveText('42', { timeout: 20_000 });
	await pair.getByTestId('tool').first().locator('summary').tap();
	await fits(page, 'an answer');
	await ask('slow-reply:20000');
	await expect(pair.getByRole('button', { name: 'Stop', exact: true })).toBeVisible({ timeout: 15_000 });
	await fits(page, 'an answer being written');
	await tap(page, 'Stop');
	await expect(pair.getByText('Answer stopped.')).toBeVisible({ timeout: 15_000 });
	const link = `https://example.com/${long}`;
	const turns = [{ id: 'a', role: 'PAIR_ROLE_PAIR', text: 'So.', state: 'PAIR_TURN_STATE_DONE', sources: [{ url: link, title: long }] }];
	await stubPair(page, () => turns);
	await page.reload();
	await pair.getByText('Sources (1)').tap();
	await fits(page, "an answer's sources");

	// Web search: links, and an error.
	await page.route('**/anvil.v1.SearchService/Search', (r) =>
		(r.request().postDataJSON() as { query: string }).query === 'broken'
			? r.fulfill({ status: 500, json: { code: 'internal', message: long } })
			: r.fulfill({ json: { results: [{ title: long, url: link, snippet: long, engines: ['ENGINE_BING'] }], answered: ['ENGINE_BING'], benched: [{ engine: 'ENGINE_RIGHTDAO', reason: 'BENCH_REASON_CAPTCHA', retrySeconds: 30 }] } })
	);
	await page.goto('/sessions?search');
	const words = page.getByRole('textbox', { name: 'Search the web' });
	await expect(words).toBeVisible();
	await fits(page, 'web search');
	await words.fill(long);
	await tap(page, 'Send');
	await expect(page.getByTestId('search-result')).toBeVisible();
	await fits(page, 'what it found');
	await words.fill('broken');
	await tap(page, 'Send');
	await expect(page.getByTestId('turn').last().getByRole('alert')).toBeVisible();
	await fits(page, 'a search that failed');
});
