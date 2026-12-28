// A session on a phone, in WebKit, the engine an iPhone uses, and on a computer's window beside it, in Chromium: read,
// typed in and controlled from both. Playwright has no phone keyboard: the text box is driven as one would, and the
// keyboard's cover over the page is pretended.
import { chromium, devices, type Page } from '@playwright/test';
import { rmSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, test } from './anvil.ts';
import { api, repo, screen, setUpGoal } from './goal.ts';
import { agents, fits, ok, onComputer, start } from './phone.ts';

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
	page.on('websocket', (ws) => ws.on('framesent', ({ payload }) => void (typeof payload !== 'string' && sent.push(payload.toString()))));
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
	await expect(page).toHaveURL(`/inbox?proposal=${encodeURIComponent(writer)}`);
	await button(page, 'Approve').tap();
	await expect(page.getByRole('region', { name: 'Approved issue' })).toBeVisible();
	await page.goto(url(writer));
	await expect(waits).toHaveCount(0);
	const sheet = await menu(page);
	await sheet.getByRole('button', { name: 'Close', exact: true }).first().waitFor();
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
