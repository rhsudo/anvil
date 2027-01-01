// Settings on a phone, in WebKit: every section and field the desktop has, changing them there, and the size of text,
// which is the phone's own.
import { devices, type Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { expect, test } from './anvil.ts';
import { api, repo, settingsSaved } from './goal.ts';
import { back, fits, keyboard, ok, onComputer, start, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const TOKEN = 'e2e-token-phone-settings';
const CLAUDE = 'AGENT_KIND_CLAUDE';
const PI = 'AGENT_KIND_PI';

// A Forgejo that accepts one token.
let forgejo: Server;
let base = '';
test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		res.setHeader('content-type', 'application/json');
		if (req.url?.startsWith('/api/v1/version')) return res.end('{"version":"15.0.11"}');
		if (req.url?.startsWith('/api/v1/user') && req.headers.authorization === `token ${TOKEN}`) return res.end('{"login":"me"}');
		res.statusCode = 401;
		res.end('{"message":"user does not exist"}');
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	base = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

const stored = async (page: Page) => (await ok(page, 'SettingsService/GetSettings', {})).settings;
/** The sections listed, by name. */
const listed = (page: Page) => page.getByRole('navigation', { name: 'Settings sections' }).getByRole('link');

/** Everything in the open section that is changed or tapped: its kind and its name. */
const controls = (page: Page, open: string) =>
	page.locator(open).evaluate((section) => {
		const text = (e?: Element | null) => (e?.textContent ?? '').trim().replace(/\s+/g, ' ');
		return [...section.querySelectorAll<HTMLInputElement>('input, select, textarea, button, a[href]')]
			.filter((e) => e.checkVisibility())
			.map((e) => {
				const by = (e.getAttribute('aria-labelledby') ?? '').split(' ').map((id) => text(document.getElementById(id))).join(' ').trim();
				const kind = e.matches('select, [role=combobox]') ? 'pick' : e.matches('[role=switch]') ? 'switch' : e.type === 'password' ? 'secret' : e.matches('input, textarea') ? 'field' : 'button';
				return `${kind}: ${e.getAttribute('aria-label') || by || text(e.labels?.[0]) || text(e)}`;
			})
			.sort();
	});
const DESKTOP = 'main section';
const PHONE = '[data-testid=settings-section]';
/** The desktop's controls that come only with a section's data, one of each: a scan before them would miss some. */
const LATE: Record<string, unknown[]> = {
	'Browser access': ['button: Sign out everywhere'],
	Projects: [expect.stringMatching(/^button: Unlink /)],
	Forgejo: ['field: Watched repositories', 'secret: Forgejo access token (scope all)', 'button: Sign out'],
	Terminals: ['pick: Agent 1 CLI', 'field: Agent 1 model', 'pick: Agent 2 model', 'button: Move agent 2 up'],
	'Code intelligence': ['switch: Rust'],
	Features: [expect.stringMatching(/^switch: /)]
};

test('every section of the desktop has its page', async ({ page }) => {
	test.setTimeout(300_000);
	// Something of each kind that shows a control of its own.
	const { path } = await ok(page, 'LocalService/AddRepo', { path: repo() });
	const { project } = await ok(page, 'IssueService/CreateProject', { name: 'Notes', prefix: 'NOTE' });
	await ok(page, 'IssueService/LinkProjectRepo', { projectId: project.id, path });
	const agents = { agents: [{ kind: CLAUDE, model: 'opus' }, { kind: PI }], contact: CLAUDE, contactDecides: true };
	await ok(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: base, ai: { model: 'local/fast', thinking: 'low' }, agents } });
	await ok(page, 'AuthService/SetToken', { token: TOKEN });

	for (const mode of ['MODE_ASSISTANT', 'MODE_PAIR', 'MODE_QUIET']) {
		await ok(page, 'SettingsService/SetMode', { mode });
		const desktop: Record<string, string[]> = {};
		await onComputer(page, async () => {
			await page.goto('/settings');
			// The mode comes after the page: the sections it adds with it.
			await expect.poll(async () => {
				const names = await listed(page).allTextContents();
				return ['Diagnostics', 'Terminals', 'Pair'].map((name) => names.includes(name));
			}, mode).toEqual([true, mode === 'MODE_ASSISTANT', mode !== 'MODE_QUIET']);
			for (const name of await listed(page).allTextContents()) {
				await listed(page).getByText(name, { exact: true }).click();
				await expect(page.locator(DESKTOP).getByRole('heading', { name, exact: true })).toBeVisible();
				await expect.poll(async () => (desktop[name] = await controls(page, DESKTOP)), `${name} in ${mode}`).toEqual(expect.arrayContaining(LATE[name] ?? []));
			}
		});
		// What the scan is worth: it opened the sections whose controls are named above.
		expect(Object.keys(desktop)).toEqual(expect.arrayContaining(Object.keys(LATE).filter((name) => name !== 'Terminals' || mode === 'MODE_ASSISTANT')));

		await page.goto('/settings');
		// The size of text is the phone's alone: a computer's browser has its own zoom.
		await expect.poll(async () => (await listed(page).allTextContents()).map((t) => t.trim()).sort()).toEqual([...Object.keys(desktop), 'Appearance'].sort());
		await fits(page, `the list in ${mode}`);
		for (const [name, there] of Object.entries(desktop)) {
			await listed(page).filter({ hasText: new RegExp(`^\\s*${name}\\s*$`) }).tap();
			await expect(title(page)).toHaveText(name);
			await expect.poll(() => controls(page, PHONE), `${name} in ${mode}`).toEqual(there);
			if (mode === 'MODE_ASSISTANT') await fits(page, name);
			await back(page).tap();
			await expect(page).toHaveURL('/settings');
		}
	}
	// A section this mode hides isn't reached by its address either: the list shows.
	await page.goto('/?section=terminals');
	await expect(listed(page).filter({ hasText: 'Diagnostics' })).toBeVisible();
	await expect(page.getByLabel('Claude Code command')).toHaveCount(0);
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
});

test('settings are changed on the phone, each by itself', async ({ page }) => {
	const sent: string[] = [];
	page.on('request', (r) => {
		if (/SettingsService\/(ChangeSetting|UpdateSettings)$/.test(r.url())) sent.push(...Object.keys(r.postDataJSON() as object));
	});
	await page.goto('/?section=code-intelligence');
	const rust = page.getByRole('switch', { name: 'Rust', exact: true });
	await expect(rust).toBeEnabled();
	await rust.tap();
	await settingsSaved(page);
	expect((await stored(page)).codeIntelligence.disabledLanguages).toEqual(['rust']);

	await page.goto('/?section=ai');
	await page.getByLabel('Review sessions run').selectOption({ label: 'Claude Code' });
	await settingsSaved(page);
	const minutes = page.getByLabel('Review time limit (minutes)');
	await minutes.fill('45');
	await minutes.press('Enter');
	await expect(page.getByText('Saved', { exact: true }).first()).toBeVisible();
	await settingsSaved(page);
	expect(await stored(page)).toMatchObject({ reviewSession: { kind: CLAUDE }, reviewLimit: { minutes: 45 } });
	// Refused: it stays as typed, with the reason.
	await minutes.fill('9999');
	await minutes.blur();
	await expect(page.getByRole('alert')).toContainText('at most 1440');
	await expect(minutes).toHaveValue('9999');
	expect((await stored(page)).reviewLimit.minutes).toBe(45);

	await page.goto('/?section=terminals');
	await page.getByRole('button', { name: 'Move agent 2 up' }).tap();
	await settingsSaved(page);
	expect((await stored(page)).agents.agents.map((a: { kind: string }) => a.kind)).toEqual([PI, CLAUDE]);
	// Taken as typed: a phone would write `Claude`.
	const command = page.getByLabel('Claude Code command');
	await expect(command).toHaveAttribute('autocapitalize', 'off');
	expect(sent).toEqual(['language', 'reviewSession', 'reviewMinutes', 'reviewMinutes', 'agents']);

	// A token waits for its button.
	await page.goto('/?section=forgejo');
	page.on('dialog', (d) => void d.accept());
	await page.getByRole('button', { name: 'Sign out' }).tap();
	await expect(page.getByTestId('auth')).toHaveText('Not signed in');
	const token = page.getByLabel(/access token/);
	await token.fill(TOKEN);
	await token.blur();
	await page.waitForTimeout(700);
	await expect(page.getByTestId('auth')).toHaveText('Not signed in');
	await page.getByRole('button', { name: 'Sign in' }).tap();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
	await expect(token).toHaveValue('');
	// The keyboard's Enter is the button.
	await page.getByRole('button', { name: 'Sign out' }).tap();
	await expect(page.getByTestId('auth')).toHaveText('Not signed in');
	await token.fill(TOKEN);
	await token.press('Enter');
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');

	// Browser access: a generated password shows until its section is left.
	await page.goto('/settings');
	const access = listed(page).filter({ hasText: 'Browser access' });
	await access.tap();
	await page.getByRole('button', { name: 'Generate' }).tap();
	await expect(page.getByTestId('generated-password')).toHaveText(/^([a-z2-9]{5}-){4}[a-z2-9]{5}$/);
	await fits(page, 'a generated password');
	await back(page).tap();
	await access.tap();
	await expect(page.getByLabel('New password')).toHaveValue('');
	await expect(page.getByTestId('generated-password')).toHaveCount(0);
});

test("the size of text is this phone's own", async ({ page, browser, baseURL }) => {
	// The size the page has as its first content comes, before anything of it is painted.
	await page.addInitScript(() => {
		new MutationObserver((_, seen) => {
			if (!document.querySelector('main')) return;
			(window as unknown as { first: string }).first = document.documentElement.style.zoom;
			seen.disconnect();
		}).observe(document, { subtree: true, childList: true });
	});
	const size = page.getByLabel('Size of text and controls');
	const high = async () => (await back(page).boundingBox())!.height;
	await page.goto('/?section=appearance');
	await expect(size).toHaveValue('100');
	const before = await high();
	await size.selectOption({ label: '125%' });
	await expect.poll(high).toBeCloseTo(before * 1.25, 0);
	await fits(page, 'Appearance at 125%');

	await page.reload();
	await expect(size).toHaveValue('125');
	expect(await page.evaluate(() => (window as unknown as { first: string }).first)).toBe('1.25');
	expect(await high()).toBeCloseTo(before * 1.25, 0);

	// The frame still ends where the screen does, the tabs on it.
	const tabs = page.getByRole('navigation', { name: 'Main' });
	const { width, height } = page.viewportSize()!;
	for (const url of ['/more', '/issues', '/sessions']) {
		await page.goto(url);
		const box = (await tabs.boundingBox())!;
		expect(Math.abs(box.y + box.height - height), `${url}: the tabs end at ${box.y + box.height}`).toBeLessThan(1);
		expect(Math.abs(box.width - width), url).toBeLessThan(1);
		await fits(page, `${url} at 125%`);
	}
	await page.goto('/more');
	await page.getByRole('button', { name: /Assistant mode/ }).tap();
	await fits(page, 'a sheet at 125%');
	// The keyboard covers the window's px, not the page's: the sheet ends where it starts.
	await keyboard(page, 300);
	const sheet = page.getByRole('dialog', { name: 'Mode' });
	await expect.poll(async () => { const box = (await sheet.boundingBox())!; return box.y + box.height; }).toBeCloseTo(height - 300, 0);
	await keyboard(page, 0);

	// A terminal has its own size: the page's changes nothing in it, and it fits.
	const { path } = await ok(page, 'LocalService/AddRepo', { path: repo() });
	const shell = await start(page, path, { kind: 'shell' });
	const line = page.locator('.xterm-rows > div').first();
	const terminal = async () => {
		await page.goto(`/local/terminal?id=${shell}`);
		await expect(line).toBeVisible();
		await page.waitForTimeout(500);
		return { line: (await line.boundingBox())!.height, screen: (await page.locator('.xterm-screen').boundingBox())! };
	};
	const large = await terminal();
	expect(large.screen.x + large.screen.width).toBeLessThanOrEqual(width);
	expect(large.screen.y + large.screen.height).toBeLessThanOrEqual(height);

	// Smaller, a field's text is still 16 px on the screen: an iPhone zooms the page for less.
	await page.goto('/?section=appearance');
	await size.selectOption({ label: '90%' });
	await page.goto('/?section=terminals');
	const command = page.getByLabel('Claude Code command');
	await expect(command).toBeEnabled();
	await expect.poll(high).toBeCloseTo(before * 0.9, 0);
	expect(await command.evaluate((e) => parseFloat(getComputedStyle(e).fontSize) * 0.9)).toBeGreaterThanOrEqual(15.99);
	await page.goto('/?section=appearance');
	await size.selectOption({ label: '100%' });
	expect((await terminal()).line).toBeCloseTo(large.line, 0);

	// Kept here: another phone, and a computer's window here, have their own.
	await page.goto('/?section=appearance');
	await size.selectOption({ label: '110%' });
	const other = await browser.newContext({ ...devices['iPhone 15'], baseURL, storageState: { cookies: await page.context().cookies(), origins: [] } });
	const there = await other.newPage();
	await there.goto('/?section=appearance');
	await expect(there.getByLabel('Size of text and controls')).toHaveValue('100');
	await other.close();
	await onComputer(page, async () => {
		await expect(page.getByRole('link', { name: 'Adapters', exact: true })).toBeVisible();
		await expect(page.getByRole('link', { name: 'Appearance', exact: true })).toHaveCount(0);
		expect(await page.evaluate(() => document.documentElement.style.zoom)).toBe('');
	});
	await api(page, 'TerminalService/StopAllTerminals', {});
});
