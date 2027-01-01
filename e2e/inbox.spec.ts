import { editorText, typeIn } from './editor.ts';
import { expect, test } from './anvil.ts';
import { choose } from './combobox.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { DatabaseSync } from 'node:sqlite';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';
import { settingsSaved } from './goal.ts';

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
	await settingsSaved(page);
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

// First: the badge counts from none.
test('notice: Anvil is its author, with no session to open, and one that asks counts in the badge until it is settled', async ({ page }) => {
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	const started = await api(page, 'InboxService/StartThread', { repo: dir, subject: "Fix main's CI", body: 'Anvil filed a bug.', tags: [] });
	const thread: string = (await started.json()).threadId;
	// As `Inbox::notice` stores one: no RPC posts as Anvil.
	const write = (sql: string, ...values: string[]) => {
		const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
		try {
			db.prepare(sql).run(...values);
		} finally {
			db.close();
		}
	};
	write("UPDATE inbox_messages SET author = 'anvil', author_name = 'Anvil', sender = 'Anvil' WHERE thread_id = ?", thread);
	write("UPDATE inbox_threads SET settles = 'branch', settles_on = 'o/r:notice' WHERE id = ?", thread);
	// Any write publishes the inbox again.
	const publish = (subject: string) => api(page, 'InboxService/StartThread', { repo: dir, subject, body: 'Hi', tags: [] });
	await publish('Another');

	await page.goto(`/inbox?thread=${thread}`);
	const message = page.getByTestId('inbox-message');
	await expect(message).toContainText('Anvil');
	await expect(message).not.toContainText('You');
	await expect(message.getByRole('link')).toHaveCount(0);
	const inboxLink = page.getByRole('link', { name: /^Inbox/ });
	await expect(inboxLink).toContainText('1');

	write(
		"INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES (0, 'system', 'forgejo', 'ci', 'o/r:notice', 'base_ci', 'null', ?)",
		JSON.stringify({ state: 'passed' })
	);
	await publish('One more');
	await expect(inboxLink).not.toContainText(/\d/);
	await expect(page.getByTestId('inbox-thread').filter({ hasText: "Fix main's CI" })).toHaveCount(0);
});

// A link may be older than its answer (a notification tapped late): each kind of thing says that it no longer waits.
test('a link to something already answered says so, for each kind of thing', async ({ page }) => {
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	const words = {
		'thread=gone': 'That thread is no longer here.',
		'proposal=gone': 'Decided: that proposal no longer waits for you.',
		'step=gone+1.1': 'Ticked: that step no longer waits for you.',
		'ci=o%2Fr%3Amain': 'CI is green there again: nothing waits for you.'
	};
	for (const size of [{ width: 1280, height: 720 }, { width: 393, height: 659 }]) {
		await page.setViewportSize(size);
		for (const [query, says] of Object.entries(words)) {
			await page.goto(`/inbox?${query}`);
			await expect(page.getByText(says, { exact: true })).toBeVisible();
		}
	}

	// A thread still shows: it says that it is answered, or closed, and nothing while it waits or never did.
	const settled = page.getByTestId('inbox-settled');
	const threadId = (await (await api(page, 'InboxService/StartThread', { repo: dir, subject: 'Which branch?', body: 'Hi', tags: [] })).json()).threadId as string;
	await page.goto(`/inbox?thread=${threadId}`);
	await expect(page.getByTestId('inbox-message')).toHaveCount(1);
	await expect(settled).toHaveCount(0);
	const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
	db.prepare("UPDATE inbox_messages SET author = 'anvil', author_name = 'Anvil', sender = 'Anvil' WHERE thread_id = ?").run(threadId);
	db.prepare("UPDATE inbox_threads SET settles = 'branch', settles_on = 'o/r:settled' WHERE id = ?").run(threadId);
	db.close();
	expect((await api(page, 'InboxService/StartThread', { repo: dir, subject: 'Another', body: 'Hi', tags: [] })).ok()).toBe(true);
	await expect(page.getByTestId('inbox-message')).toContainText('Anvil');
	await expect(settled).toHaveCount(0);
	expect((await api(page, 'InboxService/SendMessage', { threadId, body: 'main', tags: [] })).ok()).toBe(true);
	await expect(settled).toHaveText('Answered: nothing in this thread waits for you.');
	expect((await api(page, 'InboxService/CloseThread', { threadId })).ok()).toBe(true);
	await expect(settled).toHaveText('Closed: nothing in this thread waits for you.');
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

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
		await choose(page, "New thread's repository", basename(dir));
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
		await choose(page, 'Repository', basename(dir));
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
		await api(page, 'TerminalService/StopAllTerminals', {});
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		for (const path of [dir, other]) await api(page, 'LocalService/RemoveRepo', { path });
		await setCommands(page, '');
		// Last, and not swallowed: a filter that can't be reset is a failure with its own reason (ANVI-204).
		await page.goto('/inbox');
		await choose(page, 'Repository', 'All repositories');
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
		await choose(page, "New thread's repository", basename(dir));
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

test('composer: Send clears the text and the tags, a typed @name tags its session, and a sender shows by its short name', async ({ page }) => {
	const dir = repo();
	let session = '';
	await setCommands(page, fake);
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: '', purpose: 'repo' });
		expect(r.ok()).toBe(true);
		session = (await r.json()).session.id;
		const name = `Repository: ${basename(dir)}`;
		const tagging = page.getByRole('group', { name: 'Tag sessions' });
		const tag = tagging.getByRole('button', { name: `@${name}` });

		// A new thread: the tag typed, not set, still reaches the session; the composer is empty afterwards.
		await page.goto('/inbox?new');
		await choose(page, "New thread's repository", basename(dir));
		await page.getByLabel('Subject').fill('Typed tag');
		await typeIn(page, page, 'Message', `@${name} did you get this?`);
		await page.getByRole('button', { name: 'Start thread' }).click();
		await expect(page).toHaveURL(/thread=/);
		const thread = new URL(page.url()).searchParams.get('thread')!;
		const messages = page.getByTestId('inbox-message');
		await expect(messages.first()).toContainText(`@${name} (waiting)`);
		expect(await editorText(page, 'Message')).toBe('');
		await expect(tag).toHaveAttribute('aria-pressed', 'false');

		// A reply with the tag set: Send clears the text and the tag.
		await typeIn(page, page, 'Message', 'And this one.');
		await tag.click();
		await expect(tag).toHaveAttribute('aria-pressed', 'true');
		await page.getByRole('button', { name: 'Send' }).click();
		await expect(messages.nth(1)).toContainText('And this one.');
		await expect.poll(() => editorText(page, 'Message')).toBe('');
		await expect(tag).toHaveAttribute('aria-pressed', 'false');

		// The session answers: its short name, linked to its terminal.
		await agentCalls(page, session, 'inbox_send', { thread, body: 'Got both.' }, 'answer: Sent: message');
		await page.goto(`/inbox?thread=${thread}`);
		await expect(messages.nth(2).getByRole('link', { name })).toBeVisible();

		// The reader writes last, so nothing is left waiting for the specs after this one.
		await typeIn(page, page, 'Message', 'Thanks.');
		await page.getByRole('button', { name: 'Send' }).click();
		await expect(messages.last()).toContainText('Thanks.');
	} finally {
		// A repository session is a purpose session: Stop all leaves it running, Cancel ends it.
		if (session) await api(page, 'TerminalService/CancelSession', { id: session });
		if (session) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: session })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('a thread the reader started: a session that answers gets every reply, its tag shows so, and the box says when no one does', async ({ page }) => {
	const dir = repo();
	let session = '';
	await setCommands(page, fake);
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: '', purpose: 'repo' });
		expect(r.ok()).toBe(true);
		session = (await r.json()).session.id;
		const name = `Repository: ${basename(dir)}`;
		const { threadId: thread } = await (await api(page, 'InboxService/StartThread', { repo: dir, subject: 'Mine', body: 'Why?', tags: [session] })).json();
		const messages = page.getByTestId('inbox-message');
		const tag = page.getByRole('group', { name: 'Tag sessions' }).getByRole('button', { name: `@${name}` });
		const unheard = page.getByText('No session gets this reply: tag one.');

		// No one has answered: an untagged reply would reach no one, and the box says so until a session is tagged.
		await page.goto(`/inbox?thread=${thread}`);
		await expect(unheard).toBeVisible();
		await tag.click();
		await expect(unheard).toHaveCount(0);
		await tag.click();
		await expect(unheard).toBeVisible();
		await typeIn(page, page, 'Message', `@${name} hello`);
		await expect(unheard).toHaveCount(0);
		await typeIn(page, page, 'Message', 'Fix it.');
		await expect(unheard).toBeVisible();

		// It answers while the thread is open: its tag turns on, and stays on.
		const terminal = await page.context().newPage();
		await agentCalls(terminal, session, 'inbox_send', { thread, body: 'A race.' }, 'answer: Sent: message');
		await terminal.close();
		await expect(messages.nth(1)).toContainText('A race.');
		await expect(tag).toHaveAttribute('aria-pressed', 'true');
		await expect(tag).toHaveAttribute('title', `${name} gets every reply here`);
		await expect(unheard).toHaveCount(0);
		// Playwright waits for an enabled button: this one says it is not.
		await tag.click({ force: true });
		await expect(tag).toHaveAttribute('aria-pressed', 'true');
		await page.getByRole('button', { name: 'Send' }).click();
		await expect(messages.nth(2)).toContainText('Fix it.');
		await expect(messages.nth(2)).toContainText(`@${name}`);
		await expect(tag).toHaveAttribute('aria-pressed', 'true');

		// Over, it is told nothing.
		await api(page, 'TerminalService/CancelSession', { id: session });
		await expect(unheard).toBeVisible();
	} finally {
		if (session) await api(page, 'TerminalService/CancelSession', { id: session });
		if (session) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: session })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('close: a closed thread leaves the list and the badge, the Closed filter shows it, and writing in it brings it back', async ({ page }) => {
	const dir = repo();
	let session = '';
	await setCommands(page, fake);
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: 'inbox-close', purpose: '' });
		expect(r.ok()).toBe(true);
		session = (await r.json()).session.id;
		const started = await api(page, 'InboxService/StartThread', { repo: dir, subject: 'Done with this', body: 'Hi', tags: [] });
		const thread: string = (await started.json()).threadId;
		// The session answers last: the thread waits for the reader and counts in the badge.
		await agentCalls(page, session, 'inbox_send', { thread, body: 'Over to you.' }, 'answer: Sent: message');
		const inboxLink = page.getByRole('link', { name: /^Inbox/ });
		await expect(inboxLink).toContainText('1');

		await page.goto(`/inbox?thread=${thread}`);
		const rows = page.getByTestId('inbox-thread').filter({ hasText: 'Done with this' });
		await expect(rows).toHaveCount(1);
		await page.getByRole('button', { name: 'Close', exact: true }).click();
		await expect(rows).toHaveCount(0);
		await expect(inboxLink).not.toContainText(/\d/);
		// Closed, it leaves the screen too.
		await expect(page).toHaveURL(/\/inbox$/);
		await expect(page.getByTestId('inbox-message')).toHaveCount(0);

		// The Closed filter shows it; opened there, it goes from the screen when the filter goes back to open threads.
		const closedFilter = page.getByRole('button', { name: 'Closed', exact: true });
		await closedFilter.click();
		await expect(closedFilter).toHaveAttribute('aria-pressed', 'true');
		await expect(rows).toHaveCount(1);
		await rows.click();
		await expect(page.getByTestId('inbox-message').first()).toBeVisible();
		await closedFilter.click();
		await expect(rows).toHaveCount(0);
		await expect(page.getByTestId('inbox-message')).toHaveCount(0);

		// Someone writes in it (a link opens it, closed or not): it is back in the list.
		await page.goto(`/inbox?thread=${thread}`);
		await typeIn(page, page, 'Message', 'One more thing.');
		await page.getByRole('button', { name: 'Send' }).click();
		await expect(rows).toHaveCount(1);
		await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeVisible();
	} finally {
		await api(page, 'TerminalService/StopAllTerminals', {});
		if (session) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: session })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

test('@ list: typing @ offers the repository session, filtered as typed; arrows and Enter or a click tag it; Escape closes it', async ({ page }) => {
	const [dir, other] = [repo(), repo()];
	let session = '';
	await setCommands(page, fake);
	try {
		for (const path of [dir, other]) expect((await api(page, 'LocalService/AddRepo', { path })).ok()).toBe(true);
		const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: '', purpose: 'repo' });
		expect(r.ok()).toBe(true);
		session = (await r.json()).session.id;
		const name = `Repository: ${basename(dir)}`;
		const list = page.getByRole('listbox', { name: 'Sessions to tag' });
		const option = list.getByRole('option', { name: `@${name}` });
		const tag = page.getByRole('group', { name: 'Tag sessions' }).getByRole('button', { name: `@${name}` });

		await page.goto('/inbox?new');
		// Another repository's thread: its sessions only, so none here.
		await choose(page, "New thread's repository", basename(other));
		await typeIn(page, page, 'Message', '@');
		await expect(list).toHaveCount(0);

		await choose(page, "New thread's repository", basename(dir));
		await typeIn(page, page, 'Message', 'Hi @');
		await expect(option).toHaveAttribute('aria-selected', 'true');
		// Typing filters it.
		await page.keyboard.type('zzz');
		await expect(list).toHaveCount(0);
		for (let i = 0; i < 3; i++) await page.keyboard.press('Backspace');
		await page.keyboard.type('repo');
		await expect(option).toBeVisible();
		// Escape closes it; a new @ opens it again.
		await page.keyboard.press('Escape');
		await expect(list).toHaveCount(0);
		await page.keyboard.type(' @');
		await expect(option).toBeVisible();
		// The arrows move the pick, Enter takes it: the tag is set and its name written, no new line.
		await page.keyboard.press('ArrowDown');
		await expect(option).toHaveAttribute('aria-selected', 'true');
		await page.keyboard.press('Enter');
		await expect(list).toHaveCount(0);
		await expect(tag).toHaveAttribute('aria-pressed', 'true');
		await expect.poll(() => editorText(page, 'Message')).toBe(`Hi @repo @${name} `);

		// A click picks too.
		await tag.click();
		await expect(tag).toHaveAttribute('aria-pressed', 'false');
		await typeIn(page, page, 'Message', '@Rep');
		await option.click();
		await expect(tag).toHaveAttribute('aria-pressed', 'true');
		await expect.poll(() => editorText(page, 'Message')).toBe(`@${name} `);
		// A new @ where the picked one was (the text replaced, as after Send): the list opens again.
		await typeIn(page, page, 'Message', '@');
		await expect(option).toBeVisible();
	} finally {
		if (session) await api(page, 'TerminalService/CancelSession', { id: session });
		if (session) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: session })).ok()).toBe(true);
		for (const path of [dir, other]) await api(page, 'LocalService/RemoveRepo', { path });
		await setCommands(page, '');
	}
});

test('@ list: the pick stays within the list when it shrinks under it (another repository chosen)', async ({ page }) => {
	const [two, one] = [repo(), repo()];
	const started: string[] = [];
	await setCommands(page, fake);
	try {
		for (const path of [two, one]) expect((await api(page, 'LocalService/AddRepo', { path })).ok()).toBe(true);
		// Two sessions in one repository (Claude Code's and pi's), one in the other.
		for (const [kind, cwd] of [['claude', two], ['pi', two], ['claude', one]]) {
			const r = await api(page, 'TerminalService/StartTerminal', { kind, cwd, prompt: '', purpose: 'repo' });
			expect(r.ok()).toBe(true);
			started.push((await r.json()).session.id);
		}
		const list = page.getByRole('listbox', { name: 'Sessions to tag' });
		await page.goto('/inbox?new');
		await choose(page, "New thread's repository", basename(two));
		await typeIn(page, page, 'Message', '@');
		await expect(list.getByRole('option')).toHaveCount(2);
		await page.keyboard.press('ArrowDown');
		await expect(list.getByRole('option').nth(1)).toHaveAttribute('aria-selected', 'true');

		await choose(page, "New thread's repository", basename(one));
		await expect(list.getByRole('option')).toHaveCount(1);
		await expect(list.getByRole('option')).toHaveAttribute('aria-selected', 'true');
		await page.getByTestId('editor').locator('.monaco-editor').click();
		await page.keyboard.press('Enter');
		const name = `Repository: ${basename(one)}`;
		await expect(page.getByRole('group', { name: 'Tag sessions' }).getByRole('button', { name: `@${name}` })).toHaveAttribute('aria-pressed', 'true');
		await expect.poll(() => editorText(page, 'Message')).toBe(`@${name} `);
	} finally {
		for (const id of started) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of started) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		for (const path of [two, one]) await api(page, 'LocalService/RemoveRepo', { path });
		await setCommands(page, '');
	}
});

/** A clock time and its age, as the reader sees them: 9:47 PM · 12m ago. */
const clockAndAge = (age: string) => new RegExp(`\\d{1,2}:\\d{2}(\\s[AP]M)? · ${age} ago`);

test('times: a message shows its clock time and age as text, the list the age alone, and both move on while the page stays open', async ({ page }) => {
	const dir = repo();
	expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
	try {
		const started = await api(page, 'InboxService/StartThread', { repo: dir, subject: 'When was this', body: 'Hi', tags: [] });
		await page.clock.install();
		await page.goto(`/inbox?thread=${(await started.json()).threadId}`);
		const sent = page.getByTestId('inbox-message').locator('time');
		const listed = page.getByTestId('inbox-thread').filter({ hasText: 'When was this' }).locator('time');
		await expect(sent).toHaveText(clockAndAge('\\d+s'));
		await expect(listed).toHaveText(/^\d+s$/);
		await page.clock.fastForward('10:00');
		await expect(sent).toHaveText(clockAndAge('10m'));
		await expect(listed).toHaveText('10m');
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

/** Starts a New issue session in `dir` and has it propose `title`; resolves once the proposal waits. */
async function proposing(page: Page, dir: string, title: string) {
	const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: 'inbox-issue', purpose: 'issue', issueType: 'work' });
	expect(r.ok()).toBe(true);
	const id: string = (await r.json()).session.id;
	await page.goto(`/local/terminal?id=${encodeURIComponent(id)}`);
	const screen = page.getByTestId('terminal').locator('.xterm-rows');
	await expect(screen).toContainText('ready');
	await page.getByTestId('terminal').click();
	await page.keyboard.type(`propose ${title}`);
	await page.keyboard.press('Enter');
	await expect(page.getByRole('region', { name: 'Proposed issue' }).getByTestId('proposal-title')).toHaveText(title);
	return id;
}

test('proposals: a waiting proposal is an inbox row, decided there or beside its terminal', async ({ page }) => {
	const [dir, other] = [repo(), repo()];
	const sessions: string[] = [];
	await setCommands(page, fake);
	try {
		for (const path of [dir, other]) expect((await api(page, 'LocalService/AddRepo', { path })).ok()).toBe(true);
		sessions.push(await proposing(page, dir, 'Inbox first proposal'));

		// The row waits in its repository, not in another's.
		await page.goto('/inbox');
		const rows = page.getByTestId('inbox-proposal');
		await expect(rows).toHaveCount(1);
		await expect(rows).toContainText('Issue: Inbox first proposal');
		await expect(rows).toContainText(basename(dir));
		// Opened, it goes from the screen when another repository is picked.
		await rows.click();
		await expect(page).toHaveURL(/proposal=/);
		await choose(page, 'Repository', basename(other));
		await expect(rows).toHaveCount(0);
		await expect(page).not.toHaveURL(/proposal=/);
		await choose(page, 'Repository', basename(dir));
		await expect(rows).toHaveCount(1);

		// Decided from the row with the same panel as beside the terminal: the row goes, the session has its answer.
		await rows.click();
		await expect(page.getByRole('region', { name: 'Issue: Inbox first proposal', exact: true })).toBeVisible();
		const review = page.getByRole('region', { name: 'Proposed issue' });
		await expect(review.getByTestId('proposal-title')).toHaveText('Inbox first proposal');
		// The panel fills the pane: nothing beside it to resize against.
		const pane = page.getByRole('region', { name: 'Issue: Inbox first proposal', exact: true });
		await expect(pane.locator('header time')).toHaveText(clockAndAge('\\d+[sm]'));
		const panels = (await pane.getByTestId('session-panels').boundingBox())!;
		expect(panels.width).toBeGreaterThan((await pane.boundingBox())!.width - 40);
		await review.getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(rows).toHaveCount(0);
		// The approved issue stays here for Save, as beside its terminal.
		await expect(page.getByTestId('proposal-decided')).toBeVisible();
		const approved = page.getByRole('complementary', { name: 'Approved issue' });
		await approved.getByRole('button', { name: 'Save' }).click();
		await expect(approved.getByTestId('issue-progress')).toHaveText('Saved in Anvil.');
		await page.goto(`/local/terminal?id=${encodeURIComponent(sessions[0])}`);
		await expect(page.getByTestId('terminal').locator('.xterm-rows')).toContainText('answer: approved');

		// Decided beside its terminal, a proposal leaves the inbox too.
		sessions.push(await proposing(page, dir, 'Inbox second proposal'));
		await page.goto('/inbox');
		await expect(rows).toHaveCount(1);
		await page.goto(`/local/terminal?id=${encodeURIComponent(sessions[1])}`);
		await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await page.goto('/inbox');
		await expect(page.getByText('Waiting for you')).toBeHidden();
		await expect(rows).toHaveCount(0);
	} finally {
		await page.goto('/inbox');
		await choose(page, 'Repository', 'All repositories').catch(() => {});
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		await api(page, 'TerminalService/StopAllTerminals', {});
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		for (const path of [dir, other]) await api(page, 'LocalService/RemoveRepo', { path });
		await setCommands(page, '');
	}
});

test('badge: the Inbox link counts waiting threads and proposals, live; an idle or ringing session adds nothing', async ({ page }) => {
	const dir = repo();
	const sessions: string[] = [];
	await setCommands(page, fake);
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		const r = await api(page, 'TerminalService/StartTerminal', { kind: 'claude', cwd: dir, prompt: 'inbox-badge', purpose: '' });
		expect(r.ok()).toBe(true);
		const agent: string = (await r.json()).session.id;
		sessions.push(agent);
		const started = await api(page, 'InboxService/StartThread', { repo: dir, subject: 'Badge thread', body: 'Report back.', tags: [] });
		expect(started.ok()).toBe(true);
		const thread: string = (await started.json()).threadId;

		// The session writes last in the thread (waiting), then rings the bell: a signal, not an inbox item.
		await agentCalls(page, agent, 'inbox_send', { thread, body: 'Done.' }, 'answer: Sent');
		await page.keyboard.type('bell');
		await page.keyboard.press('Enter');
		await expect(page.getByTestId('terminal').locator('.xterm-rows')).toContainText('rang');
		// Another session's proposal waits too.
		sessions.push(await proposing(page, dir, 'Badge proposal'));

		await page.goto('/inbox');
		const inboxLink = page.getByRole('link', { name: /^Inbox/ });
		await expect(inboxLink).toContainText('2');
		// The bell still shows where it did before the inbox (the status bar), and the inbox lists only the thread and
		// the proposal.
		await expect(page.getByTestId('attention')).toBeVisible();
		await expect(page.getByTestId('inbox-proposal')).toHaveCount(1);
		await expect(page.getByTestId('inbox-thread').filter({ hasText: 'Badge thread' })).toHaveCount(1);
		await expect(page.getByRole('complementary', { name: 'Threads' }).getByText(/wants you/)).toHaveCount(0);
		await page.getByTestId('inbox-proposal').click();
		await page.getByRole('region', { name: 'Proposed issue' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(inboxLink).toContainText('1');
		await page.goto(`/inbox?thread=${encodeURIComponent(thread)}`);
		await typeIn(page, page, 'Message', 'Thanks.');
		await page.getByRole('button', { name: 'Send' }).click();
		await expect(inboxLink).not.toContainText(/\d/);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		await api(page, 'TerminalService/StopAllTerminals', {});
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});

// Red CI (goals/anvil-does-the-upkeep-the-repository-ses group 5): a red run on a live goal's repository's default
// branch is an inbox card naming each failing test, marked touched (its file is in the change) or a known flake (an open
// "Flaky …" issue names it); Rerun shows only when every failure is a known flake. A stand-in Forgejo serves the run.
const TOKEN = 'e2e-inbox-ci-token-41a9';
const stamp = '2026-12-12T05:48:08.2649280Z ';
const failing = (test: string, file: string) =>
	[`---- ${test} stdout ----`, '', `thread '${test}' panicked at ${file}:12:5:`, 'assertion `left == right` failed', ''].map((l) => stamp + l).join('\n');
const ci = {
	head: 'main1',
	// Per head: the failing tests' log of its one run, and the files its commit changes.
	logs: { main1: failing('tests::adds_up', 'crates/core/tests/sum.rs') + '\n' + failing('tests::slow_one', 'crates/core/tests/net.rs'), main2: failing('tests::slow_one', 'crates/core/tests/net.rs') } as Record<string, string>,
	diffs: { main1: 'crates/core/tests/sum.rs', main2: 'README.md' } as Record<string, string>,
	reruns: [] as string[]
};
let forgejo: Server;
let forge = '';

test.beforeAll(async () => {
	forgejo = createServer((req, res) => {
		const [path, query] = (req.url ?? '').split('?');
		const json = (body: unknown, status = 200) => {
			res.statusCode = status;
			res.setHeader('content-type', 'application/json');
			if (Array.isArray(body)) res.setHeader('x-total-count', String(body.length));
			res.end(JSON.stringify(body));
		};
		const run = Number(ci.head.slice(-1));
		const job = { id: run * 10, run_id: run, name: 'test', status: 'failure', attempt: 1, steps: [] };
		const at = '/api/v1/repos/rh/anvil';
		if (path === '/api/v1/version') return json({ version: '15.0.11' });
		if (req.headers.authorization !== `token ${TOKEN}`) return json({ message: 'user does not exist' }, 401);
		if (path === '/api/v1/user') return json({ login: 'me' });
		if (path === '/api/v1/repos/issues/search') return json([]);
		if (path === at) return json({ full_name: 'rh/anvil', name: 'anvil', owner: { login: 'me' }, archived: false, default_branch: 'main' });
		if (path === `${at}/branches/main`) return json({ name: 'main', commit: { id: ci.head } });
		if (path.startsWith(`${at}/statuses/`) || path.endsWith('/status')) return json([]);
		if (path === `${at}/actions/runs`) {
			const runs = new URLSearchParams(query).get('head_sha') === ci.head ? [{ id: run, index_in_repo: run, workflow_id: 'ci.yml', event: 'push', title: 'Change', commit_sha: ci.head }] : [];
			return json({ total_count: runs.length, workflow_runs: runs });
		}
		if (path === `${at}/actions/runs/${run}/jobs`) return json([job]);
		if (path === `${at}/actions/jobs/${job.id}`) return json(job);
		if (path === `${at}/actions/jobs/${job.id}/logs`) return res.end(ci.logs[ci.head]);
		if (req.method === 'POST' && path === `${at}/actions/jobs/${job.id}/rerun`) {
			ci.reruns.push(path);
			res.statusCode = 204;
			return res.end();
		}
		if (path === `${at}/git/commits/${ci.head}.diff`) {
			const file = ci.diffs[ci.head];
			return res.end(`diff --git a/${file} b/${file}\n--- a/${file}\n+++ b/${file}\n@@ -1 +1 @@\n-a\n+b\n`);
		}
		json({ message: 'not found' }, 404);
	});
	await new Promise<void>((resolve) => forgejo.listen(0, '127.0.0.1', resolve));
	forge = `http://127.0.0.1:${(forgejo.address() as AddressInfo).port}`;
});

test.afterAll(() => forgejo.close());

test('red CI on a live goal\'s main is a card: each failure with its mark, and Rerun once all are known flakes', async ({ page }) => {
	test.setTimeout(300_000);
	await setCommands(page, fake);
	await page.goto('/?section=forgejo');
	await page.getByLabel('Forgejo base URL').fill(forge);
	await settingsSaved(page);
	await page.getByLabel(/access token/).fill(TOKEN);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('auth')).toContainText('Signed in as me');
	const dir = scratch('inbox-ci-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	// origin names the Forgejo repository; fetches and pushes go to a bare repository.
	const bare = scratch('inbox-ci-origin-');
	execFileSync('git', ['init', '-q', '--bare', '-b', 'main'], { cwd: bare });
	git('remote', 'add', 'origin', `${forge}/rh/anvil.git`);
	git('config', `url.${bare}.insteadOf`, `${forge}/rh/anvil.git`);
	git('push', '-q', '-u', 'origin', 'main');
	git('remote', 'set-head', 'origin', 'main');
	const sessions: string[] = [];
	try {
		expect((await api(page, 'LocalService/AddRepo', { path: dir })).ok()).toBe(true);
		const issue = async (title: string, body: string) => (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body })).json()).issue.id as string;
		const flaky = await issue('Flaky: tests::slow_one', 'It times out now and then.');
		// A live goal in the repository: a One-shot of a saved issue.
		const shot = await api(page, 'GoalService/OneShot', { issueId: await issue('Write the readme', 'The readme is missing.'), kind: 'claude', openPr: false });
		expect(shot.ok(), await shot.text()).toBe(true);
		sessions.push((await shot.json()).sessionId);

		// The watcher (every minute) makes the card: one failure touched by main's change, one a known flake; no Rerun.
		const row = page.getByTestId('inbox-ci');
		await expect(async () => {
			await page.goto('/inbox');
			await expect(row).toContainText('CI red on main: 2 failures', { timeout: 1000 });
		}).toPass({ timeout: 120_000 });
		await row.click();
		const failures = page.getByTestId('ci-failure');
		await expect(failures.filter({ hasText: 'tests::adds_up' }).getByTestId('ci-mark')).toHaveText('touched by the change');
		await expect(failures.filter({ hasText: 'tests::slow_one' }).getByTestId('ci-mark')).toHaveText('known flake');
		await expect(failures.first()).toContainText('assertion `left == right` failed');
		await expect(page.getByRole('button', { name: 'Rerun' })).toHaveCount(0);
		await expect(page.getByText('Not every failure is a known flake')).toBeVisible();
		// The flake's issue has the occurrence.
		const history = await (await api(page, 'IssueService/GetIssue', { id: flaky })).json();
		expect(JSON.stringify(history)).toContain('Failed again on main at `main1`');

		// main moves on and only the flake fails: Rerun runs the failing job again.
		ci.head = 'main2';
		await expect(failures).toHaveCount(1, { timeout: 120_000 });
		await expect(failures.getByTestId('ci-mark')).toHaveText('known flake');
		await page.getByRole('button', { name: 'Rerun' }).click();
		await expect(page.getByRole('status').filter({ hasText: 'CI runs again' })).toBeVisible();
		expect(ci.reruns).toEqual(['/api/v1/repos/rh/anvil/actions/jobs/20/rerun']);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await api(page, 'AuthService/ClearToken', {});
		await setCommands(page, '');
	}
});
