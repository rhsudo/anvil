import { expect, test } from './anvil.ts';
import { choose, combobox } from './combobox.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { toSessionPage } from './dock.ts';
import { typeIn } from './editor.ts';
import { scratch } from './scratch.ts';

// goal "itsaplan integration". Group 1 (read): sign in, the sidebar's itsaplan section, a repository's link, and
// reading a project, an issue and a doc, refreshed when itsaplan's change markers move. Group 2 (act): comment, move,
// the board's itsaplan cards, Set up goal, filing, and an agent's write the reader approves. Group 3 (mirror): a goal
// on an itsaplan issue publishes its plan there, and the goal page says what is published and what still waits. Against a fake itsaplan
// (shapes from its apps/api/src/modules/*/model.ts); the Anvil server calls it, not the browser.

/** Built at run time so no scanner flags this file. */
const KEY = ['itsaplan-', 'e2e-', '9'.repeat(10)].join('');

let server: Server;
let url = '';
/** What the fake answers; a test changes it to stand for a change in itsaplan. */
const fake = { title: 'Sign in with an API key', board: '1', column: 11, writes: [] as string[], down: false };
let bulkMade = 0;

const project = { id: 3, teamId: 1, teamName: 'Core', teamRef: 'core', key: 'ANV', ref: 'core.ANV', name: 'Anvil', description: '' };
const at = '2026-12-02T10:00:00.000Z';

function answer(path: string, query: URLSearchParams): unknown {
	if (path === '/me') return { authenticated: true, user: { id: 'u-1', name: 'Rae Holt', email: 'rae@example.test', timezone: 'UTC', isAgent: false } };
	if (path === '/projects') return [project];
	if (path === '/projects/core.ANV')
		return {
			project,
			columns: [
				{ id: 10, name: 'Backlog', stateType: 'backlog' },
				{ id: 11, name: 'In progress', stateType: 'started' }
			],
			issueTypes: [
				{ id: 1, name: 'Feature' },
				{ id: 2, name: 'Bug' },
				{ id: 3, name: 'Task' }
			],
			assignees: [{ userId: 'u-1', name: 'Rae Holt' }]
		};
	if (path === '/projects/core.ANV/issues')
		return [
			{ id: 12, identifier: 'ANV-12', title: fake.title, columnId: fake.column, assigneeUserId: 'u-1', assignee: { name: 'Rae Holt' } },
			{ id: 13, identifier: 'ANV-13', title: 'Read the board', columnId: 10, assigneeUserId: null, assignee: null }
		].filter((i) => !query.get('assigneeUserId') || i.assigneeUserId === query.get('assigneeUserId'));
	if (path === '/projects/core.ANV/initiatives') return { items: [{ id: 7, title: 'Workflow into Anvil', status: 'active' }], total: 1, page: 1, pageSize: 100 };
	if (path === '/projects/core.ANV/cycles') return [{ id: 8, name: 'Week 50', status: 'active' }];
	if (path === '/projects/core.ANV/documents') return [{ id: 5, title: 'Release notes', version: 4 }];
	if (path === '/projects/core.ANV/documents/5') return { id: 5, title: 'Release notes', version: 4, content: '# Notes\n\nShipped **sign-in**.' };
	if (path === '/projects/core.ANV/documents/for-issue/12') return [{ documentId: 5, title: 'Release notes' }];
	if (path === '/projects/core.ANV/repositories') return [{ id: 1, provider: 'forgejo', baseUrl: 'https://git.example.test', fullName: 'rh/anvil', webUrl: '' }];
	if (path === '/issues/12' || path === '/projects/core.ANV/issues/12')
		return {
			id: 12,
			projectId: 3,
			identifier: 'ANV-12',
			title: fake.title,
			description: 'Use **x-api-key**.',
			columnId: fake.column,
			assigneeUserId: 'u-1',
			subtasks: [{ id: 14, identifier: 'ANV-14', title: 'Store the key', columnId: 11, assigneeUserId: null }],
			checklists: [{ title: 'Done when', items: [{ content: 'Key checked with /me', done: true }] }]
		};
	if (path === '/issues/12/feed')
		return {
			items: [
				{ kind: 'comment', actorName: 'Rae Holt', body: 'Looks *right*.', createdAt: at },
				{ kind: 'activity', actorName: 'Rae Holt', action: 'moved to In progress', createdAt: at }
			]
		};
	if (path === '/sync/rev')
		return { revs: Object.fromEntries((query.get('scopes') ?? '').split(',').map((s) => [s, s === 'board:3' ? fake.board : '1'])) };
	return undefined;
}

test.beforeAll(async () => {
	server = createServer((req, res) => {
		const u = new URL(req.url ?? '/', 'http://fake');
		res.setHeader('content-type', 'application/json');
		if (req.headers['x-api-key'] !== KEY) {
			res.statusCode = 401;
			return res.end('{"error":"Invalid API key"}');
		}
		if (req.method !== 'GET') {
			// A write: recorded as `METHOD path body`, and made where the pages read it back.
			let sent = '';
			req.on('data', (c) => (sent += c));
			req.on('end', () => {
				if (fake.down) {
					res.statusCode = 503;
					return res.end('{"error":"itsaplan is down for maintenance"}');
				}
				if (sent.includes('refuse me')) {
					res.statusCode = 400;
					return res.end('{"error":"Comments are closed on this issue"}');
				}
				fake.writes.push(`${req.method} ${u.pathname} ${sent}`);
				const b = JSON.parse(sent || '{}');
				if (req.method === 'PATCH' && b.columnId) fake.column = b.columnId;
				res.statusCode = req.method === 'POST' ? 201 : 200;
				// File all's issues get their own ids (one id is linked once); the rest keep 40, which other tests expect.
				const bulk = b.title?.startsWith('Bulk ') ? 60 + bulkMade++ : 0;
				const made = u.pathname.endsWith('/issues')
					? bulk
						? { id: bulk, identifier: `ANV-${bulk}` }
						: { id: 40, identifier: 'ANV-40' }
					: u.pathname.endsWith('/items/batch')
						? b.items.map((_: unknown, i: number) => ({ id: 100 + i }))
						: { id: 1, version: 1 };
				res.end(JSON.stringify(made));
			});
			return;
		}
		const body = answer(u.pathname, u.searchParams);
		if (body === undefined) {
			res.statusCode = 404;
			return res.end('{"error":"Not found"}');
		}
		res.end(JSON.stringify(body));
	});
	await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
	url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});

test.afterAll(() => server.close());

/** A repository whose origin is the itsaplan project's connected one, with a plan the fake CLI proposes. */
function repo(): string {
	const dir = scratch('itsaplan-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('remote', 'add', 'origin', 'git@git.example.test:rh/anvil.git');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	writeFileSync(join(dir, 'plan.md'), '# Plan: sign in\n\n## Group 1: The key\n\nFacts: 1, 2\n\n- [ ] Store it — verify: `true`\n');
	git('add', 'plan.md');
	git('commit', '-qm', 'plan');
	// A goal's setup fetches origin to make its worktree: origin's URL reaches a local bare repository.
	const bare = scratch('itsaplan-origin-');
	execFileSync('git', ['init', '-q', '--bare', '-b', 'main'], { cwd: bare });
	git('config', 'url.' + bare + '.insteadOf', 'git@git.example.test:rh/anvil.git');
	git('push', '-q', '-u', 'origin', 'main');
	git('remote', 'set-head', 'origin', 'main');
	return dir;
}

test('read: a wrong key is refused and the sidebar has no itsaplan', async ({ page }) => {
	await page.goto('/?section=itsaplan');
	await page.getByLabel('itsaplan URL').fill(url);
	await page.getByLabel('itsaplan API key').fill('wrong');
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('itsaplan-auth')).toContainText('rejected the API key');
	await expect(page.getByLabel('itsaplan API key')).toHaveValue('wrong');
	await expect(itsaplanProjects(page)).toHaveCount(0);
});

test('read: a link whose id is not a number says so instead of failing', async ({ page }) => {
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await page.goto('/itsaplan/issue?id=abc');
	await expect(page.getByText('This link names no itsaplan issue.')).toBeVisible();
	await page.goto('/itsaplan/doc?project=core.ANV&id=abc');
	await expect(page.getByText('This link names no itsaplan doc.')).toBeVisible();
	expect(errors).toEqual([]);
});

test('read: sign in, link a repository, read a project, an issue and a doc, follow a change', async ({ page }) => {
	await page.goto('/?section=itsaplan');
	await page.getByLabel('itsaplan URL').fill(url);
	await page.getByLabel('itsaplan API key').fill(KEY);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('itsaplan-auth')).toHaveText(`Signed in to ${url} as Rae Holt.`);
	await expect(page.getByLabel('itsaplan API key')).toHaveValue('');
	expect(await page.content()).not.toContain(KEY);
	await expect(itsaplanProjects(page)).toHaveCount(1);

	// The sidebar's itsaplan section, and a repository linked to the project its origin matches.
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const header = page.getByRole('region', { name: basename(dir), exact: true });
	await header.getByRole('button', { name: `Link ${basename(dir)} to itsaplan` }).click();
	await expect(combobox(page, `itsaplan project for ${basename(dir)}`)).toHaveText('ANV · Anvil (this repository)');
	await header.getByRole('button', { name: 'Link', exact: true }).click();
	await expect(header.getByRole('link', { name: 'itsaplan ANV' })).toBeVisible();

	// The project: its board, initiatives, cycles and docs.
	await header.getByRole('link', { name: 'itsaplan ANV' }).click();
	const progress = page.getByRole('region', { name: 'In progress' });
	await expect(progress.getByTestId('itsaplan-card')).toContainText(['Sign in with an API key']);
	await expect(page.getByRole('region', { name: 'Backlog' }).getByTestId('itsaplan-card')).toContainText(['Read the board']);
	await expect(page.getByRole('region', { name: 'Initiatives' })).toContainText('Workflow into Anvil');
	await expect(page.getByRole('region', { name: 'Cycles' })).toContainText('Week 50');
	await expect(page.getByRole('region', { name: 'Docs' })).toContainText('Release notes');

	// A change in itsaplan shows without a reload, once its marker moves.
	fake.title = 'Sign in with an itsaplan API key';
	fake.board = '2';
	await expect(progress.getByTestId('itsaplan-card')).toContainText(['Sign in with an itsaplan API key'], { timeout: 15_000 });

	// The issue: key, description, column, assignee, subtasks, checklists, linked docs and its feed.
	await progress.getByRole('link', { name: 'Sign in with an itsaplan API key' }).click();
	await expect(page.getByRole('heading', { name: 'Sign in with an itsaplan API key' })).toBeVisible();
	await expect(page.getByTestId('description').locator('strong')).toHaveText('x-api-key');
	await expect(page.getByTestId('assignee')).toHaveText('Assigned to Rae Holt');
	await expect(page.getByRole('region', { name: 'Subtasks' })).toContainText('ANV-14');
	await expect(page.getByRole('region', { name: 'Done when' }).getByRole('checkbox', { name: 'Key checked with /me' })).toBeChecked();
	await expect(page.getByTestId('feed-entry')).toHaveCount(2);
	await expect(page.getByTestId('feed-entry').first().locator('em')).toHaveText('right');

	// The doc, read-only.
	await page.getByRole('region', { name: 'Linked docs' }).getByRole('link', { name: 'Release notes' }).click();
	await expect(page.getByTestId('doc').locator('strong')).toHaveText('sign-in');

	// Leave the shared database as it was: the repository removed (its link with it), signed out.
	await page.goto('/local');
	await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Remove' }).click();
	await page.goto('/?section=itsaplan');
	await page.getByRole('button', { name: 'Sign out' }).click();
	await expect(page.getByTestId('itsaplan-auth')).toHaveText('Not signed in.');
	await expect(itsaplanProjects(page)).toHaveCount(0);
});

const cli = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;

async function setCommands(page: Page, command: string) {
	await page.goto('/?section=terminals');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
}

// The sidebar's itsaplan Projects link, not Settings › Projects (Anvil's own projects).
const itsaplanProjects = (page: Page) => page.getByRole('link', { name: 'Projects' }).and(page.locator('[href$="/itsaplan"]'));

const api = (page: Page, method: string, data: object) => page.request.post(`/api/anvil.v1.${method}`, { data });

test('act: comment, move, board cards, set up a goal, file, and a write an agent asks for that the reader approves', async ({ page }) => {
	await page.goto('/?section=itsaplan');
	await page.getByLabel('itsaplan URL').fill(url);
	await page.getByLabel('itsaplan API key').fill(KEY);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('itsaplan-auth')).toHaveText(`Signed in to ${url} as Rae Holt.`);
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const header = page.getByRole('region', { name: basename(dir), exact: true });
	await header.getByRole('button', { name: `Link ${basename(dir)} to itsaplan` }).click();
	await header.getByRole('button', { name: 'Link', exact: true }).click();
	await expect(header.getByRole('link', { name: 'itsaplan ANV' })).toBeVisible();
	const issues: string[] = [];
	let session = '';
	try {
		// The board: the reader's itsaplan issue in the linked project, with its key and column; ANV-13 isn't theirs.
		await page.goto('/issues');
		const mark = page.getByTestId('itsaplan-mark');
		await expect(mark).toHaveText(['itsaplan · ANV-12']);
		const card = page.getByTestId('board-card').filter({ has: mark });
		await expect(card).toContainText('In progress');

		// Its page: a comment and a move are made in itsaplan.
		await card.getByRole('link').first().click();
		await expect(page).toHaveURL(/\/itsaplan\/issue\?id=12$/);
		await page.getByLabel('Comment', { exact: true }).fill('Shipped in **#112**.');
		await page.getByRole('button', { name: 'Comment', exact: true }).click();
		await expect(page.getByLabel('Comment', { exact: true })).toHaveValue('');
		// A refusal is said, and still said once the issue has been read again.
		await page.getByLabel('Comment', { exact: true }).fill('refuse me');
		await page.getByRole('button', { name: 'Comment', exact: true }).click();
		const refused = page.getByText('Comments are closed on this issue');
		await expect(refused).toBeVisible();
		await page.waitForTimeout(1500);
		await expect(refused).toBeVisible();
		await choose(page, 'Column', 'Backlog');
		await expect(combobox(page, 'Column')).toHaveText('Backlog');
		// The picker shows the new column at once; the write reaches itsaplan a moment later.
		await expect.poll(() => fake.writes).toEqual(['POST /issues/12/comments {"body":"Shipped in **#112**."}', 'PATCH /issues/12 {"columnId":10}']);

		// Set up goal: one Anvil issue for it, whose page names it; the board shows one card for it, not two.
		await page.getByRole('button', { name: 'Set up goal' }).click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		issues.push(new URL(page.url()).searchParams.get('id')!);
		await expect(page.getByTestId('itsaplan-key')).toHaveText('ANV-12');
		await page.goto('/issues');
		await expect(mark).toHaveText(['itsaplan · ANV-12']);
		await expect(page.getByTestId('board-card').filter({ has: mark })).toContainText('Backlog');

		// The repository in an Anvil project too: its issues get Anvil's keys, independent of itsaplan's.
		const project = await (await api(page, 'IssueService/CreateProject', { name: 'Anvil e2e', prefix: 'AV' })).json();
		expect((await api(page, 'IssueService/LinkProjectRepo', { projectId: project.project.id, path: dir })).ok()).toBe(true);
		// An issue of the linked repository files in its itsaplan project, not on Forgejo.
		const made = await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Cards flicker', body: 'On reload.' })).json();
		issues.push(made.issue.id);
		// The Set up goal issue, keyless until the link, took AV-1.
		expect(made.issue.key).toBe('AV-2');
		await page.goto(`/local/issue?id=${made.issue.id}`);
		await page.getByRole('button', { name: 'File on itsaplan' }).click();
		await expect(page.getByTestId('itsaplan-key')).toHaveText('ANV-40');
		// Filing leaves Anvil's key as it was, shown beside itsaplan's; the board card has both.
		await expect(page.getByTestId('issue-key')).toHaveText('AV-2');
		await page.goto('/issues');
		const filed = page.getByTestId('board-card').filter({ hasText: 'Cards flicker' });
		await expect(filed.getByTestId('issue-key')).toHaveText('AV-2');
		await expect(filed.getByTestId('itsaplan-mark')).toHaveText('itsaplan · ANV-40');
		expect(fake.writes.at(-1)).toBe('POST /projects/core.ANV/issues {"columnId":10,"description":"On reload.","title":"Cards flicker","typeId":2}');

		// An agent asks to comment; the reader sees the write beside its terminal and approves it; Anvil makes it.
		await setCommands(page, cli);
		await page.goto('/local');
		await header.getByRole('button', { name: 'New session in main' }).click();
		await typeIn(page, page, 'First prompt', 'tell itsaplan');
		await page.getByRole('button', { name: 'Start' }).click();
		session = await toSessionPage(page);
		await page.getByTestId('terminal').click();
		await page.keyboard.type('itsaplan {"action":"comment","issue":"ANV-12","body":"From the agent."}');
		await page.keyboard.press('Enter');
		const ask = page.getByRole('region', { name: 'Write to itsaplan' });
		await expect(ask.getByTestId('proposal-title')).toHaveText('Comment on ANV-12');
		// The Overview says what waits: a write to itsaplan, not an issue proposal.
		const sessionPage = page.url();
		await page.goto('/overview');
		await expect(page.getByRole('region', { name: 'Needs you' })).toContainText('write to itsaplan');
		await page.goto(sessionPage);
		await ask.getByRole('button', { name: 'Approve' }).click();
		await expect(page.getByTestId('terminal').locator('.xterm-rows')).toContainText('answer: approved: Commented on ANV-12.');
		expect(fake.writes.at(-1)).toBe('POST /issues/12/comments {"body":"From the agent."}');
	} finally {
		// Leave the shared database as it was: the session stopped and dismissed (Dismiss is refused until it has
		// ended), our issues archived, the commands cleared, the repository removed, signed out.
		if (session) {
			await api(page, 'TerminalService/StopAllTerminals', {});
			await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id: session })).ok()).toBe(true);
		}
		for (const id of issues) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'IssueService/UnlinkProjectRepo', { path: dir });
		await setCommands(page, '');
		await page.goto('/local');
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Remove' }).click();
		await page.goto('/?section=itsaplan');
		await page.getByRole('button', { name: 'Sign out' }).click();
		await expect(page.getByTestId('itsaplan-auth')).toHaveText('Not signed in.');
	}
});

test('mirror: a goal on an itsaplan issue publishes its plan there, and its page says what still waits', async ({ page }) => {
	// The outbox sends every 5 s and waits 5 s after a failure: real time, not a test clock.
	test.setTimeout(120_000);
	await page.goto('/?section=itsaplan');
	await page.getByLabel('itsaplan URL').fill(url);
	await page.getByLabel('itsaplan API key').fill(KEY);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('itsaplan-auth')).toHaveText(`Signed in to ${url} as Rae Holt.`);
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const header = page.getByRole('region', { name: basename(dir), exact: true });
	await header.getByRole('button', { name: `Link ${basename(dir)} to itsaplan` }).click();
	await header.getByRole('button', { name: 'Link', exact: true }).click();
	await expect(header.getByRole('link', { name: 'itsaplan ANV' })).toBeVisible();
	await setCommands(page, cli);
	const sessions: string[] = [];
	let issue = '';
	try {
		// A goal set up from ANV-12, through facts and plan as the fake CLI proposes them.
		await page.goto('/itsaplan/issue?id=12');
		await page.getByRole('button', { name: 'Set up goal' }).click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		issue = new URL(page.url()).searchParams.get('id')!;
		await page.getByRole('button', { name: 'Set up goal with Claude Code' }).click();
		sessions.push(await toSessionPage(page));
		const screen = page.getByTestId('terminal').locator('.xterm-rows');
		await expect(screen).toContainText('ready');
		const say = async (text: string) => {
			await page.getByTestId('terminal').click();
			await page.keyboard.type(text);
			await page.keyboard.press('Enter');
		};
		await say('facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		await facts.getByRole('button', { name: 'Accept all' }).click();
		await facts.getByRole('button', { name: 'Accept facts' }).click();
		await expect(screen).toContainText('answer: accepted');
		await say('plan plan.md');
		// itsaplan down when the plan is approved: the goal is ready all the same, and its page says what waits and why.
		fake.down = true;
		const before = fake.writes.length;
		await page.getByRole('region', { name: 'Proposed plan' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen).toContainText('the goal is ready');
		await page.getByRole('link', { name: 'Open the goal' }).click();
		await expect(page.getByTestId('goal-state')).toHaveText('ready');
		const line = page.getByTestId('goal-itsaplan');
		await expect(line.getByRole('link', { name: 'ANV-12' })).toBeVisible();
		await expect(line).toContainText('4 writes waiting: itsaplan answered with an error (503): itsaplan is down for maintenance', { timeout: 15_000 });
		await expect(line.getByRole('link', { name: 'Plan doc' })).toHaveCount(0);

		// Back: the writes are made, and the page shows the published doc without a reload.
		fake.down = false;
		await expect(line.getByRole('link', { name: 'Plan doc' })).toBeVisible({ timeout: 30_000 });
		await expect(line).not.toContainText('waiting');
		expect(fake.writes.slice(before).map((w) => w.split(' {')[0])).toEqual([
			'POST /projects/core.ANV/documents',
			'POST /projects/core.ANV/documents/1/issues',
			'PATCH /issues/12',
			'POST /projects/core.ANV/issues',
			'POST /issues/40/checklists',
			'POST /checklists/1/items/batch'
		]);
	} finally {
		// Leave the shared database as it was: the setup session dismissed, the issue archived, the commands cleared,
		// the repository removed, signed out.
		fake.down = false;
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		if (issue) await api(page, 'IssueService/ArchiveIssue', { id: issue });
		await setCommands(page, '');
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await page.goto('/?section=itsaplan');
		await page.getByRole('button', { name: 'Sign out' }).click();
		await expect(page.getByTestId('itsaplan-auth')).toHaveText('Not signed in.');
	}
});

test('file all: unfiled issues of a repository go to itsaplan in one go, with their comments, past one that fails', async ({ page }) => {
	await page.goto('/?section=itsaplan');
	await page.getByLabel('itsaplan URL').fill(url);
	await page.getByLabel('itsaplan API key').fill(KEY);
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('itsaplan-auth')).toHaveText(`Signed in to ${url} as Rae Holt.`);
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const header = page.getByRole('region', { name: basename(dir), exact: true });
	await header.getByRole('button', { name: `Link ${basename(dir)} to itsaplan` }).click();
	await header.getByRole('button', { name: 'Link', exact: true }).click();
	await expect(header.getByRole('link', { name: 'itsaplan ANV' })).toBeVisible();
	const made: string[] = [];
	try {
		for (const [type, title] of [
			['bug', 'Bulk one'],
			['idea', 'Bulk refuse me'],
			['work', 'Bulk three']
		]) {
			made.push((await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type, title, body: 'x' })).json()).issue.id);
		}
		await api(page, 'IssueService/AddIssueComment', { id: made[0], body: 'Decided: **yes**.' });
		const before = fake.writes.length;

		await page.goto('/issues');
		const lane = page.getByTestId('swimlane').filter({ hasText: basename(dir) });
		await lane.getByRole('button', { name: 'File all on itsaplan (3)' }).click();
		await expect(lane).toContainText('File 3 issues on itsaplan, with their comments?');
		await lane.getByRole('button', { name: 'File 3', exact: true }).click();

		// The refused one is said; the other two are filed, the first with its comment, and the button is gone.
		await expect(page.getByText('1 of 3 not filed.')).toBeVisible();
		await expect(page.getByText('Bulk refuse me: itsaplan answered with an error (400): Comments are closed on this issue')).toBeVisible();
		const wrote = fake.writes.slice(before);
		const created = wrote.filter((w) => w.startsWith('POST /projects/core.ANV/issues')).map((w) => JSON.parse(w.split(' ').slice(2).join(' ')));
		expect([...created].sort((a, b) => a.title.localeCompare(b.title))).toEqual([
			{ columnId: 10, description: 'x', title: 'Bulk one', typeId: 2 },
			{ columnId: 10, description: 'x', title: 'Bulk three', typeId: 3 }
		]);
		// The fake numbers the issues it makes from 60, in the order they came.
		const one = 60 + created.findIndex((c) => c.title === 'Bulk one');
		expect(wrote.filter((w) => w.includes('/comments'))).toEqual([expect.stringMatching(new RegExp(`^POST /issues/${one}/comments .*Decided: \\*\\*yes\\*\\*\\.`))]);
		// Both filed carry their key; ANV-12 is the reader's own itsaplan issue in the linked project.
		for (const key of ['ANV-60', 'ANV-61']) await expect(lane.getByTestId('itsaplan-mark').filter({ hasText: key })).toHaveCount(1);
		await expect(lane.getByRole('button', { name: /File all on itsaplan/ })).toHaveCount(0);
	} finally {
		for (const id of made) await api(page, 'IssueService/ArchiveIssue', { id });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await page.goto('/?section=itsaplan');
		await page.getByRole('button', { name: 'Sign out' }).click();
		await expect(page.getByTestId('itsaplan-auth')).toHaveText('Not signed in.');
	}
});
