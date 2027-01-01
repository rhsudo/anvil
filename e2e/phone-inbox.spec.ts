// The Inbox on a phone, in WebKit, the engine an iPhone uses: the list, a thread, a step to check by hand and red CI. The
// desktop's is inbox.spec.ts; both layouts share its behaviour (packages/web/src/lib/inbox/state.svelte.ts).
import { devices, type Page } from '@playwright/test';
import { basename, join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { expect, test } from './anvil.ts';
import { api, buildApprovedPlan, PLAN, repo, say, screen, setUpGoal, startGoal } from './goal.ts';
import { agents, back, fits, keyboard, ok, onComputer, start, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const thread = async (page: Page, repo: string, subject: string, body = 'Hi') => (await ok(page, 'InboxService/StartThread', { repo, subject, body, tags: [] })).threadId as string;

const list = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const tabs = (page: Page) => page.getByRole('navigation', { name: 'Main' });

/** Runs `what` on this file's database. */
function stored<T>(what: (db: DatabaseSync) => T): T {
	const db = new DatabaseSync(join(process.env.ANVIL_E2E_DATA!, 'anvil.db'), { timeout: 5000 });
	try {
		return what(db);
	} finally {
		db.close();
	}
}

/** The thread's one message is Anvil's own, which waits for the reader (as `Inbox::notice` stores one: no RPC does). The
 * next write shows it. */
const asksReader = (id: string) =>
	stored((db) => {
		db.prepare("UPDATE inbox_messages SET author = 'anvil', author_name = 'Anvil', sender = 'Anvil' WHERE thread_id = ?").run(id);
		db.prepare("UPDATE inbox_threads SET settles = 'branch', settles_on = 'o/r:notice' WHERE id = ?").run(id);
	});

test('what waits comes first, then threads, with the repository filter and closed threads', async ({ page }) => {
	const [one, two] = [repo(), repo()];
	for (const path of [one, two]) await ok(page, 'LocalService/AddRepo', { path });
	await page.goto('/inbox');
	await expect(list(page, 'Waiting for you')).toContainText('Nothing needs you.');

	await agents(page);
	const proposer = await start(page, one, { purpose: 'issue', issueType: 'work', prompt: 'phone-issue' });
	await onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(proposer)}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'propose Sort the notes');
		await expect(page.getByRole('region', { name: 'Proposed issue' }).getByTestId('proposal-title')).toHaveText('Sort the notes');
	});
	const asks = await thread(page, two, "Main's CI is red");
	asksReader(asks);
	await thread(page, one, 'Where the notes go', 'The **first** folder.\n\nAnd more.');
	await ok(page, 'InboxService/CloseThread', { threadId: await thread(page, two, 'Done with this') });

	// What waits, a card with one button each, as many as the tab counts; then the other threads.
	await page.goto('/inbox');
	const waiting = list(page, 'Waiting for you');
	const threads = list(page, 'Threads');
	await expect(waiting.getByRole('heading', { level: 3 })).toHaveText(['Issue: Sort the notes', "Main's CI is red"]);
	await expect(waiting.getByRole('link')).toHaveText(['Read it', 'Open it']);
	await expect(tabs(page).getByRole('link', { name: /^Inbox/ })).toContainText('2');
	await expect(threads.getByRole('link')).toHaveCount(1);
	await expect(threads.getByRole('link')).toContainText('Where the notes go');
	await expect(threads.getByRole('link')).toContainText('You: The first folder. And more.');
	const [first, then] = await Promise.all([waiting.boundingBox(), threads.boundingBox()]);
	expect(first!.y + first!.height).toBeLessThanOrEqual(then!.y);

	// One repository's alone.
	const filter = page.getByLabel('Repository', { exact: true });
	await filter.selectOption({ label: basename(two) });
	await expect(waiting.getByRole('heading', { level: 3 })).toHaveText(["Main's CI is red"]);
	await expect(threads.getByRole('link')).toHaveCount(0);

	// The closed threads, and back.
	const closed = page.getByRole('button', { name: 'Closed', exact: true });
	await closed.click();
	await expect(closed).toHaveAttribute('aria-pressed', 'true');
	await expect(list(page, 'Closed threads').getByRole('link')).toHaveCount(1);
	await expect(list(page, 'Closed threads').getByRole('link')).toContainText('Done with this');
	await closed.click();
	await filter.selectOption('');
	await expect(threads.getByRole('link')).toHaveCount(1);

	// A half-written reply is still there after a look at a proposal.
	const half = page.getByRole('textbox', { name: 'Write a reply' });
	await threads.getByRole('link').click();
	await half.fill('Half a reply');
	await back(page).click();

	// A proposal is a page of its own, and Back leads to the list (phone-proposals.spec.ts decides them).
	await waiting.getByRole('link', { name: 'Read it: Issue: Sort the notes' }).click();
	await expect(tabs(page)).toHaveCount(0);
	const review = page.getByRole('region', { name: 'Proposed issue' });
	await expect(review.getByTestId('proposal-title')).toHaveText('Sort the notes');
	await back(page).click();
	await expect(page).toHaveURL('/inbox');
	await expect(tabs(page)).toBeVisible();
	await expect(waiting.getByRole('heading', { level: 3 })).toHaveCount(2);
	await threads.getByRole('link').click();
	await expect(half).toHaveValue('Half a reply');

	// The next tests start with nothing waiting.
	await ok(page, 'InboxService/CloseThread', { threadId: asks });
	await ok(page, 'TerminalService/CancelSession', { id: proposer });
	for (const path of [one, two]) await api(page, 'LocalService/RemoveRepo', { path });
});

test('a thread is read, answered, replied to with a tag, released, closed and reopened', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const agent = await start(page, dir, { purpose: 'repo' });
	const calls = (...sent: object[]) =>
		onComputer(page, async () => {
			await page.goto(`/local/terminal?id=${encodeURIComponent(agent)}`);
			await expect(screen(page)).toContainText('--session-id');
			for (const args of sent) {
				const { body } = args as { body: string };
				await say(page, `tool inbox_send ${JSON.stringify(args)}`);
				await expect.poll(() => stored((db) => db.prepare('SELECT 1 FROM inbox_messages WHERE body = ?').get(body))).toBeTruthy();
			}
		});
	const messages = page.getByTestId('inbox-message');
	const box = page.getByRole('textbox', { name: 'Write a reply' });
	const send = page.getByRole('button', { name: 'Send', exact: true });

	// A new message: Send waits for its repository.
	await page.goto('/inbox');
	await page.getByRole('button', { name: 'New', exact: true }).tap();
	await page.getByRole('link', { name: 'New message' }).tap();
	await expect(title(page)).toHaveText('New message');
	await page.getByLabel('Subject').fill('Flaky spec');
	await page.getByRole('textbox', { name: 'Write a message' }).fill(`Look at **this**.\n\n${'A long line of the log.\n\n'.repeat(40)}`);
	await expect(send).toBeDisabled();
	await page.getByLabel('Repository', { exact: true }).selectOption({ label: basename(dir) });
	await send.click();
	await expect(page).toHaveURL(/thread=/);
	await expect(title(page)).toHaveText('Flaky spec');
	await expect(tabs(page)).toHaveCount(0);
	await expect(messages.first()).toContainText('You');
	await expect(messages.first().locator('strong')).toHaveText('this');
	await expect(box).toHaveValue('');
	const id = new URL(page.url()).searchParams.get('thread')!;

	// The session asks: one tap answers, but for a question that takes several.
	const options = [{ id: 'retry', label: 'Retry' }, { id: 'skip', label: 'Skip it' }];
	await calls({ thread: id, body: 'Found it.', questions: [{ id: 'q1', prompt: 'Which way?', options }, { id: 'q2', prompt: 'Where?', multiple: true, options: [{ id: 'mac', label: 'Mac' }, { id: 'linux', label: 'Linux' }] }] });
	await page.goto('/inbox');
	await list(page, 'Waiting for you').getByRole('link', { name: 'Open it: Flaky spec' }).click();
	await expect(page.locator('header')).toContainText(basename(dir));
	await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeVisible();
	const asked = messages.nth(1);
	await expect(asked.getByRole('button', { name: 'Answer' })).toBeInViewport({ ratio: 1 });

	// The keyboard opens: the message box moves above it, and the newest message still shows.
	const tall = (await page.locator('main').boundingBox())!.height;
	await keyboard(page, 300);
	await expect.poll(async () => (await page.locator('main').boundingBox())!.height).toBe(tall - 300);
	const above = async (what: ReturnType<Page['locator']>) => {
		const at = (await what.boundingBox())!;
		return at.y + at.height;
	};
	await expect.poll(() => above(box)).toBeLessThan(tall - 300);
	await expect.poll(async () => (await above(asked.getByRole('button', { name: 'Answer' }))) <= (await box.boundingBox())!.y).toBe(true);
	await keyboard(page, 0);
	await expect.poll(async () => (await page.locator('main').boundingBox())!.height).toBe(tall);

	await asked.getByRole('button', { name: 'Skip it' }).click();
	await expect(messages.nth(2)).toContainText('Which way?: Skip it');
	await asked.getByRole('button', { name: 'Mac' }).click();
	await asked.getByRole('button', { name: 'Linux' }).click();
	await asked.getByRole('button', { name: 'Answer' }).click();
	await expect(messages.nth(3)).toContainText('Where?: Mac, Linux');
	await expect(asked.getByRole('button', { name: 'Answer' })).toHaveCount(0);

	// A reply tags the session with @, which its tag shows too.
	await box.pressSequentially('Thanks @repo');
	const offered = page.getByRole('list', { name: 'Sessions to tag' }).getByRole('button');
	await expect(offered).toHaveCount(1);
	await offered.click();
	await expect(box).toHaveValue(/^Thanks @Repository: .* $/);
	await expect(page.getByRole('group', { name: 'Tag sessions' }).getByRole('button')).toHaveAttribute('aria-pressed', 'true');
	await send.click();
	await expect(messages.last()).toContainText('Thanks @Repository');
	await expect(messages.last()).toContainText('(waiting)');
	await expect(messages.last()).toBeInViewport();
	await expect(box).toHaveValue('');

	// Past three agent messages since, the next is held until the reader lets it through.
	await calls(...[1, 2, 3, 4].map((n) => ({ thread: id, body: `Note ${n}.` })));
	await page.goto(`/inbox?thread=${id}`);
	const held = messages.filter({ hasText: 'Note 4.' });
	await expect(held).toContainText('Held');
	await held.getByRole('button', { name: 'Let it through' }).click();
	await expect(held).not.toContainText('Held');

	// Closed, it is out of the list; writing in it brings it back.
	await page.getByRole('button', { name: 'Close', exact: true }).click();
	await expect(page).toHaveURL('/inbox');
	await expect(page.getByRole('link', { name: /Flaky spec/ })).toHaveCount(0);
	await page.getByRole('button', { name: 'Closed', exact: true }).click();
	await list(page, 'Closed threads').getByRole('link', { name: /Flaky spec/ }).click();
	await expect(page.locator('header')).toContainText('closed: writing here reopens it');
	await expect(page.getByRole('button', { name: 'Close', exact: true })).toHaveCount(0);
	await box.fill('One more thing.');
	await send.click();
	await expect(messages.last()).toContainText('One more thing.');
	await expect(page.locator('header')).not.toContainText('closed');
	await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeVisible();

	await ok(page, 'TerminalService/CancelSession', { id: agent });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('a thread the reader started: a session that answers gets every reply, its tag shows so, and the box says when no one does', async ({ page }) => {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await agents(page);
	const agent = await start(page, dir, { purpose: 'repo' });
	const { threadId: id } = await ok(page, 'InboxService/StartThread', { repo: dir, subject: 'Mine', body: 'Why?', tags: [agent] });
	const messages = page.getByTestId('inbox-message');
	const box = page.getByRole('textbox', { name: 'Write a reply' });
	const send = page.getByRole('button', { name: 'Send', exact: true });
	const tag = page.getByRole('group', { name: 'Tag sessions' }).getByRole('button');
	const unheard = page.getByText('No session gets this reply: tag one.');

	// No one has answered: an untagged reply would reach no one, and the box says so, with Send still above the keyboard.
	await page.goto(`/inbox?thread=${id}`);
	await box.fill('Fix it.');
	await expect(unheard).toBeVisible();
	await fits(page, 'a reply no one gets');
	await keyboard(page, 300);
	await expect
		.poll(async () => {
			const at = (await send.boundingBox())!;
			return at.y + at.height;
		})
		.toBeLessThan(page.viewportSize()!.height - 300);
	await expect(unheard).toBeInViewport({ ratio: 1 });
	await keyboard(page, 0);
	await tag.tap();
	await expect(unheard).toHaveCount(0);
	await tag.tap();
	await expect(unheard).toBeVisible();

	// It answers while the thread is open: its tag turns on, and the reply reaches it.
	const computer = await page.context().newPage();
	await computer.setViewportSize({ width: 1280, height: 720 });
	await computer.goto(`/local/terminal?id=${encodeURIComponent(agent)}`);
	await expect(screen(computer)).toContainText('--session-id');
	await say(computer, `tool inbox_send ${JSON.stringify({ thread: id, body: 'A race.' })}`);
	await expect(messages.nth(1)).toContainText('A race.');
	await computer.close();
	await expect(tag).toHaveAttribute('aria-pressed', 'true');
	await expect(tag).toHaveAttribute('title', `Repository: ${basename(dir)} gets every reply here`);
	await expect(unheard).toHaveCount(0);
	await send.tap();
	await expect(messages.nth(2)).toContainText('Fix it.');
	await expect(messages.nth(2)).toContainText(`@Repository: ${basename(dir)}`);

	// Over, it is told nothing.
	await ok(page, 'TerminalService/CancelSession', { id: agent });
	await expect(unheard).toBeVisible();
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test('a step is ticked with its note, and red CI is read and rerun', async ({ page }) => {
	test.setTimeout(150_000);
	const sessions: string[] = [];
	const dir = repo(PLAN.replace(/^- \[ \] Render.*$/m, '- [ ] Look at it — verify: evidence'));
	// A goal is set up and started at a computer; its session asks for a step to be checked by hand.
	await agents(page);
	await onComputer(page, async () => {
		await setUpGoal(page, dir, sessions);
		await startGoal(page, sessions);
		await buildApprovedPlan(page, 1, ['1'], ['- [ ] Look at the list — verify: evidence']);
		await say(page, 'tool complete_step {"id":"1.1","ask":"Open **a.txt** and read it."}');
		await expect(screen(page)).toContainText("reader's inbox");
	});
	await page.goto('/inbox');
	const waiting = list(page, 'Waiting for you');
	// Quiet and Pair modes hide it, and its place in the tab's count, as on the desktop.
	const check = waiting.getByRole('link', { name: /^Check it: Check step 1\.1/ });
	await expect(check).toBeVisible();
	const link = (await check.getAttribute('href'))!;
	for (const mode of ['MODE_PAIR', 'MODE_QUIET']) {
		await ok(page, 'SettingsService/SetMode', { mode });
		await expect(waiting).toContainText('Nothing needs you.');
		await expect(check).toHaveCount(0);
		await expect(tabs(page).getByText(/waiting/)).toHaveCount(0);
		// A link to it doesn't say that it is done.
		await page.goto(link);
		await expect(page.getByTestId('inbox-settled')).toContainText('it still waits for you');
		await page.goto('/inbox');
	}
	await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
	await check.click();
	await expect(title(page)).toHaveText('Check step 1.1');
	await expect(page.locator('header')).toContainText('group 1');
	await expect(page.getByTestId('step-ask').locator('strong')).toHaveText('a.txt');
	await fits(page, 'a step');
	// The note stays with its step.
	const note = page.getByLabel('What you checked');
	await note.fill('It reads well');
	await back(page).click();
	await waiting.getByRole('link', { name: /^Check it: / }).click();
	await expect(note).toHaveValue('It reads well');
	await page.getByRole('button', { name: 'Tick', exact: true }).click();
	await expect(page.getByText('Ticked: that step no longer waits for you.')).toBeVisible();
	const goals = (await ok(page, 'GoalService/ListGoals', {})).goals as { id: string }[];
	expect(JSON.stringify(await ok(page, 'GoalService/GetGoal', { id: goals[0].id }))).toContain('It reads well');
	await back(page).click();
	await expect(waiting).toContainText('Nothing needs you.');

	// Red CI, as the watcher records it (inbox.spec.ts has the watcher and Forgejo): a rerun is offered once each failure
	// is a known flake. The next write shows it.
	const red = async (rerun: boolean, failures: object[]) => {
		const to = { result: 'failed', repo: dir, target: 'main', url: 'https://forge.example/run/1', sha: 'abcdef0123456789', rerun, failures };
		stored((db) => db.prepare("INSERT INTO events (at_ms, actor, actor_ref, subject, subject_id, action, from_json, to_json) VALUES (?, 'system', 'forgejo', 'ci', 'o/r:main', 'ci_card', 'null', ?)").run(Date.now(), JSON.stringify(to)));
		await thread(page, dir, 'Another write');
	};
	const flake = { check: 'test', test: 'tests::slow_one', location: 'net.rs:12', error: 'timed out', mark: 'flake' };
	await red(false, [{ check: 'test', test: 'tests::adds_up', location: 'sum.rs:12', error: 'assertion `left == right` failed', mark: 'touched' }, flake]);
	await waiting.getByRole('link', { name: 'See what failed: CI red on main: 2 failures' }).click();
	await expect(title(page)).toHaveText('CI red on main');
	const failures = page.getByRole('list', { name: 'Failures' }).getByRole('listitem');
	await expect(failures).toHaveCount(2);
	for (const text of ['tests::adds_up', 'touched by the change', 'sum.rs:12', 'assertion `left == right` failed']) await expect(failures.first()).toContainText(text);
	await expect(failures.nth(1)).toContainText('known flake');
	await expect(page.getByRole('link', { name: 'Open main' })).toHaveAttribute('href', 'https://forge.example/run/1');
	const rerun = page.getByRole('button', { name: 'Rerun' });
	await expect(rerun).toHaveCount(0);
	await expect(page.getByText('Not every failure is a known flake')).toBeVisible();

	await red(true, [flake]);
	await expect(failures).toHaveCount(1);
	await fits(page, 'red CI');
	let asked = {};
	await page.route('**/anvil.v1.InboxService/RerunCi', (route) => {
		asked = route.request().postDataJSON() as object;
		return route.fulfill({ json: { how: 'rerun' } });
	});
	await rerun.click();
	await expect(page.getByRole('status').filter({ hasText: 'CI runs again (rerun)' })).toBeVisible();
	expect(asked).toEqual({ id: 'o/r:main' });

	for (const id of sessions) await ok(page, 'TerminalService/CancelSession', { id });
	await api(page, 'LocalService/RemoveRepo', { path: dir });
});

test("+ offers New issue and New message, and Work's + goes straight to New issue", async ({ page }) => {
	const add = page.getByRole('button', { name: 'New', exact: true });
	const menu = page.getByRole('dialog', { name: 'New', exact: true });
	await page.goto('/inbox');
	await add.tap();
	await expect(menu.getByRole('link')).toHaveText(['New issue', 'New message']);
	await menu.getByRole('link', { name: 'New message' }).tap();
	await expect(title(page)).toHaveText('New message');

	// Back on the list, the menu is closed.
	await back(page).tap();
	await expect(add).toBeVisible();
	await expect(menu).toBeHidden();
	await add.tap();
	await menu.getByRole('link', { name: 'New issue' }).tap();
	await expect(page).toHaveURL('/new-issue');
	await expect(title(page)).toHaveText('New issue');
	await back(page).tap();
	await expect(page).toHaveURL('/inbox');

	for (const section of ['/issues', '/goals', '/work']) {
		await page.goto(section);
		await page.locator('header').getByRole('link', { name: 'New issue' }).tap();
		await expect(page).toHaveURL('/new-issue');
		await back(page).tap();
		await expect(page).toHaveURL(section);
	}
});
