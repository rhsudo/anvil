// Settings save as they change: what is sent and when, two pages open at once, a refused value, and what still has a
// button of its own.
import { expect, test } from './anvil.ts';
import type { Page } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { choose, combobox } from './combobox.ts';
import { api, settingsSaved } from './goal.ts';

const TOKEN = 'e2e-token-settings';

// A Forgejo that accepts one token.
let forgejo: Server;
let forgejoUrl = '';
test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		res.setHeader('content-type', 'application/json');
		if (req.url?.startsWith('/api/v1/version')) return res.end('{"version":"11.0.1"}');
		if (req.url?.startsWith('/api/v1/user') && req.headers.authorization === `token ${TOKEN}`) return res.end('{"login":"reviewer"}');
		res.statusCode = 401;
		res.end('{"message":"user does not exist"}');
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	forgejoUrl = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});
test.afterAll(() => forgejo.close());

const stored = async (page: Page) => (await (await api(page, 'SettingsService/GetSettings', {})).json()).settings;
const saves = (page: Page) => page.getByTestId('saves');
const section = (page: Page, name: string) => page.getByRole('navigation', { name: 'Settings sections' }).getByRole('link', { name, exact: true });

/** What the page asked Anvil to change, in order: the call's field. */
function changes(page: Page) {
	const sent: string[] = [];
	page.on('request', (r) => {
		if (/SettingsService\/(ChangeSetting|UpdateSettings)$/.test(r.url())) sent.push(...Object.keys(r.postDataJSON() as object));
	});
	return sent;
}

test('a switch, a pick and a text field save by themselves', async ({ page }) => {
	const sent = changes(page);
	await page.goto('/?section=code-intelligence');
	const rust = page.getByRole('switch', { name: 'Rust', exact: true });
	await expect(rust).toBeEnabled();
	await expect(page.getByRole('button', { name: 'Save', exact: true })).toHaveCount(0);
	await rust.click();
	await expect(saves(page)).toHaveText('Saved');
	expect((await stored(page)).codeIntelligence.disabledLanguages).toEqual(['rust']);

	await section(page, 'AI').click();
	await choose(page, 'Review sessions run', 'Claude Code');
	await settingsSaved(page);
	expect((await stored(page)).reviewSession.kind).toBe('AGENT_KIND_CLAUDE');

	// Typing sends nothing; leaving the field does, and it says so there.
	const minutes = page.getByLabel('Review time limit (minutes)');
	await minutes.fill('45');
	expect(sent).toEqual(['language', 'reviewSession']);
	await minutes.blur();
	await expect(minutes.locator('..')).toContainText('Saved');
	await expect(saves(page)).toHaveText('Saved');
	expect((await stored(page)).reviewLimit.minutes).toBe(45);

	// Enter saves too, and leaving the field after it sends nothing more.
	await section(page, 'Terminals').click();
	const command = page.getByLabel('Claude Code command');
	await command.fill('claude --verbose');
	await command.press('Enter');
	await settingsSaved(page);
	expect((await stored(page)).terminals.claudeCommand).toBe('claude --verbose');
	expect(sent).toEqual(['language', 'reviewSession', 'reviewMinutes', 'claudeCommand']);

	await page.reload();
	await expect(command).toHaveValue('claude --verbose');
	await section(page, 'Code intelligence').click();
	await expect(rust).not.toBeChecked();
});

test("two open pages never undo each other's settings", async ({ page, context }) => {
	const other = await context.newPage();
	for (const p of [page, other]) {
		await p.goto('/?section=terminals');
		await expect(p.getByRole('button', { name: 'Add agent' })).toBeEnabled();
	}
	const before = await stored(page);

	// Each changes one setting, while it shows the other's old value.
	await page.getByLabel('Claude Code command').fill('claude --mine');
	await settingsSaved(page);
	await other.getByLabel('pi command').fill('pi --theirs');
	await settingsSaved(other);
	const after = await stored(page);
	expect(after).toEqual({ ...before, terminals: { claudeCommand: 'claude --mine', piCommand: 'pi --theirs' } });

	// A model goes with its thinking level.
	const sent: object[] = [];
	page.on('request', (r) => {
		if (r.url().endsWith('/ChangeSetting')) sent.push(r.postDataJSON() as object);
	});
	await section(page, 'AI').click();
	await expect(combobox(page, 'Model')).toBeEnabled();
	await choose(page, 'Model', /· local\/fast$/);
	await choose(page, 'Thinking', 'high');
	await settingsSaved(page);
	expect(sent.at(-1)).toEqual({ ai: { model: 'local/fast', thinking: 'high' } });

	// The agents are one list: the page that has an old one shows the new one and overwrites nothing.
	await section(page, 'Terminals').click();
	await page.getByRole('button', { name: 'Add agent' }).click();
	await page.getByLabel('Agent 1 model').fill('opus');
	await settingsSaved(page);
	await expect(other.getByTestId('agent')).toHaveCount(0);
	await choose(other, 'Point of contact', 'pi');
	await expect(other.getByRole('alert')).toContainText('changed elsewhere');
	await expect(other.getByLabel('Agent 1 model')).toHaveValue('opus');
	await expect(combobox(other, 'Point of contact')).toHaveText('None: I answer');
	expect((await stored(page)).agents).toEqual({ agents: [{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' }] });

	// On the list it shows now, its next change stands.
	await choose(other, 'Point of contact', 'pi');
	await settingsSaved(other);
	expect((await stored(page)).agents).toEqual({ agents: [{ kind: 'AGENT_KIND_CLAUDE', model: 'opus' }], contact: 'AGENT_KIND_PI' });
});

test('a refused value stays in its field, and a new Forgejo address asks first', async ({ page }) => {
	await page.goto('/?section=forgejo');
	const watched = page.getByLabel('Watched repositories');
	await expect(watched).toBeEnabled();
	await watched.fill('rh/anvil\nnonsense');
	await watched.blur();
	await expect(page.getByRole('alert')).toContainText('Not saved: Watched repositories are written owner/name');
	await expect(watched).toHaveValue('rh/anvil\nnonsense');
	expect((await stored(page)).watchedRepos ?? []).toEqual([]);
	// Still there after a look at another section; corrected, it is saved and the reason goes.
	await section(page, 'Job logs').click();
	await section(page, 'Forgejo').click();
	await expect(watched).toHaveValue('rh/anvil\nnonsense');
	await watched.fill('rh/anvil');
	await settingsSaved(page);
	await expect(page.getByRole('alert')).toHaveCount(0);
	expect((await stored(page)).watchedRepos).toEqual(['rh/anvil']);

	// An emptied number that has no default is no 0: that would keep every PR.
	const days = page.getByLabel(/Hide PRs not updated for/);
	await days.fill('');
	await days.blur();
	await expect(page.getByRole('alert')).toContainText('Type a whole number');
	expect((await stored(page)).prInactivityDays).toBe(30);

	const asked: string[] = [];
	let accept = false;
	page.on('dialog', (d) => {
		asked.push(d.message());
		void (accept ? d.accept() : d.dismiss());
	});
	const address = page.getByLabel('Forgejo base URL');
	const auth = page.getByTestId('auth');
	await address.fill(forgejoUrl);
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(auth).toContainText('Signed in as reviewer');
	expect(asked).toEqual([]);

	const other = forgejoUrl.replace('127.0.0.1', 'localhost');
	await address.fill(other);
	await address.blur();
	expect(asked).toHaveLength(1);
	expect(asked[0]).toContain('signs you out of Forgejo');
	await expect(address).toHaveValue(forgejoUrl);
	expect((await stored(page)).forgejoBaseUrl).toBe(forgejoUrl);
	await expect(auth).toContainText('Signed in as reviewer');

	accept = true;
	await address.fill(other);
	await settingsSaved(page);
	expect(asked).toHaveLength(2);
	await expect(auth).toHaveText('Not signed in');
	expect((await stored(page)).forgejoBaseUrl).toBe(other);
});

test('a token waits for its button', async ({ page }) => {
	const calls: string[] = [];
	page.on('request', (r) => {
		if (/\/(ChangeSetting|SetToken)$/.test(r.url())) calls.push(r.url().split('/').pop()!);
	});
	await page.goto('/?section=forgejo');
	const address = page.getByLabel('Forgejo base URL');
	await expect(address).toBeEnabled();
	await address.fill(forgejoUrl);
	await settingsSaved(page);
	const token = page.getByLabel(/access token/);
	await token.fill(TOKEN);
	await token.blur();
	await section(page, 'Job logs').click();
	await section(page, 'Forgejo').click();
	// As long as a save takes: another one, made after leaving the token's field, has come and gone.
	await page.getByLabel(/Hide PRs not updated for/).fill('29');
	await settingsSaved(page);
	expect(calls).toEqual(['ChangeSetting', 'ChangeSetting']);
	await expect(page.getByTestId('auth')).toHaveText('Not signed in');
	await expect(token).toHaveValue(TOKEN);

	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as reviewer');
	expect(calls.at(-1)).toBe('SetToken');
	expect(await page.content()).not.toContain(TOKEN);
});

test("settings that can't be read show why, with no field to change", async ({ page }) => {
	await page.route('**/anvil.v1.SettingsService/GetSettings', (route) => route.fulfill({ status: 500, json: { code: 'internal', message: 'disk full' } }));
	await page.goto('/?section=forgejo');
	await expect(page.getByRole('alert')).toContainText("couldn't be read: disk full");
	await expect(page.getByRole('main').getByRole('textbox')).toHaveCount(0);
	await section(page, 'Code intelligence').click();
	await expect(page.getByRole('switch')).toHaveCount(0);
	await section(page, 'Projects').click();
	await expect(page.getByLabel('Project name')).toBeVisible();
});
