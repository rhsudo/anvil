// A session on a phone, in WebKit, the engine an iPhone uses, and on a computer's window beside it, in Chromium: read,
// typed in and controlled from both. Playwright has no phone keyboard: the text box is driven as one would, and the
// keyboard's cover over the page is pretended.
import { chromium, devices, type Page } from '@playwright/test';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, restart, test } from './anvil.ts';
import { api, buildApprovedPlan, repo, screen, setUpGoal, startGoal } from './goal.ts';
import { agents, back, fits, ok, onComputer, start } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const url = (id: string) => `/local/terminal?id=${encodeURIComponent(id)}`;
const box = (page: Page) => page.getByRole('textbox', { name: 'Type in the terminal' });
const key = (page: Page, name: string) => page.getByRole('group', { name: 'Keys' }).getByRole('button', { name, exact: true });
const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const tapTerminal = (page: Page) => button(page, 'Open the keyboard').tap();
const menu = async (page: Page) => {
	await button(page, 'Session menu').tap();
	return page.getByRole('dialog', { name: 'Session' });
};

/** What the page's terminal sends its program, joined. Call it before the page opens the session. */
function typedBy(page: Page) {
	const sent: string[] = [];
	page.on('websocket', (ws) => ws.url().includes('/terminal/') && ws.on('framesent', ({ payload }) => void (typeof payload !== 'string' && sent.push(payload.toString()))));
	return { all: () => sent.join(''), clear: () => void (sent.length = 0) };
}

/** Opens a session on the phone and waits for its first output. */
async function open(page: Page, id: string) {
	await page.goto(url(id));
	await expect(screen(page)).toHaveText(/\S/);
}

/** A computer's window on the same Anvil, in Chromium. */
async function computer<T>(page: Page, what: (window: Page) => Promise<T>): Promise<T> {
	const browser = await chromium.launch();
	try {
		const context = await browser.newContext({ baseURL: new URL(page.url()).origin, viewport: { width: 1280, height: 800 } });
		await context.addCookies(await page.context().cookies());
		return await what(await context.newPage());
	} finally {
		await browser.close();
	}
}

/** A finger on the terminal, moved by `by` px in 100 ms: lifted as it moves, or once it has rested there. */
const swipe = (page: Page, by: number, rested = false) =>
	button(page, 'Open the keyboard').evaluate(async (el, { by, rested }) => {
		const { top, height } = el.getBoundingClientRect();
		const touch = (type: string, y: number) => el.dispatchEvent(Object.assign(new Event(type, { bubbles: true }), { touches: type === 'touchend' ? [] : [{ clientY: y }] }));
		const from = top + height / 2;
		touch('touchstart', from);
		for (let i = 1; i <= 10; i++) {
			await new Promise((r) => setTimeout(r, 10));
			touch('touchmove', from + (by * i) / 10);
		}
		if (rested) await new Promise((r) => setTimeout(r, 200));
		touch('touchend', from + by);
	}, { by, rested });

/** The phone's keyboard: `covered` pixels of the window's end. It resizes only what is visible. */
const keyboard = (page: Page, covered: number) =>
	page.evaluate((covered) => {
		const seen = window.visualViewport!;
		Object.defineProperty(seen, 'height', { configurable: true, get: () => window.innerHeight - covered });
		seen.dispatchEvent(new Event('resize'));
	}, covered);

/** Writes a session's row as Anvil does in a state that takes a whole goal to reach; the next change shows it. */
async function set(page: Page, dir: string, id: string, columns: Record<string, string | number | null>) {
	const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
	try {
		db.prepare(`UPDATE terminals SET ${Object.keys(columns).map((c) => `${c} = ?`).join(', ')} WHERE id = ?`).run(...Object.values(columns), id);
	} finally {
		db.close();
	}
	await ok(page, 'InboxService/StartThread', { repo: dir, subject: 'Read the sessions again', body: 'x', tags: [] });
}

const shell = (page: Page, cwd = repo()) => start(page, cwd, { kind: 'shell' });
/** Types a line to a session through the phone's text box. */
async function line(page: Page, text: string) {
	await tapTerminal(page);
	await page.keyboard.type(text);
	await page.keyboard.press('Enter');
}

test('the terminal scrolls back, glides and jumps to the latest line', async ({ page }) => {
	const typed = typedBy(page);
	const id = await shell(page);
	await open(page, id);
	const width = await page.getByTestId('terminal').evaluate((e) => e.getBoundingClientRect().width);
	expect(width, 'the whole width').toBe(page.viewportSize()!.width);
	const latest = button(page, 'Latest');
	await line(page, 'for i in $(seq 1 400); do echo "line $i."; done');
	await expect(screen(page)).toContainText('line 400.');
	await expect(latest).toHaveCount(0);

	const first = async () => Number(/line (\d+)\./.exec(await screen(page).innerText())?.[1]);
	const before = await first();
	// A finger that rests before it lifts leaves the text where it is: a row of 15 px or so for each row it moved.
	await swipe(page, 200, true);
	await expect.poll(async () => before - (await first()), 'it follows the finger').toBeGreaterThan(9);
	await expect(latest).toBeVisible();
	const dragged = await first();
	expect(before - dragged).toBeLessThan(18);
	await page.waitForTimeout(500);
	expect(await first()).toBe(dragged);
	// One lifted as it moves goes on by itself, slower and slower.
	await swipe(page, 200);
	await expect.poll(async () => dragged - (await first()), 'it glides on').toBeGreaterThan(30);
	await page.waitForTimeout(4000);
	const stopped = await first();
	await page.waitForTimeout(500);
	expect(await first()).toBe(stopped);
	expect((await latest.boundingBox())!.height).toBeGreaterThanOrEqual(44);
	await latest.tap();
	await expect(screen(page)).toContainText('line 400.');
	await expect(latest).toHaveCount(0);
	await fits(page, 'a terminal');

	// A program that takes the mouse scrolls itself: it is told, one step a row, both ways.
	await line(page, "printf '\\033[?1049h\\033[?1002h\\033[?1006hown screen'; cat >/dev/null");
	await expect(screen(page)).toContainText('own screen');
	typed.clear();
	await swipe(page, 100);
	await expect.poll(() => typed.all().split('\x1b[<64;').length - 1).toBeGreaterThan(5);
	expect(typed.all()).not.toContain('\x1b[<65;');
	await expect(latest).toHaveCount(0);
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('typing, deleting and a rewritten phrase reach the program as typed', async ({ page }) => {
	await agents(page);
	const typed = typedBy(page);
	const id = await start(page, repo(), {});
	await open(page, id);
	await expect(box(page), 'opening it leaves the keyboard down').not.toBeFocused();
	await tapTerminal(page);
	await expect(box(page)).toBeFocused();
	typed.clear();
	await page.keyboard.type('helo');
	await page.keyboard.press('Backspace');
	await page.keyboard.type('lo');
	await expect.poll(typed.all).toBe('helo\x7flo');
	await expect(screen(page)).toContainText('hel');
	await page.keyboard.press('Enter');
	await expect(screen(page)).toContainText('you said: hel');
	// The next line starts anew, and Backspace reaches the program in an empty box too.
	typed.clear();
	await page.keyboard.press('Backspace');
	// As dictation does: a phrase, then the same one put right.
	await box(page).fill('Right a');
	await box(page).fill('Write a test');
	await expect.poll(typed.all).toBe(`\x7fRight a${'\x7f'.repeat(7)}Write a test`);
	await ok(page, 'TerminalService/StopTerminal', { id });

	// A shell's line, put right, runs as it reads.
	const sh = await shell(page);
	await open(page, sh);
	await tapTerminal(page);
	await box(page).fill('echo wrong $((40+1))');
	await box(page).fill('echo right $((40+2))');
	await page.keyboard.press('Enter');
	await expect(screen(page)).toContainText('right 42');
	await ok(page, 'TerminalService/StopTerminal', { id: sh });
});

test("the terminal's keyboard never corrects", async ({ page }) => {
	await agents(page);
	for (const kind of ['claude', 'pi', 'shell']) {
		const id = await start(page, repo(), { kind });
		await open(page, id);
		for (const [name, value] of [['autocorrect', 'off'], ['autocapitalize', 'off'], ['spellcheck', 'false'], ['autocomplete', 'off']]) await expect(box(page), `${name} in ${kind}`).toHaveAttribute(name, value);
		// Dictation needs an ordinary text box that can be written in.
		await expect(box(page)).toBeEditable();
		await ok(page, 'TerminalService/StopTerminal', { id });
	}
});

test('the keys send what they say and keep the keyboard', async ({ page }) => {
	// WebKit asks before a page reads the clipboard, and a test can't answer it.
	await page.addInitScript(() => Object.defineProperty(navigator, 'clipboard', { value: { readText: async () => 'pasted\nlines' } }));
	const typed = typedBy(page);
	const id = await shell(page);
	await open(page, id);
	await tapTerminal(page);
	const keys = { Escape: '\x1b', 'Ctrl-C': '\x03', Tab: '\t', 'Shift-Tab': '\x1b[Z', Left: '\x1b[D', Up: '\x1b[A', Down: '\x1b[B', Right: '\x1b[C', Enter: '\r', 'New line': '\x1b\r' };
	for (const [name, bytes] of Object.entries(keys)) {
		typed.clear();
		await key(page, name).tap();
		await expect.poll(typed.all, name).toBe(bytes);
		await expect(box(page), `${name} keeps the keyboard`).toBeFocused();
	}

	// Ctrl goes with the next letter, and only that one.
	await key(page, 'Ctrl').tap();
	await expect(key(page, 'Ctrl')).toHaveAttribute('aria-pressed', 'true');
	await expect(box(page)).toBeFocused();
	typed.clear();
	await page.keyboard.type('uu');
	await expect.poll(typed.all).toBe('\x15u');
	await expect(key(page, 'Ctrl')).toHaveAttribute('aria-pressed', 'false');

	// Several lines are one paste to a program that asks to be told.
	await key(page, 'Ctrl-C').tap();
	await line(page, "printf '\\033[?2004hasked\\n'; cat >/dev/null");
	await expect(screen(page).getByText('asked', { exact: true })).toBeVisible();
	typed.clear();
	await key(page, 'Paste').tap();
	await expect.poll(typed.all).toBe('\x1b[200~pasted\rlines\x1b[201~');
	await expect(box(page)).toBeFocused();
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('the terminal fits above the keyboard with its last line in view', async ({ page }) => {
	// An iPhone 16 Pro Max.
	await page.setViewportSize({ width: 440, height: 836 });
	const id = await shell(page);
	await open(page, id);
	const rows = () => screen(page).locator('> div').count();
	const without = await rows();
	await line(page, 'seq 1 100');
	await keyboard(page, 400);
	await expect.poll(rows).toBeLessThan(without);
	expect(await rows()).toBeGreaterThanOrEqual(19);
	expect(await rows()).toBeLessThanOrEqual(23);
	await page.keyboard.type('the-line-being-typed');
	const last = screen(page).locator('> div').filter({ hasText: 'the-line-being-typed' });
	await expect(last).toBeVisible();
	const { terminal, keys, typing } = {
		terminal: (await page.getByTestId('terminal').boundingBox())!,
		keys: (await page.getByRole('group', { name: 'Keys' }).boundingBox())!,
		typing: (await last.boundingBox())!
	};
	expect(typing.y + typing.height).toBeLessThanOrEqual(keys.y);
	expect(terminal.y + terminal.height, 'no gap above the keys').toBeCloseTo(keys.y, 0);
	expect(keys.y + keys.height, 'the keys sit on the keyboard').toBeCloseTo(436, 0);
	await keyboard(page, 0);
	await expect.poll(rows).toBe(without);
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('the text size is kept on the phone', async ({ page }) => {
	const id = await shell(page);
	await open(page, id);
	const size = (p: Page) => screen(p).evaluate((e) => getComputedStyle(e).fontSize);
	const rows = (p: Page) => screen(p).locator('> div').count();
	expect(await size(page)).toBe('13px');
	const before = await rows(page);
	const sheet = await menu(page);
	await fits(page, "the session's menu");
	for (let i = 0; i < 3; i++) await sheet.getByRole('button', { name: 'Larger text' }).tap();
	await expect(sheet.getByLabel('Text size', { exact: true })).toHaveText('16');
	await sheet.getByRole('button', { name: 'Close', exact: true }).tap();
	await expect.poll(() => size(page)).toBe('16px');
	await expect.poll(() => rows(page), 'fewer lines fit').toBeLessThan(before);
	await page.reload();
	await expect.poll(() => size(page)).toBe('16px');
	await computer(page, async (window) => {
		await window.goto(url(id));
		await expect.poll(() => size(window)).toBe('13px');
	});
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('the phone and the computer show the same session', async ({ page }) => {
	const id = await shell(page);
	await open(page, id);
	await computer(page, async (window) => {
		await window.goto(url(id));
		await expect(screen(window)).toHaveText(/\S/);
		await line(page, 'echo from-the-phone-$((1+1))');
		for (const p of [page, window]) await expect(screen(p)).toContainText('from-the-phone-2');
		// Letters too, before any Return.
		await page.keyboard.type('half a li');
		await expect(screen(window)).toContainText('half a li');
		await window.getByTestId('terminal').click();
		await window.keyboard.type('ne');
		for (const p of [page, window]) await expect(screen(p)).toContainText('half a line');
	});
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test("a view that isn't in charge draws the session's real size", async ({ page }) => {
	const id = await shell(page);
	await page.goto('/sessions');
	await computer(page, async (window) => {
		const rows = (p: Page) => screen(p).locator('> div').count();
		const onComputers = window.getByRole('button', { name: 'This session fits another screen. Click to fit it here.' });
		const onPhones = page.getByText('This session fits another screen. Tap to fit it here.');
		/** Both draw the same lines, broken at the same places. */
		const alike = () => expect.poll(async () => (await screen(window).innerText()) === (await screen(page).innerText())).toBe(true);
		await window.goto(url(id));
		await expect(screen(window)).toHaveText(/\S/);
		await expect(onComputers).toHaveCount(0);
		const wide = await rows(window);

		await open(page, id);
		await expect(onComputers).toBeVisible();
		await expect(onPhones).toHaveCount(0);
		await line(page, `echo ${'x'.repeat(120)}`);
		// Typed, then answered.
		await expect.poll(async () => (await screen(page).textContent())!.split('x').length - 1).toBe(240);
		await alike();

		// Taken back by a click: the phone shrinks it to fit, whole.
		await onComputers.click();
		await expect(onPhones).toBeVisible();
		await expect.poll(() => rows(page)).toBe(wide);
		await alike();
		const drawn = (await page.getByTestId('terminal').locator('.xterm-screen').boundingBox())!;
		expect(drawn.width).toBeLessThanOrEqual(page.viewportSize()!.width);
		expect(drawn.width).toBeGreaterThan(page.viewportSize()!.width * 0.6);
		await fits(page, "a session of the computer's size");

		// A drag only scrolls it; a tap takes it back.
		await swipe(page, 60);
		await page.waitForTimeout(700);
		await expect(onPhones).toBeVisible();
		await tapTerminal(page);
		await expect(onPhones).toHaveCount(0);
		await expect(onComputers).toBeVisible();
		await expect.poll(() => rows(page)).not.toBe(wide);
	});
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('every session action works from the phone', async ({ page }) => {
	test.setTimeout(150_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	/** Taps the menu's `name`. */
	const pick = async (name: string | RegExp) => (await menu(page)).getByRole('button', { name }).tap();
	const offers = async (names: RegExp[], not: RegExp[]) => {
		const sheet = await menu(page);
		for (const name of names) await expect(sheet.getByRole('button', { name })).toBeVisible();
		for (const name of not) await expect(sheet.getByRole('button', { name })).toHaveCount(0);
		await sheet.getByRole('button', { name: 'Close', exact: true }).last().tap();
	};
	const last = page.getByTestId('last-screen');

	// An ordinary session: Stop, then Resume.
	const plain = await start(page, dir, { prompt: 'an-ordinary-one' });
	await open(page, plain);
	await offers([/^Stop$/], [/^Pause/, /^Resume/, /^Cancel/]);
	await pick(/^Stop$/);
	await expect(last).toBeVisible();
	await pick(/^Resume$/);
	await expect(last).toHaveCount(0);
	await expect(screen(page)).toContainText('--resume');

	// The repository's own: Pause, Resume, Restart, PR updates and Cancel, which asks nothing here.
	const own = await start(page, dir, { purpose: 'repo' });
	await open(page, own);
	await pick(/^Pause$/);
	await expect(last).toBeVisible();
	await pick(/^Resume$/);
	await expect(screen(page)).toContainText('--resume');
	await pick(/^Restart/);
	await expect(screen(page)).toContainText('ready');
	const updates = (await menu(page)).getByRole('switch', { name: 'PR updates' });
	const was = await updates.isChecked();
	// A reload would cancel the save on its way.
	await Promise.all([page.waitForResponse(/SetSessionNotify/), updates.tap()]);
	await page.reload();
	await expect(screen(page)).toHaveText(/\S/);
	await expect((await menu(page)).getByRole('switch', { name: 'PR updates' })).toBeChecked({ checked: !was });
	await page.getByRole('dialog', { name: 'Session' }).getByRole('link', { name: 'See its changes' }).tap();
	await expect(page).toHaveURL(`/local/review?path=${encodeURIComponent(dir)}`);
	await open(page, own);
	await pick(/^Cancel$/);
	await expect(last).toBeVisible();
	await expect(page.getByText(/^Cancelled /)).toBeVisible();

	// An issue's: Close, once it is approved.
	const writer = await start(page, dir, { purpose: 'issue', issueType: 'work', prompt: 'an-issue' });
	await open(page, writer);
	await line(page, 'propose Sort the notes');
	const waits = page.getByRole('link', { name: 'It waits for your answer' });
	await waits.tap();
	await expect(page).toHaveURL(`/inbox?proposal=${encodeURIComponent(writer)}&from=session`);
	await button(page, 'Approve').tap();
	await expect(page.getByRole('region', { name: 'Approved issue' })).toBeVisible();
	await page.goto(url(writer));
	await expect(waits).toHaveCount(0);
	const sheet = await menu(page);
	// The sheet's own Close, and the session's once the list has come.
	await expect(sheet.getByRole('button', { name: 'Close', exact: true })).toHaveCount(2);
	await sheet.getByRole('button', { name: 'Close', exact: true }).last().tap();
	await expect(page.getByText(/^Closed /)).toBeVisible();

	// A goal's, ready to start: its goal, Add to queue, Cancel, which asks, and Start goal.
	const sessions: string[] = [];
	await onComputer(page, () => setUpGoal(page, repo(), sessions));
	const work = sessions.at(-1)!;
	await open(page, work);
	await offers([/^Start goal/, /^Add to queue/, /^Cancel$/], [/^Resume goal/]);
	await pick(/^Cancel$/);
	const question = page.getByRole('dialog', { name: 'Cancel this session?' });
	await expect(question).toContainText("the goal's plan and its place in the work queue stay");
	await fits(page, "Cancel's question");
	await question.getByRole('button', { name: 'Keep session' }).tap();
	await pick(/^Start goal/);
	await expect(screen(page)).toContainText(/Group 1 of/);
	await offers([/^Cancel group 1$/], [/^Start goal/, /^Add to queue/]);
	const link = (await menu(page)).getByRole('link', { name: 'Open its goal' });
	await expect(link).toHaveAttribute('href', /\/local\/goal\?id=./);
	await page.getByRole('dialog', { name: 'Session' }).getByRole('button', { name: /^Cancel group 1$/ }).tap();
	const drop = page.getByRole('dialog', { name: 'Cancel group 1?' });
	await expect(drop).toContainText('every commit and uncommitted change');
	await drop.getByRole('button', { name: 'Cancel group 1' }).tap();
	await expect(page.getByText(/^Cancelled /)).toBeVisible();

	// Another goal's goes to the queue.
	const more: string[] = [];
	await onComputer(page, () => setUpGoal(page, repo(), more));
	await open(page, more.at(-1)!);
	await pick(/^Add to queue/);
	await expect((await menu(page)).getByRole('link', { name: 'In the work queue' })).toBeVisible();
	await page.goto('/sessions');
	await api(page, 'TerminalService/StopAllTerminals', {});
});

test("a session that isn't running says why and shows its last screen", async ({ page }) => {
	test.setTimeout(90_000);
	await agents(page);
	const dir = repo();
	const last = page.getByTestId('last-screen');
	const says = (text: string | RegExp) => expect(page.getByText(text)).toBeVisible();

	// Ended, with its exit code.
	const ended = await shell(page);
	await open(page, ended);
	await line(page, 'echo the-end; exit 3');
	await says(/^Ended .* \(exit 3\)\. Its last screen:$/);
	await expect(last).toContainText('the-end');
	await fits(page, 'an ended session');

	const own = await start(page, dir, { purpose: 'repo' });
	await open(page, own);
	await ok(page, 'TerminalService/PauseSession', { id: own });
	await says(/^Paused .* Its last screen:$/);
	await expect(last).toContainText('ready');
	const sub = page.locator('header');
	for (const [state, words] of [['awaiting', /^At rest since /], ['crashing', /^Claude Code keeps exiting.*Settings › Terminals/], ['waiting', /It starts at its turn\.$/]] as const) {
		// Held, or its turn would come at once.
		await set(page, dir, own, { state, queue_held: Number(state === 'waiting') });
		await says(words);
		await expect(last).toHaveCount(state === 'waiting' ? 0 : 1);
	}
	await expect(sub).toContainText('Waiting');
	await set(page, dir, own, { state: 'paused', queue_held: 0 });

	// A live one that stalls, and one whose folder is gone.
	const gone = repo();
	const live = await start(page, gone, {});
	await open(page, live);
	await set(page, dir, live, { stall_since_ms: Date.now() });
	await says(/^no reply from the model since \d\d:\d\d$/);
	rmSync(gone, { recursive: true });
	await set(page, dir, live, { stall_since_ms: null });
	await says('Its folder is gone.');
	await ok(page, 'TerminalService/StopTerminal', { id: live });

	// Anvil's message waits while the prompt holds unsent text.
	const held = await start(page, dir, {});
	await open(page, held);
	await tapTerminal(page);
	await page.keyboard.type('half a message');
	await ok(page, 'InboxService/StartThread', { repo: dir, subject: 'Held', body: 'x', tags: [held] });
	await expect(page.getByText("Anvil's messages wait: the prompt holds unsent text")).toBeVisible({ timeout: 20_000 });
	await page.keyboard.press('Enter');
	await expect(page.getByText("Anvil's messages wait")).toHaveCount(0, { timeout: 20_000 });
	await ok(page, 'TerminalService/StopTerminal', { id: held });
	await ok(page, 'TerminalService/CancelSession', { id: own });
});

/** The phone shows another app, or this page again. */
const show = (page: Page, shown: boolean) =>
	page.evaluate((state) => {
		Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => state });
		document.dispatchEvent(new Event('visibilitychange'));
	}, shown ? 'visible' : 'hidden');
const reconnecting = (page: Page) => page.getByRole('status').filter({ hasText: 'Reconnecting…' });

test('text is copied out of the terminal', async ({ page }) => {
	// WebKit asks before a page reads the clipboard back, and a test can't answer it.
	await page.addInitScript(() => {
		const copies: string[] = [];
		Object.assign(window, { copies });
		// As an iPhone: only a tap may write.
		Object.defineProperty(navigator, 'clipboard', { value: { writeText: async (t: string) => void (navigator.userActivation?.isActive === false ? Promise.reject(new Error('no tap')) : copies.push(t)) } });
	});
	const copies = () => page.evaluate(() => (window as unknown as { copies: string[] }).copies);
	const id = await shell(page);
	await open(page, id);
	await line(page, `seq 1 200; echo ${'w'.repeat(90)}`);
	await expect(screen(page)).toContainText('www');
	await (await menu(page)).getByRole('button', { name: 'Select text' }).tap();
	const text = page.getByTestId('terminal-text');
	// All of it, and a line the terminal broke is one again.
	await expect(text).toContainText(/\n1\n2\n3\n/);
	await expect(text).toContainText(new RegExp(`\\n200\\n${'w'.repeat(90)}\\n`));
	await expect(text.getByText('200')).toBeInViewport();
	const selected = await text.evaluate((e) => {
		getSelection()!.selectAllChildren(e);
		return getSelection()!.toString();
	});
	expect(selected).toContain('199\n200');
	await fits(page, "the terminal's text");
	const sheet = page.getByRole('dialog', { name: 'Text' });
	await sheet.getByRole('button', { name: 'Copy all' }).tap();
	await expect(sheet.getByRole('status')).toHaveText('Copied.');
	expect((await copies())[0]).toBe(await text.textContent());
	await sheet.getByRole('button', { name: 'Close' }).tap();

	// The program copies something itself: nothing is written until the reader taps Copy.
	await line(page, "printf '\\033]52;c;%s\\007' $(printf 'from the program' | base64)");
	const offer = page.getByRole('group', { name: 'Copied by the program' });
	await expect(offer).toContainText('It copied: from the program');
	expect(await copies()).toHaveLength(1);
	await fits(page, "a program's copy");
	await tapTerminal(page);
	await offer.getByRole('button', { name: 'Copy' }).tap();
	await expect(offer).toHaveCount(0);
	expect((await copies())[1]).toBe('from the program');
	await expect(box(page), 'the keyboard stays up').toBeFocused();
	await ok(page, 'TerminalService/StopTerminal', { id });
});

/** Where `text` shows in the terminal, the last time it does: its middle. */
const place = async (page: Page, text: string) => {
	await expect(screen(page)).toContainText(text);
	return screen(page).evaluate((rows, text) => {
		const all = document.createTreeWalker(rows, NodeFilter.SHOW_TEXT);
		const range = document.createRange();
		while (all.nextNode()) {
			const at = all.currentNode.textContent!.indexOf(text);
			if (at < 0) continue;
			range.setStart(all.currentNode, at);
			range.setEnd(all.currentNode, at + text.length);
		}
		const { x, y, width, height } = range.getBoundingClientRect();
		return { x: x + width / 2, y: y + height / 2 };
	}, text);
};
/** The terminal shows `text`, and not the command that printed it. */
async function print(page: Page, dir: string, text: string) {
	writeFileSync(join(dir, 'printed'), `${text}\n`);
	await line(page, 'clear; cat printed');
	await expect(screen(page)).not.toContainText('cat printed');
}
/** Another site: its page, without the network. */
const elsewhere = (page: Page) => page.context().route('https://other.test/**', (r) => r.fulfill({ contentType: 'text/html', body: 'another site' }));
const LONG = 'https://other.test/a/long/way/to/go/for-a-link?with=1234567890&and=abcdefghij&more=yes';

test('a tapped link opens', async ({ page }) => {
	await elsewhere(page);
	const dir = repo();
	const id = await shell(page, dir);
	await open(page, id);
	const tap = async (text: string) => {
		const { x, y } = await place(page, text);
		await page.touchscreen.tap(x, y);
	};
	const opens = async (text: string, url: string) => {
		const [tab] = await Promise.all([page.waitForEvent('popup'), tap(text)]);
		await expect(tab).toHaveURL(url);
		await tab.close();
	};
	await print(page, dir, `see ${LONG}.`);
	await expect(screen(page)).toContainText('more=yes');
	// Its first row and its last, as printed and once the screen is drawn again.
	for (const again of [false, true]) {
		if (again) await open(page, id);
		await expect(screen(page)).toContainText('more=yes');
		await opens('other.test', LONG);
		await opens('more=yes', LONG);
	}
	await expect(box(page), 'a link leaves the keyboard down').not.toBeFocused();

	// Beside it, the keyboard.
	await tap('see');
	await expect(box(page)).toBeFocused();

	// This Anvil's own opens here.
	const { origin } = new URL(page.url());
	await print(page, dir, `${origin}/sessions?a=1`);
	await expect(screen(page)).toContainText('/sessions');
	await page.evaluate(() => Object.assign(window, { same: true }));
	await tap('http');
	await expect(page).toHaveURL(`${origin}/sessions?a=1`);
	expect(await page.evaluate(() => 'same' in window), 'without loading the page again').toBe(true);
	expect(page.context().pages()).toHaveLength(1);
	await ok(page, 'TerminalService/StopTerminal', { id });
});

/** A finger put down on `text` for `ms`, moved by `by` px first, and lifted, a `second` one put down before that. Whether a click came of it, as in a browser: not when the page refused it. */
const press = async (page: Page, text: string, ms: number, by = 0, second = false) => {
	const at = await place(page, text);
	return button(page, 'Open the keyboard').evaluate(async (el, { x, y, ms, by, second }) => {
		const touch = (type: string, dy = 0, fingers = 1) => {
			const e = Object.assign(new Event(type, { bubbles: true, cancelable: true }), { touches: type === 'touchend' ? [] : Array(fingers).fill({ clientX: x, clientY: y + dy }) });
			return el.dispatchEvent(e);
		};
		touch('touchstart');
		if (by) touch('touchmove', by);
		await new Promise((r) => setTimeout(r, ms));
		if (second) touch('touchstart', 0, 2);
		if (!touch('touchend')) return false;
		// To what is there now, as a browser would.
		(document.elementFromPoint(x, y) ?? el).dispatchEvent(new MouseEvent('click', { bubbles: true, clientX: x, clientY: y }));
		return true;
	}, { ...at, ms, by, second });
};

test('holding on a word selects it', async ({ page }) => {
	const dir = repo();
	const id = await shell(page, dir);
	await open(page, id);
	await print(page, dir, Array.from({ length: 300 }, (_, i) => `row ${i} runs src/file-${i}.ts, then stops`).join('\n'));
	await expect(screen(page)).toContainText('file-299.ts');
	await swipe(page, 300, true);
	await expect(button(page, 'Latest')).toBeVisible();
	const word = /src\/file-\d+\.ts/.exec(await screen(page).locator('> div').nth(8).innerText())![0];
	expect(word).not.toBe('src/file-299.ts');
	const sheet = page.getByRole('dialog', { name: 'Text' });
	const selected = () => page.evaluate(() => getSelection()!.toString());

	// Not a drag, nor a finger that lifts at once.
	await press(page, word, 700, 20);
	await expect(sheet).toBeHidden();
	await press(page, 'then', 100);
	await expect(box(page), 'a tap').toBeFocused();
	await expect(sheet).toBeHidden();
	await expect(button(page, 'Latest'), 'a tap goes to the end').toHaveCount(0);

	await swipe(page, 300, true);
	await box(page).blur();
	expect(await press(page, word, 700), 'its click would go to what opened under the finger').toBe(false);
	await expect(sheet).toBeVisible();
	await expect.poll(selected).toBe(word);
	await expect(page.getByTestId('terminal-text').getByText(word, { exact: true })).toBeInViewport({ ratio: 1 });
	await page.waitForTimeout(500);
	await expect(sheet, 'lifting the finger leaves it open').toBeVisible();
	await expect(box(page)).not.toBeFocused();
	await fits(page, "the terminal's text at a word");
	await sheet.getByRole('button', { name: 'Close' }).tap();
	expect(await press(page, word, 700, 0, true), 'nor with a second finger').toBe(false);
	await expect(sheet).toBeVisible();
	await sheet.getByRole('button', { name: 'Close' }).tap();

	// The menu's opens at the end, with nothing held.
	await (await menu(page)).getByRole('button', { name: 'Select text' }).tap();
	await expect(sheet).toBeVisible();
	await expect(page.getByTestId('terminal-text')).toContainText('row 299 runs');
	await expect.poll(() => page.getByTestId('terminal-text').evaluate((e) => Math.round(e.getBoundingClientRect().bottom) <= innerHeight)).toBe(true);
	expect(await selected()).toBe('');
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('a link in the selected text opens', async ({ page }) => {
	await elsewhere(page);
	const dir = repo();
	const id = await shell(page, dir);
	await open(page, id);
	await print(page, dir, `see ${LONG}.`);
	await expect(screen(page)).toContainText('more=yes');
	// Drawn again, its rows are apart.
	await open(page, id);
	await expect(screen(page)).toContainText('more=yes');
	await (await menu(page)).getByRole('button', { name: 'Select text' }).tap();
	const text = page.getByTestId('terminal-text');
	const link = text.getByRole('link');
	await expect(link).toHaveCount(1);
	const whole = (await text.textContent())!;
	expect(whole.replaceAll('\n', '')).toContain(`see ${LONG}.`);
	const [tab] = await Promise.all([page.waitForEvent('popup'), link.tap()]);
	await expect(tab).toHaveURL(LONG);
	await tab.close();
	await fits(page, "the terminal's text with a link");
	await page.getByRole('dialog', { name: 'Text' }).getByRole('button', { name: 'Close' }).tap();

	// Held, it is selected whole.
	await press(page, 'other.test', 700);
	await expect.poll(() => page.evaluate(() => getSelection()!.toString().replaceAll('\n', ''))).toBe(LONG);
	await page.getByRole('dialog', { name: 'Text' }).getByRole('button', { name: 'Close' }).tap();

	// This Anvil's own opens here.
	await print(page, dir, `${new URL(page.url()).origin}/sessions`);
	await expect(screen(page)).toContainText('/sessions');
	await (await menu(page)).getByRole('button', { name: 'Select text' }).tap();
	await link.last().tap();
	await expect(page).toHaveURL('/sessions');
	expect(page.context().pages()).toHaveLength(1);
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('a lost connection comes back to the same session', async ({ page, context }) => {
	test.setTimeout(120_000);
	const its = await link(page);
	const id = await shell(page);
	await open(page, id);
	await line(page, 'for i in $(seq 1 300); do echo "line $i."; done; sleep 4; echo printed-meanwhile');
	await expect(screen(page)).toContainText('line 300.');
	await swipe(page, 300, true);
	await expect(button(page, 'Latest')).toBeVisible();
	const first = async () => /line (\d+)\./.exec(await screen(page).innerText())?.[1];
	const place = await first();

	// Another app: it lets go, and says so until it is back, at the line it was at though more was printed.
	await show(page, false);
	await expect(reconnecting(page)).toBeVisible();
	await page.waitForTimeout(5000);
	expect(its.sockets, 'a hidden page stays away').toBe(1);
	await show(page, true);
	await expect(reconnecting(page)).toHaveCount(0);
	expect(its.sockets).toBe(2);
	await expect.poll(first).toBe(place);
	await button(page, 'Latest').tap();
	await expect(screen(page)).toContainText('printed-meanwhile');

	// The network goes and comes back.
	await context.setOffline(true);
	await expect(reconnecting(page)).toBeVisible();
	await context.setOffline(false);
	await expect(reconnecting(page)).toHaveCount(0);
	await line(page, 'echo back-$((1+1))');
	await expect(screen(page)).toContainText('back-2');

	// Gone without a word: typing gets no answer, and neither does Anvil.
	const before = its.sockets;
	its.deaf = true;
	await page.route('**/anvil.v1.TerminalService/MarkTerminalSeen', (r) => r.abort());
	await page.keyboard.type('unanswered');
	await expect.poll(() => its.sockets, { timeout: 15_000 }).toBeGreaterThan(before);
	await expect(reconnecting(page)).toHaveCount(0);
	await expect(page.getByRole('alert')).toContainText('May not have arrived: unanswered');
	await page.unroute('**/anvil.v1.TerminalService/MarkTerminalSeen');
	await expect(page, 'never the password').toHaveURL(url(id));

	// It ended meanwhile.
	await show(page, false);
	await ok(page, 'TerminalService/StopTerminal', { id });
	await show(page, true);
	await expect(page.getByText(/^Ended /)).toBeVisible();
	await expect(reconnecting(page)).toHaveCount(0);
});

test("after a restart the computer comes back first and still draws the phone's size", async ({ page }) => {
	test.setTimeout(90_000);
	const id = await shell(page);
	await page.goto('/sessions');
	await computer(page, async (window) => {
		const rows = (p: Page) => screen(p).locator('> div').count();
		const elsewhere = window.getByRole('button', { name: 'This session fits another screen. Click to fit it here.' });
		await window.goto(url(id));
		await expect(screen(window)).toHaveText(/\S/);
		await open(page, id);
		await line(page, `echo ${'x'.repeat(120)}`);
		await expect(elsewhere).toBeVisible();
		const tall = await rows(page);
		await expect.poll(() => rows(window)).toBe(tall);
		await restart(() => show(page, false));
		// The phone is still away.
		await window.getByTestId('terminal').hover();
		await expect(window.getByText('Could not reach Anvil. Retrying…')).toHaveCount(0, { timeout: 20_000 });
		await expect(elsewhere).toBeVisible();
		expect(await rows(window)).toBe(tall);
		await show(page, true);
		await expect(reconnecting(page)).toHaveCount(0, { timeout: 20_000 });
		await expect.poll(async () => (await screen(window).innerText()) === (await screen(page).innerText())).toBe(true);
		await expect(elsewhere).toBeVisible();
		await line(page, 'echo again-$((1+1))');
		for (const p of [page, window]) await expect(screen(p)).toContainText('again-2');
	});
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('text typed while offline is kept, and Return waits', async ({ page, context }) => {
	const typed = typedBy(page);
	const id = await shell(page);
	await open(page, id);
	await tapTerminal(page);
	await page.keyboard.type('echo ke');
	await expect(screen(page)).toContainText('echo ke');
	typed.clear();
	await context.setOffline(true);
	await expect(reconnecting(page)).toBeVisible();
	await page.keyboard.type('pt-$((1+1))x');
	await page.keyboard.press('Backspace');
	await expect(reconnecting(page)).toContainText('pt-$((1+1))');
	await fits(page, 'a session that reconnects');
	await page.keyboard.press('Enter');
	for (const name of ['Enter', 'Ctrl-C', 'Up']) {
		await expect(key(page, name)).toHaveAttribute('aria-disabled', 'true');
		await key(page, name).tap({ force: true });
	}
	await expect(box(page), 'the keyboard stays up').toBeFocused();

	await context.setOffline(false);
	await expect(reconnecting(page)).toHaveCount(0);
	await expect(screen(page)).toContainText('echo kept-$((1+1))');
	await page.waitForTimeout(500);
	expect(typed.all(), 'the letters, and nothing else').toBe('pt-$((1+1))');
	await key(page, 'Enter').tap();
	await expect(screen(page)).toContainText('kept-2');
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('what a session asks for opens from its page', async ({ page }) => {
	test.setTimeout(180_000);
	await agents(page);
	const own = repo();
	await ok(page, 'LocalService/AddRepo', { path: own });
	const waits = page.getByRole('link', { name: 'It waits for your answer' });

	// A setup's interview: its card, and back.
	const { issue } = await ok(page, 'IssueService/CreateIssue', { cwd: own, type: 'work', title: 'Faster reviews', body: 'Big PRs are slow.' });
	const { sessionId: setup } = await ok(page, 'GoalService/StartSetup', { issueId: issue.id, kind: 'claude' });
	await open(page, setup);
	await line(page, 'interview');
	await waits.tap();
	await expect(page).toHaveURL(`/inbox?proposal=${encodeURIComponent(setup)}&from=session`);
	await expect(page.getByRole('region', { name: 'Interview' })).toBeVisible();
	await back(page).tap();
	await expect(page).toHaveURL(url(setup));
	await expect(waits).toBeVisible();

	// Its goal is asked for. An answer that comes once the page shows another session isn't that one's.
	const { promise: held, resolve: go } = Promise.withResolvers<void>();
	await page.route('**/anvil.v1.GoalService/ListGoals', async (r) => {
		await held;
		await r.continue();
	});
	const asked = page.waitForRequest(/GoalService\/ListGoals/);
	await page.goto(url(setup));
	await asked;
	const other = await shell(page, own);
	// A link from one session to another, as the browser's Back is one: the page stays.
	await page.evaluate((href) => {
		const a = Object.assign(document.createElement('a'), { href });
		document.body.append(a);
		a.click();
		a.remove();
	}, url(other));
	await expect(page).toHaveURL(url(other));
	const late = page.waitForResponse(/GoalService\/ListGoals/);
	go();
	await late;
	await page.waitForTimeout(500);
	const its = await menu(page);
	await expect(its.getByRole('link', { name: 'See its changes' })).toBeVisible();
	await expect(its.getByRole('link', { name: 'Open its goal' })).toHaveCount(0);
	await page.unroute('**/anvil.v1.GoalService/ListGoals');
	await open(page, setup);
	await expect((await menu(page)).getByRole('link', { name: 'Open its goal' })).toBeVisible();
	await ok(page, 'TerminalService/StopTerminal', { id: other });

	// An issue: its card, then its Save here.
	const writer = await start(page, own, { purpose: 'issue', issueType: 'work', prompt: 'an-issue' });
	await open(page, writer);
	await line(page, 'propose Sort the notes');
	await waits.tap();
	await button(page, 'Approve').tap();
	await expect(page.getByRole('region', { name: 'Approved issue' })).toBeVisible();
	await back(page).tap();
	await expect(page).toHaveURL(url(writer));
	const approved = page.getByRole('region', { name: 'Approved issue' });
	await expect(approved).toContainText('Sort the notes');
	await fits(page, 'an approved issue');
	await approved.getByRole('button', { name: 'Save' }).tap();
	await expect(approved.getByRole('status')).toHaveText('Saved in Anvil.');

	// A group: its steps done, the list, a tick, and what its session runs, stopped.
	const dir = repo();
	mkdirSync(join(dir, 'scripts'));
	writeFileSync(join(dir, 'scripts/in-container.sh'), '#!/bin/sh\nexec "$@"\n', { mode: 0o755 });
	const sessions: string[] = [];
	const builder = await onComputer(page, async () => {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		return buildApprovedPlan(page, 1, ['1'], ['- [ ] Try it — verify: `false`', '- [ ] Look at it — verify: evidence']);
	});
	await open(page, builder);
	const bar = button(page, /^Steps \d\/2/);
	await expect(bar).toHaveText('Steps 0/2');
	await bar.tap();
	const sheet = page.getByRole('dialog', { name: 'Steps' });
	const step = sheet.getByTestId('step');
	await expect(step).toHaveCount(2);
	await expect(step.first()).toContainText('Check: false');
	await fits(page, 'the steps');
	await button(page, 'Tick with a reason…').tap();
	await expect(sheet.getByRole('button', { name: 'Tick', exact: true })).toBeDisabled();
	await sheet.getByLabel("Why its verify can't pass").fill('Wrong here');
	await sheet.getByRole('button', { name: 'Tick', exact: true }).tap();
	await expect(step.first().getByRole('img', { name: 'done' })).toBeVisible();
	await sheet.getByRole('button', { name: 'Close' }).tap();
	await expect(bar).toHaveText('Steps 1/2');

	await line(page, 'tool run_tests {"command":"sleep 120"}');
	await expect(bar).toContainText('run_tests: running tests in the container…');
	await bar.tap();
	await sheet.getByTestId('finishing').getByRole('button', { name: 'Stop' }).tap();
	await expect(sheet.getByTestId('finishing')).toHaveCount(0);
	await step.nth(1).getByRole('button', { name: 'Tick', exact: true }).tap();
	await expect(step.getByRole('img', { name: 'done' })).toHaveCount(2);

	for (const id of [setup, writer, ...sessions]) await api(page, 'TerminalService/CancelSession', { id });
	for (const path of [own, dir]) await api(page, 'LocalService/RemoveRepo', { path });
});

/** The terminal's connections, as a phone's can be: `delay` ms each way, or dead without a word until the next one (`deaf`). Call it before the page opens the session. */
async function link(page: Page) {
	const its = { sockets: 0, delay: 0, deaf: false, typed: '' };
	await page.routeWebSocket(/\/terminal\//, (ws) => {
		its.sockets++;
		its.deaf = false;
		const server = ws.connectToServer();
		ws.onMessage((m) => {
			if (its.deaf) return;
			if (typeof m !== 'string') its.typed += m.toString();
			setTimeout(() => server.send(m), its.delay);
		});
		server.onMessage((m) => void (its.deaf || setTimeout(() => ws.send(m), its.delay)));
	});
	return its;
}
const said = async (page: Page) => (await screen(page).innerText()).match(/you said: \w+/g);

test('on a slow connection what is typed shows as sending until Anvil has it', async ({ page }) => {
	await agents(page);
	const its = await link(page);
	const id = await start(page, repo(), {});
	await open(page, id);
	const sending = page.getByRole('status').filter({ hasText: 'Sending:' });
	// Fast: never there, not even for a moment.
	await page.evaluate(() => {
		const seen = Object.assign(window, { flashed: false });
		new MutationObserver(() => (seen.flashed ||= document.body.innerText.includes('Sending:'))).observe(document.body, { subtree: true, childList: true, characterData: true });
	});
	await line(page, 'fast');
	await expect.poll(() => said(page)).toEqual(['you said: fast']);
	await page.waitForTimeout(700);
	expect(await page.evaluate(() => (window as unknown as { flashed: boolean }).flashed)).toBe(false);

	its.delay = 1500;
	its.typed = '';
	await line(page, 'reflect');
	await expect(sending).toHaveText('Sending: reflect ⏎');
	await fits(page, 'a session on a slow connection');
	await expect(sending).toHaveCount(0);
	await expect.poll(() => said(page)).toEqual(['you said: fast', 'you said: reflect']);
	expect(its.typed.replaceAll('\f', '')).toBe('reflect\r');
	await ok(page, 'TerminalService/StopTerminal', { id });
});

test('what may not have arrived is shown, not sent again', async ({ page, context }) => {
	await agents(page);
	const its = await link(page);
	const id = await start(page, repo(), {});
	await open(page, id);
	await line(page, 'had');
	await expect.poll(() => said(page)).toEqual(['you said: had']);
	await page.waitForTimeout(500);
	its.typed = '';
	its.deaf = true;
	await line(page, 'gone');
	await context.setOffline(true);
	await expect(reconnecting(page)).toBeVisible();
	await context.setOffline(false);
	await expect(reconnecting(page)).toHaveCount(0);
	const unsure = page.getByRole('alert').filter({ hasText: 'May not have arrived:' });
	await expect(unsure.getByRole('paragraph')).toHaveText('May not have arrived: gone ⏎');
	await fits(page, 'a session that may have lost what was typed');
	await page.waitForTimeout(1000);
	expect(its.typed, 'nothing is sent again').not.toContain('gone');
	await button(page, 'Dismiss').tap();
	await expect(unsure).toHaveCount(0);
	await line(page, 'next');
	await expect.poll(() => said(page)).toEqual(['you said: had', 'you said: next']);
	await ok(page, 'TerminalService/StopTerminal', { id });
});
