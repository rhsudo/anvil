// Projects and Anvil keys (goal every-anvil-issue-gets-a-key-of-its-own): with no forge or model, Settings ›
// Projects makes a project and links a repository; its issues get keys, shown on the board, the issue page, the goal
// page and the inbox.
import { test, expect } from './anvil.ts';
import { choose } from './combobox.ts';
import { api, fake, repo, screen, setCommands } from './goal.ts';
import { basename } from 'node:path';

test('projects: a project keys its repository issues, shown on every screen', async ({ page }) => {
	const dir = repo();
	const sessions: string[] = [];
	await setCommands(page, fake);
	try {
		const added = await api(page, 'LocalService/AddRepo', { path: dir });
		expect(added.ok(), await added.text()).toBe(true);
		const path = (await added.json()).path as string;

		// Settings › Projects: the server checks the prefix, and a taken one names its project.
		await page.goto('/?section=projects');
		const make = async (name: string, prefix: string) => {
			await page.getByLabel('Project name').fill(name);
			await page.getByLabel('Key prefix').fill(prefix);
			await page.getByRole('button', { name: 'Create' }).click();
		};
		await make('Lower', 'anvi');
		await expect(page.getByRole('alert')).toContainText('must be 1 to 10 upper-case letters');
		await make('Anvil', 'ANVI');
		const anvil = page.getByTestId('project-ANVI');
		await expect(anvil).toContainText('Anvil · ANVI');
		await expect(page.getByRole('alert')).toHaveCount(0);
		await make('Again', 'ANVI');
		await expect(page.getByRole('alert')).toContainText('is the project "Anvil"\'s already');
		await choose(page, 'Repository for Anvil', `${basename(dir)} · ${path}`);
		await anvil.getByRole('button', { name: 'Link' }).click();
		await expect(anvil).toContainText(path);

		// Keys: two issues made in the linked repository.
		const create = async (title: string) => (await (await api(page, 'IssueService/CreateIssue', { cwd: dir, type: 'work', title, body: 'B.' })).json()).issue;
		const one = await create('Read the board');
		const two = await create('Write the readme');
		expect([one.key, two.key]).toEqual(['ANVI-1', 'ANVI-2']);

		await page.goto('/issues');
		const card = (title: string) => page.getByTestId('board-card').filter({ hasText: title });
		await expect(card('Read the board').getByTestId('issue-key')).toHaveText('ANVI-1');
		await expect(card('Write the readme').getByTestId('issue-key')).toHaveText('ANVI-2');

		await page.goto(`/local/issue?id=${one.id}`);
		await expect(page.getByTestId('issue-key')).toHaveText('ANVI-1');

		// A goal on ANVI-2: its page names the key, and so does its session's inbox message.
		const shot = await api(page, 'GoalService/OneShot', { issueId: two.id, kind: 'claude', openPr: false });
		expect(shot.ok(), await shot.text()).toBe(true);
		const { goal, sessionId } = await shot.json();
		sessions.push(sessionId);
		await page.goto(`/local/goal?id=${goal.id}`);
		await expect(page.getByTestId('issue-key')).toHaveText('ANVI-2');
		// The key at the top opens the issue.
		await page.getByRole('link', { name: 'ANVI-2', exact: true }).click();
		await expect(page).toHaveURL(`/local/issue?id=${two.id}`);

		await page.goto(`/local/terminal?id=${encodeURIComponent(sessionId)}`);
		await expect(screen(page)).toContainText('--session-id');
		await page.getByTestId('terminal').click();
		await page.keyboard.type(`tool inbox_send ${JSON.stringify({ subject: 'Keys', body: 'Hello.' })}`);
		await page.keyboard.press('Enter');
		await expect(screen(page)).toContainText('Sent: message');
		await page.goto('/inbox');
		await page.getByTestId('inbox-thread').filter({ hasText: 'Keys' }).click();
		await expect(page.getByTestId('inbox-message').getByTestId('issue-key')).toHaveText('ANVI-2');

		// Unlinked, the repository leaves the project; its issues keep their keys.
		await page.goto('/?section=projects');
		await anvil.getByRole('button', { name: `Unlink ${basename(path)}` }).click();
		await expect(anvil).toContainText('No repositories yet.');
		await page.goto(`/local/issue?id=${one.id}`);
		await expect(page.getByTestId('issue-key')).toHaveText('ANVI-1');
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'IssueService/UnlinkProjectRepo', { path: dir });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});
