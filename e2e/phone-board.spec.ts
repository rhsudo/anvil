// The Issues page on a phone, in WebKit, the engine an iPhone uses: the list, and the board with a column a screen. Its lanes
// are phone-lanes.spec.ts's; the desktop's are issues.spec.ts, lanes.spec.ts and milestones.spec.ts. Both layouts share
// their behaviour (packages/web/src/lib/issues-page/state.svelte.ts).
import { chromium, devices, type Page } from '@playwright/test';
import { basename } from 'node:path';
import { expect, test } from './anvil.ts';
import { typeIn } from './editor.ts';
import { api, repo, say, screen } from './goal.ts';
import { agents, back, fits, ok, onComputer } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const button = (page: Page, name: string | RegExp) => page.getByRole('button', { name, exact: true });
const sheet = (page: Page, name: string) => page.getByRole('dialog', { name, exact: true });
const card = (page: Page, title: string) => page.getByTestId('board-card').filter({ hasText: title });
/** This test's repository: others' stay on the page. */
const mine = (page: Page, dir: string) => page.getByRole('region', { name: basename(dir), exact: true });
const states = (page: Page) => page.getByRole('navigation', { name: 'Issue states' });
const columns = (page: Page) => page.getByRole('navigation', { name: 'Columns' });
const column = (page: Page, name: string) => page.getByRole('region', { name, exact: true });
const counted = async (bar: ReturnType<typeof states>, name: string) => Number(/\d+/.exec((await bar.getByRole('button', { name: new RegExp(`^${name}`) }).textContent()) ?? '')?.[0]);

/** Changes how the page shows, in its sheet. */
async function view(page: Page, picks: { as?: 'List' | 'Board'; by?: 'Initiatives' | 'Milestones'; types?: string[]; then?: 'Fold all' | 'Unfold all' }) {
	await button(page, 'View and filters').tap();
	const dialog = sheet(page, 'View and filters');
	if (picks.as) await dialog.getByLabel('Show as').selectOption({ label: picks.as });
	if (picks.by) await dialog.getByLabel('Group by').selectOption({ label: picks.by });
	for (const type of picks.types ?? []) await dialog.getByRole('switch', { name: type }).tap();
	if (picks.then) await dialog.getByRole('button', { name: picks.then, exact: true }).tap();
	await dialog.getByRole('button', { name: 'Done' }).tap();
	await expect(dialog).toBeHidden();
}

async function added(page: Page) {
	const dir = repo();
	await ok(page, 'LocalService/AddRepo', { path: dir });
	return dir;
}
const issue = async (page: Page, cwd: string, title: string, type = 'work') => (await ok(page, 'IssueService/CreateIssue', { cwd, type, title, body: 'B.' })).issue.id as string;
const close = (page: Page, id: string) => ok(page, 'IssueService/SetIssueState', { id, state: 'closed', evidenceKind: 'note', evidence: 'Done.' });
const setUp = async (page: Page, issueId: string) => (await ok(page, 'GoalService/StartSetup', { issueId, kind: 'claude' })).sessionId as string;
const gone = (page: Page, dir: string) => api(page, 'LocalService/RemoveRepo', { path: dir });

/** How far the board is scrolled, in columns: a whole number once it settled. */
const at = (page: Page) => page.locator('[data-pager]').evaluate((e) => e.scrollLeft / e.clientWidth);

test('list or board is remembered', async ({ page }) => {
	const dir = await added(page);
	await issue(page, dir, 'Sort the notes');
	await page.goto('/issues');
	await expect(card(page, 'Sort the notes')).toBeVisible();
	await expect(states(page)).toBeVisible();
	await expect(columns(page)).toHaveCount(0);
	await fits(page, 'the list');

	await view(page, { as: 'Board' });
	await expect(columns(page)).toBeVisible();
	await expect(states(page)).toHaveCount(0);
	await page.reload();
	await expect(columns(page)).toBeVisible();
	await expect(column(page, 'Inbox').getByRole('link', { name: 'Sort the notes' })).toBeInViewport();
	await fits(page, 'the board');

	await view(page, { as: 'List' });
	await page.reload();
	await expect(states(page)).toBeVisible();
	await expect(columns(page)).toHaveCount(0);
	await button(page, 'View and filters').tap();
	await fits(page, 'the view and filters');
	await gone(page, dir);
});

test('a swipe settles on the next column', async ({ page, baseURL, storageState }) => {
	const dir = await added(page);
	await issue(page, dir, 'Swipe past me');
	await page.goto('/issues');
	await view(page, { as: 'Board' });
	await expect(columns(page).getByRole('button')).toHaveText([/^Inbox/, /^Shaping/, /^Building/, /^In review/]);
	const inView = (p: Page, name: string) => expect(column(p, name)).toBeInViewport({ ratio: 0.99 });

	// Left between two columns, WebKit settles on one.
	const left = (columns: number) => page.locator('[data-pager]').evaluate((e, n) => e.scrollTo({ left: n * e.clientWidth, behavior: 'smooth' }), columns);
	await inView(page, 'Inbox');
	await left(0.7);
	await expect.poll(() => at(page)).toBe(1);
	await inView(page, 'Shaping');
	await left(2.2);
	await expect.poll(() => at(page)).toBe(2);
	// Turned on its side and back, it stays on its column.
	const upright = page.viewportSize()!;
	for (const size of [{ width: upright.height, height: upright.width }, upright]) {
		await page.setViewportSize(size);
		await expect.poll(() => at(page)).toBe(2);
		await expect(columns(page).getByRole('button', { name: /^Building/ })).toHaveAttribute('aria-current', 'page');
	}

	// A finger's swipe: only Chromium can be given one.
	const browser = await chromium.launch();
	try {
		const context = await browser.newContext({ ...devices['iPhone 15'], baseURL, storageState });
		const other = await context.newPage();
		await other.addInitScript(() => localStorage.setItem('anvil.issues.view', 'board'));
		await other.goto('/issues');
		await inView(other, 'Inbox');
		const cdp = await context.newCDPSession(other);
		/** A finger moved sideways by `by` px in `ms`, and lifted as it moves. */
		const swipe = async (by: number, ms = 200) => {
			const [from, steps] = [by < 0 ? 340 : 50, 10];
			const touch = (type: 'touchStart' | 'touchMove', x: number) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: [{ x, y: 450 }] });
			await touch('touchStart', from);
			for (let i = 1; i <= steps; i++) {
				await other.waitForTimeout(ms / steps);
				await touch('touchMove', from + (by * i) / steps);
			}
			await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
		};
		const current = (name: string) => expect(columns(other).getByRole('button', { name: new RegExp(`^${name}`) })).toHaveAttribute('aria-current', 'page');
		for (const [distance, name, place] of [[-250, 'Shaping', 1], [-250, 'Building', 2], [250, 'Shaping', 1]] as const) {
			await swipe(distance);
			await expect.poll(() => at(other)).toBe(place);
			await inView(other, name);
			await current(name);
		}
		// Thrown hard, it still goes one column; barely moved, it comes back.
		await swipe(-300, 50);
		await expect.poll(() => at(other)).toBe(2);
		await swipe(-40, 600);
		await other.waitForTimeout(500);
		expect(await at(other)).toBe(2);
		await current('Building');
	} finally {
		await browser.close();
	}
	await gone(page, dir);
});

test("a tap on a column's name goes to it", async ({ page }) => {
	const dir = await added(page);
	await agents(page);
	await issue(page, dir, 'Here before');
	await page.goto('/issues');
	await view(page, { as: 'Board' });
	const [inbox, shaping] = [await counted(columns(page), 'Inbox'), await counted(columns(page), 'Shaping')];
	await issue(page, dir, 'Waits in the inbox');
	await issue(page, dir, 'Waits there too');
	const session = await setUp(page, await issue(page, dir, 'Takes shape'));
	await page.reload();
	await expect.poll(() => counted(columns(page), 'Inbox')).toBe(inbox + 2);
	expect(await counted(columns(page), 'Shaping')).toBe(shaping + 1);

	const name = (n: string) => columns(page).getByRole('button', { name: new RegExp(`^${n}`) });
	for (const [n, place] of [['In review', 3], ['Shaping', 1], ['Building', 2], ['Inbox', 0], ['Shaping', 1]] as const) {
		await name(n).tap();
		await expect.poll(() => at(page)).toBe(place);
		await expect(column(page, n)).toBeInViewport({ ratio: 0.99 });
		await expect(columns(page).locator('[aria-current=page]')).toHaveText(new RegExp(`^${n}`));
	}
	await expect(column(page, 'Shaping').getByRole('link', { name: 'Takes shape' })).toBeInViewport();
	await name('In review').tap();
	await expect(column(page, 'In review')).toContainText('Nothing in In review.');
	// The names stay as a column scrolls.
	await expect(name('Inbox')).toBeInViewport();
	await ok(page, 'TerminalService/CancelSession', { id: session });
	// The session ends a moment later and its card leaves Shaping: not while the next test scrolls that column.
	await expect(column(page, 'Shaping').getByRole('link', { name: 'Takes shape' })).toHaveCount(0);
	await gone(page, dir);
});

test('the board returns to its column and place', async ({ page }) => {
	test.setTimeout(120_000);
	const dir = await added(page);
	await agents(page);
	for (let n = 1; n <= 9; n++) await issue(page, dir, `Note ${n}`);
	const sessions: string[] = [];
	for (let n = 1; n <= 3; n++) sessions.push(await setUp(page, await issue(page, dir, `Shape ${n}, whose title is long enough to take more than one line of the card`)));
	await page.setViewportSize({ width: 393, height: 520 });
	await page.goto('/issues');
	await view(page, { as: 'Board' });
	await column(page, 'Inbox').getByRole('button', { name: 'Show all (9)' }).tap();
	const top = (name: string) => column(page, name).evaluate((e) => Math.round(e.scrollTop));
	const scroll = async (name: string, to: number) => {
		await column(page, name).evaluate((e, y) => e.scrollTo({ top: y }), to);
		await expect.poll(() => top(name)).toBe(to);
	};
	await scroll('Inbox', 700);
	await columns(page).getByRole('button', { name: /^Shaping/ }).tap();
	await expect(column(page, 'Shaping')).toBeInViewport({ ratio: 0.99 });
	expect(await top('Shaping'), 'each column has its own place').toBe(0);
	await scroll('Shaping', 90);

	// Left for a card's issue, and back.
	await column(page, 'Shaping').getByRole('link', { name: /^Shape/ }).nth(1).tap();
	await expect(page).toHaveURL(/\/local\/issue\?id=/);
	await back(page).tap();
	await expect(page).toHaveURL('/issues');
	await expect(columns(page).locator('[aria-current=page]')).toHaveText(/^Shaping/);
	await expect(column(page, 'Shaping')).toBeInViewport({ ratio: 0.99 });
	expect(await top('Shaping')).toBe(90);
	expect(await top('Inbox')).toBe(700);

	// The board changes: the column stays where it was scrolled to since.
	await scroll('Shaping', 40);
	const shaping = await counted(columns(page), 'Shaping');
	sessions.push(await setUp(page, await issue(page, dir, 'Shape 4')));
	await expect.poll(() => counted(columns(page), 'Shaping')).toBe(shaping + 1);
	expect(await top('Shaping')).toBe(40);

	// A scroll writes nothing to the browser's storage, which would hold the finger up.
	await page.evaluate(() => {
		const write = Storage.prototype.setItem;
		Object.assign(window, { writes: 0 });
		Storage.prototype.setItem = function (key: string, value: string) {
			(window as unknown as { writes: number }).writes++;
			write.call(this, key, value);
		};
	});
	for (const to of [80, 70, 60]) await scroll('Shaping', to);
	await page.waitForTimeout(500);
	expect(await page.evaluate(() => (window as unknown as { writes: number }).writes)).toBe(0);

	// Loaded again right after it, the column and its place too.
	await page.reload();
	await expect(column(page, 'Shaping')).toBeInViewport({ ratio: 0.99 });
	await expect.poll(() => top('Shaping')).toBe(60);

	// The list, too.
	await view(page, { as: 'List' });
	const list = page.getByTestId('issues-list');
	await list.evaluate(
		(e) =>
			new Promise((heard) => {
				e.addEventListener('scroll', heard, { once: true });
				e.scrollTo({ top: 120 });
			})
	);
	await page.reload();
	await expect.poll(() => list.evaluate((e) => Math.round(e.scrollTop))).toBe(120);
	for (const id of sessions) await ok(page, 'TerminalService/CancelSession', { id });
	await gone(page, dir);
});

test("the list's tabs hold the desktop's issues", async ({ page }) => {
	const dir = await added(page);
	await page.goto('/issues');
	const names = ['Open', 'Ready for work', 'In progress', 'Done', 'Parked'];
	await expect(states(page).getByRole('button')).toHaveText(names.map((n) => new RegExp(`^${n} \\d+$`)));
	const counts = async () => Object.fromEntries(await Promise.all(names.map(async (n) => [n, await counted(states(page), n)] as const)));
	const before = await counts();

	// The reader's own new issue is ready at once: this one is not, so Ready for work leaves it out.
	await ok(page, 'IssueService/SetIssueReady', { id: await issue(page, dir, 'Still open'), ready: false });
	const ready = await issue(page, dir, 'Ready bug', 'bug');
	await ok(page, 'IssueService/SetIssueReady', { id: ready, ready: true });
	await ok(page, 'IssueService/SetIssueReady', { id: await issue(page, dir, 'Ready work'), ready: true });
	const started = await issue(page, dir, 'Under way');
	await ok(page, 'IssueService/SetIssueState', { id: started, state: 'in_progress' });
	await close(page, await issue(page, dir, 'Finished'));
	await ok(page, 'IssueService/SetIssueState', { id: await issue(page, dir, 'Set aside'), state: 'parked', reason: 'Later.' });
	await page.reload();
	const tab = async (name: string) => {
		await states(page).getByRole('button', { name: new RegExp(`^${name}`) }).tap();
		await expect(states(page).locator('[aria-current=page]')).toHaveText(new RegExp(`^${name}`));
	};
	const titles = mine(page, dir).getByTestId('board-card').getByRole('link').first();
	await tab('Open');
	await expect(titles).toBeVisible();
	await expect.poll(counts).toEqual({ Open: before.Open + 4, 'Ready for work': before['Ready for work'] + 1, 'In progress': before['In progress'], Done: before.Done + 1, Parked: before.Parked + 1 });
	await tab('Done');
	await expect(mine(page, dir).getByTestId('board-card')).toHaveText([/Finished/]);
	await tab('Parked');
	await expect(mine(page, dir).getByTestId('board-card')).toHaveText([/Set aside/]);

	// Ready for work: the desktop's three groups; one is queued from its card, with no reload.
	await tab('Ready for work');
	const group = (name: string) => page.getByRole('region', { name, exact: true }).getByTestId('board-card').filter({ hasText: `${basename(dir)} · ` });
	await expect(group('Ready to queue')).toHaveText([/Ready bug/]);
	await expect(group('Needs a goal first')).toHaveText([/Ready work/]);
	await expect(group('Needs a goal first').getByRole('link', { name: 'Set up its goal' })).toBeVisible();
	await fits(page, 'ready for work');
	await group('Ready to queue').getByRole('button', { name: 'Queue as one-shot' }).tap();
	await expect(group('Already queued')).toHaveText([/Ready bug/]);
	await expect(group('Already queued')).toContainText('Next in the queue');
	await expect(group('Already queued').getByTestId('queued-agent')).toHaveText("No agent picked: the pool's turn");
	await expect(group('Ready to queue')).toHaveCount(0);

	// Three weeks on, Done hides it until asked for all. The tab is the one left open.
	await tab('Done');
	await page.clock.install({ time: new Date(Date.now() + 21 * 86_400_000) });
	await page.reload();
	await expect(states(page).locator('[aria-current=page]')).toHaveText(/^Done/);
	const all = mine(page, dir).getByRole('button', { name: 'Show all (1 older)' });
	await expect(all).toBeVisible();
	await expect(card(page, 'Finished')).toHaveCount(0);
	await all.tap();
	await expect(card(page, 'Finished')).toBeVisible();
	await ok(page, 'WorkService/RemoveWork', { issueId: ready });
	await gone(page, dir);
});

test('groups by lane or milestone, and folds are kept', async ({ page }) => {
	const dir = await added(page);
	const other = await added(page);
	const first = await issue(page, dir, 'Piece 1');
	const lane = (await ok(page, 'IssueService/CreateLane', { cwd: dir, name: 'Finding things' })).lane.id as string;
	await ok(page, 'IssueService/SetIssueLane', { id: first, laneId: lane });
	for (let n = 2; n <= 5; n++) await ok(page, 'IssueService/SetIssueLane', { id: await issue(page, dir, `Piece ${n}`), laneId: lane });
	const elsewhere = await issue(page, other, 'In another repository');
	const { milestones } = await ok(page, 'IssueService/CreateMilestone', { name: 'First release' });
	const milestoneId = (milestones ?? (await ok(page, 'IssueService/ListMilestones', {})).milestones).find((m: { name: string }) => m.name === 'First release').id as string;
	for (const id of [first, elsewhere]) await ok(page, 'IssueService/SetIssueMilestone', { id, milestoneId });

	await page.goto('/issues');
	const group = (name: string) => page.getByTestId('initiative').filter({ has: page.getByTestId('lane-name').getByText(name, { exact: true }) });
	const found = group('Finding things');
	for (const as of ['List', 'Board'] as const) {
		await view(page, { as, by: 'Initiatives' });
		// Three cards, then more on a tap.
		await expect(mine(page, dir).getByTestId('lane-name')).toHaveText(['Finding things']);
		await expect(found.getByTestId('board-card')).toHaveCount(3);
		await found.getByRole('button', { name: 'Show 2 more' }).tap();
		await expect(found.getByTestId('board-card')).toHaveCount(5);
		await expect(found.getByRole('button', { name: /^Show/ })).toHaveCount(0);

		// One folds, and stays so.
		await found.getByRole('button', { name: /^Finding things, 5 open/ }).tap();
		await expect(found.getByTestId('board-card')).toHaveCount(0);
		await page.reload();
		await expect(mine(page, other).getByTestId('board-card')).toHaveCount(1);
		await expect(found.getByTestId('board-card')).toHaveCount(0);
		await view(page, { then: 'Unfold all' });
		await expect(found.getByTestId('board-card')).toHaveCount(3);
		await view(page, { then: 'Fold all' });
		await expect(page.getByTestId('board-card')).toHaveCount(0);
		await page.reload();
		await expect(found).toBeVisible();
		await expect(page.getByTestId('board-card')).toHaveCount(0);
		await view(page, { then: 'Unfold all' });

		// A repository folds too.
		await mine(page, other).getByRole('button', { name: basename(other), exact: true }).tap();
		await expect(mine(page, other).getByTestId('board-card')).toHaveCount(0);
		await mine(page, other).getByRole('button', { name: basename(other), exact: true }).tap();
		await expect(mine(page, other).getByTestId('board-card')).toHaveCount(1);

		// By milestone, both repositories' issues are together, each naming its own.
		await view(page, { by: 'Milestones' });
		await expect(group('First release').getByTestId('board-card')).toHaveCount(2);
		await expect(group('First release')).toContainText(`${basename(dir)} · Finding things`);
		await expect(group('First release')).toContainText(`${basename(other)} · No lane`);
		await page.reload();
		await expect(group('First release').getByTestId('board-card')).toHaveCount(2);
	}
	await fits(page, 'the board by milestone');

	// A link to a milestone shows it, whatever was picked.
	await view(page, { by: 'Initiatives' });
	await page.goto('/more');
	await page.goto(`/issues#milestone-${milestoneId}`);
	await expect(group('First release')).toBeInViewport();
	await view(page, { by: 'Initiatives' });
	for (const d of [dir, other]) await gone(page, d);
});

test('search and types narrow both views', async ({ page }) => {
	const dir = await added(page);
	const names = { bug: 'Zebra crashes', work: 'Zebra export', idea: 'Zebra colours' };
	for (const [type, title] of Object.entries(names)) await issue(page, dir, title, type);
	await issue(page, dir, 'Unrelated');
	await close(page, await issue(page, dir, 'Zebra finished'));
	await page.goto('/issues');
	const cards = mine(page, dir).getByTestId('board-card');
	const search = page.getByRole('searchbox', { name: 'Search issues' });
	for (const as of ['List', 'Board'] as const) {
		await view(page, { as });
		await button(page, 'Search').tap();
		await search.fill('zebra');
		await expect(cards).toHaveCount(3);
		if (as === 'List') await fits(page, 'a search');
		// Done has no column: the board says what it found there.
		if (as === 'Board') await expect(button(page, '1 more in Done')).toBeVisible();
		await view(page, { types: ['Bugs'] });
		await expect(cards).toHaveText([/Zebra crashes/]);
		await view(page, { types: ['Ideas'] });
		await expect(cards).toHaveCount(2);
		await expect(page.getByRole('button', { name: 'Show every type, not only bugs or ideas' })).toBeVisible();

		await search.fill('zebra export');
		await expect(cards).toHaveCount(0);
		await expect(page.getByRole('heading', { name: 'No match' })).toBeVisible();
		await expect(page.getByText(`No bugs or ideas ${as === 'List' ? 'in Open' : 'on the board'} matching “zebra export”.`)).toBeVisible();
		if (as === 'List') await fits(page, 'no match');
		await button(page, 'Clear filter').tap();
		await expect(page.getByRole('heading', { name: 'No match' })).toHaveCount(0);
		await expect(card(page, 'Zebra export')).toBeVisible();
		await button(page, 'Search').tap();
	}
	// The types are remembered; the search is not.
	await view(page, { types: ['Bugs'] });
	await page.reload();
	await expect(cards).toHaveText([/Zebra crashes/]);
	await page.getByRole('button', { name: 'Show every type, not only bugs' }).tap();
	await expect(cards).toHaveCount(3);

	// From the board to what the search found under Done.
	await button(page, 'Search').tap();
	await search.fill('zebra finished');
	await button(page, '1 more in Done').tap();
	await expect(cards).toHaveText([/Zebra finished/]);
	await gone(page, dir);
});

test("a card says what the desktop's says and opens its issue", async ({ page }) => {
	test.setTimeout(120_000);
	const dir = await added(page);
	await agents(page);
	const plain = await issue(page, dir, 'Fix the crash', 'bug');
	await ok(page, 'IssueService/SetIssueLane', { id: plain, laneId: 0, priority: 'high' });
	await ok(page, 'IssueService/SetIssueReady', { id: plain, ready: true });
	const faster = await issue(page, dir, 'Faster reviews');
	const session = await setUp(page, faster);

	// The goal's facts wait for the reader: the desktop's card says so, and the phone's in the same words.
	let phase = '';
	await onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(session)}`);
		await expect(screen(page)).toHaveText(/\S/);
		await say(page, 'facts');
		await expect(screen(page)).toContainText('proposed, waiting');
		await page.goto('/issues');
		await expect(card(page, 'Faster reviews').getByTestId('card-phase')).toHaveText(/\S/);
		phase = (await card(page, 'Faster reviews').getByTestId('card-phase').innerText()).trim();
	});
	await page.goto('/issues');
	const goal = card(page, 'Faster reviews');
	await expect(goal.getByTestId('card-phase')).toHaveText(phase);
	await expect(goal.getByTestId('card-about')).toContainText('goal · setup');
	await expect(goal.getByTestId('card-about')).toContainText('session');
	const bug = card(page, 'Fix the crash');
	await expect(bug.getByTestId('issue-type')).toHaveText('bug');
	await expect(bug.getByTestId('card-about')).toHaveText(/^open · high · ready · Open \d+[smh]$/);
	const { issue: saved } = await ok(page, 'IssueService/GetIssue', { id: plain });
	if (saved.key) await expect(bug.getByTestId('issue-key')).toHaveText(saved.key as string);

	// A tap anywhere on a card opens it.
	await goal.getByTestId('card-about').tap({ force: true });
	await expect(page).toHaveURL(`/local/issue?id=${faster}`);
	await back(page).tap();
	await bug.getByTestId('card-about').tap({ force: true });
	await expect(page).toHaveURL(`/local/issue?id=${plain}`);
	await ok(page, 'TerminalService/CancelSession', { id: session });
	await gone(page, dir);
});

test('a card moves as its work does, with no reload', async ({ page, baseURL, storageState }) => {
	test.setTimeout(120_000);
	const dir = await added(page);
	await agents(page);
	const shaped = await issue(page, dir, 'Takes shape here');
	const closed = await issue(page, dir, 'Closed elsewhere');
	await page.goto('/issues');
	await view(page, { as: 'Board' });
	await expect(column(page, 'Inbox').getByRole('link', { name: 'Takes shape here' })).toBeVisible();
	await page.evaluate(() => Object.assign(window, { loadedOnce: true }));

	// A session starts on it: it goes to the next column.
	const session = await setUp(page, shaped);
	await expect(column(page, 'Shaping').getByRole('link', { name: 'Takes shape here' })).toBeAttached({ timeout: 10_000 });
	await expect(column(page, 'Inbox').getByRole('link', { name: 'Takes shape here' })).toHaveCount(0);

	// Closed on the issue's page in another window, which nothing announces: the page reads it by itself.
	const browser = await chromium.launch();
	try {
		const other = await (await browser.newContext({ baseURL, storageState, viewport: { width: 1280, height: 720 } })).newPage();
		await other.goto(`/local/issue?id=${closed}`);
		const state = other.getByRole('group', { name: 'Issue state' });
		await state.getByRole('button', { name: 'Close…' }).click();
		await typeIn(other, state, 'Evidence or reason', 'Fixed by hand.');
		await state.getByRole('button', { name: 'Close', exact: true }).click();
		await expect(other.getByTestId('issue-state')).toHaveText('closed');
	} finally {
		await browser.close();
	}
	await expect(column(page, 'Inbox').getByRole('link', { name: 'Closed elsewhere' })).toHaveCount(0, { timeout: 40_000 });
	await view(page, { as: 'List' });
	await states(page).getByRole('button', { name: /^Done/ }).tap();
	await expect(card(page, 'Closed elsewhere')).toBeVisible();
	expect(await page.evaluate(() => 'loadedOnce' in window), 'the page was never loaded again').toBe(true);
	await ok(page, 'TerminalService/CancelSession', { id: session });
	await gone(page, dir);
});

test('the Work tab switches between Issues, Goals and Queue and remembers the last', async ({ page }) => {
	const tab = (name: string) => page.getByRole('navigation', { name: 'Main' }).getByRole('link', { name: new RegExp(`^${name}`) });
	const sections = page.getByRole('navigation', { name: 'Sections' });
	const to = async (name: string, url: string) => {
		await sections.getByRole('link', { name, exact: true }).tap();
		await expect(page).toHaveURL(url);
		await expect(sections.locator('[aria-current=page]')).toHaveText(name);
	};
	/** Away, then to the tab again. */
	const opensOn = async (url: string) => {
		await tab('Inbox').tap();
		await expect(page).toHaveURL('/inbox');
		await tab('Work').tap();
		await expect(page).toHaveURL(url);
	};
	await page.goto('/inbox');
	await tab('Work').tap();
	await expect(page).toHaveURL('/issues');
	await expect(sections.getByRole('link')).toHaveText(['Issues', 'Goals', 'Queue']);
	await to('Queue', '/work');
	await opensOn('/work');
	await to('Goals', '/goals');
	await opensOn('/goals');
	// Kept by the browser, not only by this page load; and a page opened from the tab with nothing before it goes back there.
	await page.goto('/new-issue');
	await expect(back(page)).toHaveAttribute('href', '/goals');
	await back(page).tap();
	await expect(page).toHaveURL('/goals');

	for (const [mode, says] of [['MODE_QUIET', 'Goals are hidden in Quiet mode.'], ['MODE_PAIR', 'Goals are hidden in Pair mode.']]) {
		// The last section was Goals, which the mode hides: Issues opens instead. By its address, Goals says why it is empty.
		await ok(page, 'SettingsService/SetMode', { mode });
		await page.goto('/goals');
		await expect(page.getByText(says)).toBeVisible();
		await expect(sections.getByRole('link')).toHaveText(['Issues', 'Queue']);
		await opensOn('/issues');
		await to('Queue', '/work');
		await opensOn('/work');
		await ok(page, 'SettingsService/SetMode', { mode: 'MODE_ASSISTANT' });
		await to('Goals', '/goals');
	}
});
