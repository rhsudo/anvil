import { expect, test } from '@playwright/test';

// A chat with pi (the fake one, replaying a recorded reply): it streams in as a chat, a message while pi answers
// steers the reply, a reload keeps the chat, Stop ends a slow reply, and a failing pi shows why.
test('a chat streams, steers, survives a reload, stops, and shows a failure', async ({ page }) => {
	await page.goto('/chat');
	await expect(page.getByRole('combobox', { name: 'Model' })).toContainText('local/fast');
	await expect(page).toHaveURL(/[?&]chat=chat-/);
	const message = page.getByLabel('Message');
	const turns = page.getByTestId('turn');

	await message.fill('What is a pull request?');
	await message.press('Enter');
	await expect(turns.first()).toHaveAttribute('data-role', 'user');
	const reply = turns.nth(1);
	await expect(reply).toHaveAttribute('data-state', 'done');
	// Rendered markdown, not JSONL; the thinking folded away.
	await expect(reply.getByTestId('answer').locator('.anvil-markdown p')).toContainText('pull request');
	await expect(reply.getByText('Thinking', { exact: true })).toBeVisible();
	await expect(reply.getByTestId('thinking')).toBeHidden();
	await expect(page.getByText('"type"')).toHaveCount(0);

	// While pi answers slowly, a message steers the reply: queued, then taken in as the next user turn.
	await message.fill('Answer slowly, please.');
	await message.press('Enter');
	await expect(page.getByRole('button', { name: 'Steer' })).toBeVisible();
	await message.fill('Shorter, please.');
	await message.press('Enter');
	await expect(page.getByTestId('queue')).toContainText('Steers the reply next · Shorter, please.');
	await expect(turns.filter({ hasText: 'Shorter, please.' })).toHaveAttribute('data-role', 'user', { timeout: 15_000 });
	await expect(page.getByRole('button', { name: 'Send' })).toBeVisible({ timeout: 15_000 });

	// A reload reopens the same chat from pi's saved session.
	const url = page.url();
	await page.reload();
	await expect(page).toHaveURL(url);
	await expect(turns.filter({ hasText: 'Shorter, please.' })).toHaveCount(1);
	await expect(turns.first()).toContainText('What is a pull request?');
	await expect(turns.nth(1).locator('.anvil-markdown p')).toContainText('pull request');

	// Stop during a slow reply: the reply says so and Send comes back; the chat continues after it.
	await message.fill('Answer slowly again.');
	await message.press('Enter');
	// Meanwhile the status bar's model menu links the running call back to this chat.
	const id = new URL(page.url()).searchParams.get('chat') ?? '';
	await page.getByTestId('model-queue').click();
	await expect(page.getByRole('menuitem', { name: /^Chat · / })).toHaveAttribute('href', `/chat?chat=${encodeURIComponent(id)}`);
	await page.keyboard.press('Escape');
	await page.getByRole('button', { name: 'Stop' }).click();
	await expect(turns.last()).toHaveAttribute('data-state', 'stopped');
	await expect(turns.last().getByText('Answer stopped.')).toBeVisible();
	await message.fill('And now?');
	await message.press('Enter');
	await expect(turns.last()).toHaveAttribute('data-state', 'done');

	// pi failing mid-reply: its own message, inline; the next message starts pi again.
	await message.fill('please exit 1');
	await message.press('Enter');
	await expect(turns.last().getByRole('alert')).toContainText('model endpoint refused the request');
	await message.fill('Still there?');
	await message.press('Enter');
	await expect(turns.last()).toHaveAttribute('data-state', 'done');
});
