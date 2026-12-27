import { expect, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';

test('page talks to the service: unary call, event stream, saved setting', async ({ page }) => {
	// Settings shows one section at a time; the server's readouts are in Diagnostics.
	await page.goto('/?section=diagnostics');
	await expect(page.getByTestId('status')).toHaveText('ok');

	const tick = page.getByTestId('tick');
	await expect(tick).not.toHaveText('0');
	const first = Number(await tick.textContent());
	await expect.poll(async () => Number(await tick.textContent())).toBeGreaterThan(first);

	await page.getByRole('link', { name: 'Forgejo', exact: true }).click();
	await page.getByLabel('Forgejo base URL').fill('https://forge.example');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');

	await page.reload();
	await expect(page.getByLabel('Forgejo base URL')).toHaveValue('https://forge.example');
});

// A browser allows six connections per host and each open stream holds one, so the app-wide failed banner polls Check
// instead of holding the health stream; only the tick in Settings › Diagnostics reads it (Guide and review together choked the UI).
test('the failed banner polls Check, and only Settings › Diagnostics holds the health stream', async ({ page }) => {
	let watches = 0;
	page.on('request', (r) => {
		if (r.url().includes('HealthService/Watch')) watches++;
	});
	await page.route('**/api/anvil.v1.HealthService/Check', (route) =>
		route.fulfill({ json: { status: 'failed', version: '0', failed: 'reached max restart intensity' } })
	);
	await page.goto('/queue');
	await expect(page.getByTestId('server-failed')).toContainText('reached max restart intensity');
	// Longer than a poll: still no stream away from Diagnostics.
	await page.waitForTimeout(6000);
	expect(watches).toBe(0);

	// A restarted Anvil answers ok: the next poll clears the banner.
	await page.unroute('**/api/anvil.v1.HealthService/Check');
	await expect(page.getByTestId('server-failed')).toHaveCount(0, { timeout: 10_000 });

	await page.goto('/?section=diagnostics');
	await expect(page.getByTestId('tick')).not.toHaveText('0');
	expect(watches).toBeGreaterThan(0);
});

// Screens behind deep URLs arrive in later groups; here the server must answer them with the app shell.
test('deep URLs get the app shell', async ({ request }) => {
	const res = await request.get('/pr/owner/repo/1');
	expect(res.status()).toBe(200);
	expect(res.headers()['content-type']).toContain('text/html');
	expect(await res.text()).toContain('/_app/');
});

// model-settings-flow and the failed-save check (donor browser checks): the model and its thinking level are saved
// together; a stored model pi no longer lists still shows; a save the server refuses says so and keeps what was typed.
test('a page that does not exist shows the error page in the shell, with Reload and the inbox', async ({ page }) => {
	await page.goto('/no-such-page');
	const err = page.getByTestId('error-page');
	await expect(err.getByRole('heading', { name: 'No page here' })).toBeVisible();
	await expect(err).toContainText('/no-such-page');
	await expect(err.getByRole('button', { name: 'Reload' })).toBeVisible();
	await expect(err.getByRole('link', { name: 'Go to the inbox' })).toHaveAttribute('href', '/inbox');
	await expect(page.getByRole('navigation', { name: 'Anvil' })).toBeVisible();
});

test('model and thinking save together, a model pi no longer has still shows, a refused save keeps the form', async ({ page }) => {
	await page.goto('/?section=ai');
	await expect(combobox(page, 'Model')).toBeEnabled();
	await choose(page, 'Model', /· local\/fast$/);
	await choose(page, 'Thinking', 'high');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.reload();
	await expect(combobox(page, 'Model')).toContainText('local/fast');
	await expect(combobox(page, 'Thinking')).toHaveText('high');

	// The stored model is one models.json no longer has.
	await page.route('**/api/anvil.v1.SettingsService/GetSettings', async (route) => {
		const body = await (await route.fetch()).json();
		body.settings.ai = { model: 'gone/old', thinking: 'high' };
		await route.fulfill({ json: body });
	});
	await page.reload();
	await expect(combobox(page, 'Model')).toHaveText('gone/old · not in models.json');
	await page.unroute('**/api/anvil.v1.SettingsService/GetSettings');

	await page.reload();
	await page.route('**/api/anvil.v1.SettingsService/UpdateSettings', (route) =>
		route.fulfill({ status: 500, json: { code: 'internal', message: 'disk full' } })
	);
	await expect(combobox(page, 'Model')).toBeEnabled();
	await page.getByRole('link', { name: 'Forgejo', exact: true }).click();
	await page.getByLabel(/Hide PRs not updated for/).fill('7');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toContainText('Not saved:');
	await expect(page.getByRole('status')).toContainText('disk full');
	await expect(page.getByLabel(/Hide PRs not updated for/)).toHaveValue('7');
	await page.unroute('**/api/anvil.v1.SettingsService/UpdateSettings');

	// Back to the defaults the other specs expect.
	await page.goto('/?section=ai');
	await choose(page, 'Model', "pi's first model");
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
});

test('review sessions run pi by default, and Claude Code with a model once saved', async ({ page }) => {
	await page.goto('/?section=ai');
	await expect(combobox(page, 'Review sessions run')).toHaveText('pi');
	await choose(page, 'Review sessions run', 'Claude Code');
	await page.getByLabel('Review session model').fill('opus');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
	await page.reload();
	await expect(combobox(page, 'Review sessions run')).toHaveText('Claude Code');
	await expect(page.getByLabel('Review session model')).toHaveValue('opus');

	// Back to the default the other specs expect.
	await choose(page, 'Review sessions run', 'pi');
	await page.getByLabel('Review session model').fill('');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');
});
