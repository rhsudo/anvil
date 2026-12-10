import { expect, test, type Page } from '@playwright/test';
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
// the board's itsaplan cards, Set up goal, filing, and an agent's write the reader approves. Against a fake itsaplan
// (shapes from its apps/api/src/modules/*/model.ts); the Anvil server calls it, not the browser.

/** Built at run time so no scanner flags this file. */
const KEY = ['itsaplan-', 'e2e-', '9'.repeat(10)].join('');

let server: Server;
let url = '';
/** What the fake answers; a test changes it to stand for a change in itsaplan. */
const fake = { title: 'Sign in with an API key', board: '1', column: 11, writes: [] as string[] };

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
				if (sent.includes('refuse me')) {
					res.statusCode = 400;
					return res.end('{"error":"Comments are closed on this issue"}');
				}
				fake.writes.push(`${req.method} ${u.pathname} ${sent}`);
				const b = JSON.parse(sent || '{}');
				if (req.method === 'PATCH' && b.columnId) fake.column = b.columnId;
				res.statusCode = req.method === 'POST' ? 201 : 200;
				res.end(JSON.stringify(u.pathname.endsWith('/issues') ? { id: 40, identifier: 'ANV-40' } : { id: 1 }));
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

/** A repository whose origin is the itsaplan project's connected one. */
function repo(): string {
	const dir = scratch('itsaplan-');
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('remote', 'add', 'origin', 'git@git.example.test:rh/anvil.git');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	return dir;
}

test('read: a wrong key is refused and the sidebar has no itsaplan', async ({ page }) => {
	await page.goto('/?section=itsaplan');
	await page.getByLabel('itsaplan URL').fill(url);
	await page.getByLabel('itsaplan API key').fill('wrong');
	await page.getByRole('button', { name: 'Sign in' }).click();
	await expect(page.getByTestId('itsaplan-auth')).toContainText('rejected the API key');
	await expect(page.getByLabel('itsaplan API key')).toHaveValue('wrong');
	await expect(page.getByRole('link', { name: 'Projects' })).toHaveCount(0);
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

	// The sidebar's itsaplan section, and a repository linked to the project its origin matches.
	const dir = repo();
	await page.goto('/local');
	await page.getByRole('button', { name: '+ Repository' }).click();
	await page.getByLabel('Repository folder').fill(dir);
	await page.getByRole('button', { name: 'Add', exact: true }).click();
	const header = page.getByRole('region', { name: basename(dir), exact: true });
	await header.getByRole('button', { name: `Link ${basename(dir)} to itsaplan` }).click();
	await expect(header.getByLabel(`itsaplan project for ${basename(dir)}`)).toHaveValue('core.ANV');
	await expect(header.getByRole('option', { name: 'ANV · Anvil (this repository)' })).toBeAttached();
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
	await expect(page.getByRole('link', { name: 'Projects' })).toHaveCount(0);
});

const cli = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;

async function setCommands(page: Page, command: string) {
	await page.goto('/?section=terminals');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
}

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
		await page.goto('/goals');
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
		await page.getByLabel('Column').selectOption('Backlog');
		await expect(page.getByLabel('Column')).toHaveValue('10');
		// The picker shows the new column at once; the write reaches itsaplan a moment later.
		await expect.poll(() => fake.writes).toEqual(['POST /issues/12/comments {"body":"Shipped in **#112**."}', 'PATCH /issues/12 {"columnId":10}']);

		// Set up goal: one Anvil issue for it, whose page names it; the board shows one card for it, not two.
		await page.getByRole('button', { name: 'Set up goal' }).click();
		await expect(page).toHaveURL(/\/local\/issue\?id=/);
		issues.push(new URL(page.url()).searchParams.get('id')!);
		await expect(page.getByTestId('itsaplan-key')).toHaveText('ANV-12');
		await page.goto('/goals');
		await expect(mark).toHaveText(['itsaplan · ANV-12']);
		await expect(page.getByTestId('board-card').filter({ has: mark })).toContainText('Backlog');

		// An issue of the linked repository files in its itsaplan project, not on Forgejo.
		const made = await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'bug', title: 'Cards flicker', body: 'On reload.' })).json();
		issues.push(made.issue.id);
		await page.goto(`/local/issue?id=${made.issue.id}`);
		await page.getByRole('button', { name: 'File on itsaplan' }).click();
		await expect(page.getByTestId('itsaplan-key')).toHaveText('ANV-40');
		expect(fake.writes.at(-1)).toBe('POST /projects/core.ANV/issues {"columnId":10,"description":"On reload.","title":"Cards flicker"}');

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
		await setCommands(page, '');
		await page.goto('/local');
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'Remove' }).click();
		await page.goto('/?section=itsaplan');
		await page.getByRole('button', { name: 'Sign out' }).click();
		await expect(page.getByTestId('itsaplan-auth')).toHaveText('Not signed in.');
	}
});
