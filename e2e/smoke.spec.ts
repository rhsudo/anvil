import { expect, test } from '@playwright/test';

test('page talks to the service: unary call, event stream, saved setting', async ({ page }) => {
	await page.goto('/');
	await expect(page.getByTestId('status')).toHaveText('ok');

	const tick = page.getByTestId('tick');
	await expect(tick).not.toHaveText('0');
	const first = Number(await tick.textContent());
	await expect.poll(async () => Number(await tick.textContent())).toBeGreaterThan(first);

	await page.getByLabel('Forgejo base URL').fill('https://forge.example');
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status')).toHaveText('Saved');

	await page.reload();
	await expect(page.getByLabel('Forgejo base URL')).toHaveValue('https://forge.example');
});

// Screens behind deep URLs arrive in later groups; here the server must answer them with the app shell.
test('deep URLs get the app shell', async ({ request }) => {
	const res = await request.get('/pr/owner/repo/1');
	expect(res.status()).toBe(200);
	expect(res.headers()['content-type']).toContain('text/html');
	expect(await res.text()).toContain('/_app/');
});
