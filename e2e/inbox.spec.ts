import { typeIn } from './editor.ts';
import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// The inbox (goals/sessions-message-each-other-through-anvi): threads per repository where the reader and agent
// sessions write (group 1), and what reaches a tagged session (group 2). The agent's side is the fake CLI calling Anvil's inbox tools through its MCP relay, as a real
// CLI does.

const fake = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;
const api = (page: Page, method: string, data: object) => page.request.post(`/api/anvil.v1.${method}`, { data });

function repo(): string {
	const dir = scratch('inbox-');
	execFileSync('git', ['init', '-q'], { cwd: dir });
	return dir;
}

async function setCommands(page: Page, command: string) {
	await page.goto('/?section=terminals');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
}

/** Has session `id` call an Anvil tool from its terminal; resolves once the answer is on its screen. */
async function agentCalls(page: Page, id: string, name: string, args: object, answer: string | RegExp) {
	await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
	const screen = page.getByTestId('terminal').locator('.xterm-rows');
	await expect(screen).toContainText('--session-id');
	await page.getByTestId('terminal').click();
	await page.keyboard.type(`tool ${name} ${JSON.stringify(args)}`);
	await page.keyboard.press('Enter');
	await expect(screen).toContainText(answer);
}

test('threads: the reader and a session write, tag, answer and release, filtered by repository', async ({ page }) => {
	const [dir, other] = [repo(), repo()];
	const sessions: string[] = [];
	await setCommands(page, fake);
	try {
		for (const path of [dir, other]) expect((await api(page, 'LocalService/AddRepo', { path })).ok()).toBe(true);
		for (const prompt of ['inbox-alpha', 'inbox-beta']) {
			const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt, purpose: '' });
			expect(r.ok()).toBe(true);
			sessions.push((await r.json()).session.id);
		}
		const [alpha] = sessions;

		// The reader starts a thread and tags a running session; the tag list offers running sessions only.
		await page.goto('/inbox?new');
		await page.getByLabel("New thread's repository").selectOption({ label: basename(dir) });
		await page.getByLabel('Subject').fill('Flaky spec');
		await typeIn(page, page, 'Message', 'Look at **this**.');
		const tagging = page.getByRole('group', { name: 'Tag sessions' });
		await expect(tagging.getByRole('button', { name: '@inbox-beta' })).toBeVisible();
		await tagging.getByRole('button', { name: '@inbox-alpha' }).click();
		await page.getByRole('button', { name: 'Start thread' }).click();
		await expect(page).toHaveURL(/thread=/);
		const thread = new URL(page.url()).searchParams.get('thread')!;
		const messages = page.getByTestId('inbox-message');
		await expect(messages.first()).toContainText('You');
		await expect(messages.first().locator('strong')).toHaveText('this');
		await expect(messages.first()).toContainText('@inbox-alpha (waiting)');

		// The session answers with a question: the thread waits for the reader, and the badge says so.
		const question = { id: 'q1', prompt: 'Retry or skip?', options: [{ id: 'retry', label: 'Retry' }, { id: 'skip', label: 'Skip' }] };
		await agentCalls(page, alpha, 'inbox_send', { thread, body: 'Found it.', questions: [question] }, 'answer: Sent: message');
		const inboxLink = page.getByRole('link', { name: /^Inbox/ });
		await expect(inboxLink).toContainText('1');
		await inboxLink.click();
		await page.getByTestId('inbox-thread').filter({ hasText: 'Flaky spec' }).click();
		await expect(messages.nth(1).getByRole('link', { name: 'inbox-alpha' })).toBeVisible();

		// Filtered by repository: another repository's thread is hidden.
		expect((await api(page, 'InboxService/StartThread', { repo: other, subject: 'Elsewhere', body: 'Hi', tags: [] })).ok()).toBe(true);
		const threads = page.getByTestId('inbox-thread');
		await expect(threads.filter({ hasText: 'Elsewhere' })).toBeVisible();
		await page.getByLabel('Repository', { exact: true }).selectOption({ label: basename(dir) });
		await expect(threads.filter({ hasText: 'Elsewhere' })).toHaveCount(0);
		await expect(threads.filter({ hasText: 'Flaky spec' })).toBeVisible();

		// The reader answers: the answer goes back to the session as a message tagged to it.
		await messages.nth(1).getByRole('button', { name: 'Skip' }).click();
		await messages.nth(1).getByRole('button', { name: 'Answer' }).click();
		await expect(messages.nth(2)).toContainText('Retry or skip?: Skip');
		await expect(messages.nth(2)).toContainText('@inbox-alpha (waiting)');
		await expect(inboxLink).not.toContainText('1');

		// Past three agent messages since the reader wrote, the next is held until the reader lets it through.
		for (const n of [1, 2, 3]) await agentCalls(page, alpha, 'inbox_send', { thread, body: `Note ${n}.` }, `Sent: message`);
		await agentCalls(page, alpha, 'inbox_send', { thread, body: 'Note 4.' }, "waits for the reader's OK");
		await page.goto(`/inbox?thread=${thread}`);
		const held = messages.filter({ hasText: 'Note 4.' });
		await expect(held).toContainText('Held');
		await held.getByRole('button', { name: 'Let it through' }).click();
		await expect(held).not.toContainText('Held');

		// The reader writes last, so nothing is left waiting for the specs after this one.
		await typeIn(page, page, 'Message', 'Thanks.');
		await page.getByRole('button', { name: 'Send' }).click();
		await expect(messages.last()).toContainText('Thanks.');
		await expect(inboxLink).not.toContainText(/\d/);
	} finally {
		await page.getByLabel('Repository', { exact: true }).selectOption('').catch(() => {});
		await api(page, 'TerminalService/StopAllTerminals', {});
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		for (const path of [dir, other]) await api(page, 'LocalService/RemoveRepo', { path });
		await setCommands(page, '');
	}
});

test('delivery: a tagged working session gets the message through its hook and replies in the thread', async ({ page }) => {
	const dir = repo();
	let session = '';
	await setCommands(page, fake);
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: 'inbox-gamma', purpose: '' });
		expect(r.ok()).toBe(true);
		session = (await r.json()).session.id;

		await page.goto('/inbox?new');
		await page.getByLabel("New thread's repository").selectOption({ label: basename(dir) });
		await page.getByLabel('Subject').fill('Handover');
		await typeIn(page, page, 'Message', 'Use the staging database.');
		await page.getByRole('group', { name: 'Tag sessions' }).getByRole('button', { name: '@inbox-gamma' }).click();
		await page.getByRole('button', { name: 'Start thread' }).click();
		await expect(page).toHaveURL(/thread=/);
		const thread = new URL(page.url()).searchParams.get('thread')!;

		// Working: after its next tool, Claude Code's hook hands the message over as context.
		await page.goto(`/local/terminal?id=${encodeURIComponent(session)}`);
		const screen = page.getByTestId('terminal').locator('.xterm-rows');
		await expect(screen).toContainText('--session-id');
		await page.getByTestId('terminal').click();
		await page.keyboard.type('posttool');
		await page.keyboard.press('Enter');
		await expect(screen).toContainText('The reader wrote');
		await expect(screen).toContainText('Use the staging database.');

		// The session replies in the thread; the reader sees the tag delivered and the reply.
		await page.keyboard.type(`tool inbox_send ${JSON.stringify({ thread, body: 'Switched to staging.' })}`);
		await page.keyboard.press('Enter');
		await expect(screen).toContainText('answer: Sent: message');
		await page.goto(`/inbox?thread=${thread}`);
		const messages = page.getByTestId('inbox-message');
		await expect(messages.first()).toContainText('@inbox-gamma (delivered)');
		await expect(messages.nth(1)).toContainText('Switched to staging.');
		await expect(messages.nth(1).getByRole('link', { name: 'inbox-gamma' })).toBeVisible();

		// The reader writes last, so nothing is left waiting for the specs after this one.
		await typeIn(page, page, 'Message', 'Thanks.');
		await page.getByRole('button', { name: 'Send' }).click();
		await expect(messages.last()).toContainText('Thanks.');
	} finally {
		await api(page, 'TerminalService/StopAllTerminals', {});
		if (session) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: session })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});
