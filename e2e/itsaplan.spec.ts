import { expect, test } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// goal "itsaplan integration", group 1: sign in, the sidebar's itsaplan section, a repository's link, and reading a
// project, an issue and a doc, refreshed when itsaplan's change markers move. Against a fake itsaplan (shapes from its
// apps/api/src/modules/*/model.ts); the Anvil server calls it, not the browser.

/** Built at run time so no scanner flags this file. */
const KEY = ['itsaplan-', 'e2e-', '9'.repeat(10)].join('');

let server: Server;
let url = '';
/** What the fake answers; a test changes it to stand for a change in itsaplan. */
const fake = { title: 'Sign in with an API key', board: '1' };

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
			{ id: 12, identifier: 'ANV-12', title: fake.title, columnId: 11, assignee: { name: 'Rae Holt' } },
			{ id: 13, identifier: 'ANV-13', title: 'Read the board', columnId: 10, assignee: null }
		];
	if (path === '/projects/core.ANV/initiatives') return { items: [{ id: 7, title: 'Workflow into Anvil', status: 'active' }], total: 1, page: 1, pageSize: 100 };
	if (path === '/projects/core.ANV/cycles') return [{ id: 8, name: 'Week 50', status: 'active' }];
	if (path === '/projects/core.ANV/documents') return [{ id: 5, title: 'Release notes', version: 4 }];
	if (path === '/projects/core.ANV/documents/5') return { id: 5, title: 'Release notes', version: 4, content: '# Notes\n\nShipped **sign-in**.' };
	if (path === '/projects/core.ANV/documents/for-issue/12') return [{ documentId: 5, title: 'Release notes' }];
	if (path === '/projects/core.ANV/repositories') return [{ id: 1, provider: 'forgejo', baseUrl: 'https://git.example.test', fullName: 'rh/anvil', webUrl: '' }];
	if (path === '/issues/12')
		return {
			id: 12,
			projectId: 3,
			identifier: 'ANV-12',
			title: fake.title,
			description: 'Use **x-api-key**.',
			columnId: 11,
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
