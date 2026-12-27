// New issue on a phone, in WebKit, the engine an iPhone uses. The desktop's form is issues.spec.ts; both share their
// behaviour (packages/web/src/lib/new-issue/state.svelte.ts).
import { devices, type Page } from '@playwright/test';
import { basename } from 'node:path';
import { expect, PASSWORD, test } from './anvil.ts';
import { editorText } from './editor.ts';
import { api, repo, say, screen } from './goal.ts';
import { agents, ok, onComputer, title } from './phone.ts';

test.use({ ...devices['iPhone 15'] });

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const words = (page: Page) => page.getByRole('textbox', { name: 'The problem' });
const into = (page: Page) => page.getByLabel('Repository', { exact: true });
const issues = async (page: Page) => (await ok(page, 'IssueService/ListIssues', {})).issues as { id: string; title: string; type: string }[];

test('a new issue is written up by the chosen agent, or saved as written with its first line as the title', async ({ page }) => {
	test.setTimeout(120_000);
	const [dir, other] = [repo(), repo()];
	const started: string[] = [];
	page.on('response', async (r) => {
		if (r.url().endsWith('/StartTerminal') && r.ok()) started.push((await r.json()).session.id);
	});
	await agents(page);

	// The only repository there is, is picked already.
	await ok(page, 'LocalService/AddRepo', { path: dir });
	await page.goto('/new-issue');
	await expect(title(page)).toHaveText('New issue');
	await expect(into(page).locator('option:checked')).toHaveText(basename(dir));
	// Of two, none is: the reader says which.
	await ok(page, 'LocalService/AddRepo', { path: other });
	await page.reload();
	await words(page).fill('Reviews of big PRs are slow');
	await expect(into(page).locator('option')).toHaveCount(3);
	await expect(button(page, 'Write it up')).toBeDisabled();
	await expect(button(page, 'Save as written')).toBeDisabled();
	await into(page).selectOption({ label: basename(dir) });

	// Claude Code writes it up; the page says where to follow it.
	const sent = () => page.waitForRequest((r) => r.url().endsWith('/StartTerminal')).then((r) => r.postDataJSON());
	let call = sent();
	await button(page, 'Write it up').tap();
	expect(await call).toMatchObject({ kind: 'claude', cwd: dir, issueType: 'bug', purpose: 'issue', prompt: 'Reviews of big PRs are slow' });
	await expect(page.getByRole('status')).toContainText('Its draft comes to your Inbox');
	await expect(words(page)).toHaveValue('');

	// pi, with the model that was picked, for an idea.
	await button(page, 'Idea').tap();
	await expect(button(page, 'Idea')).toHaveAttribute('aria-pressed', 'true');
	const agent = page.getByLabel('Agent', { exact: true });
	await expect(agent.locator('option').first()).toHaveText('Claude Code');
	const model = (await agent.locator('option').nth(2).textContent())!.replace('pi · ', '');
	await agent.selectOption({ label: `pi · ${model}` });
	await words(page).fill('Reviews on a train');
	call = sent();
	await button(page, 'Start the interview').tap();
	expect(await call).toMatchObject({ kind: 'pi', model, issueType: 'idea' });
	await page.getByRole('link', { name: 'Open session' }).tap();
	await expect.poll(() => started.length).toBe(2);
	await expect(page).toHaveURL(`/local/terminal?id=${encodeURIComponent(started[1])}`);

	// The first one's draft comes to the Inbox.
	await onComputer(page, async () => {
		await page.goto(`/local/terminal?id=${encodeURIComponent(started[0])}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'propose Faster reviews');
		await expect(page.getByTestId('proposal-title')).toHaveText('Faster reviews');
	});
	await page.goto('/inbox');
	await expect(page.getByRole('link', { name: 'Read it: Issue: Faster reviews' })).toBeVisible();

	// Saved as written: the first line is its title, the rest its text; one line is both.
	await page.goto('/new-issue');
	await into(page).selectOption({ label: basename(dir) });
	await button(page, 'Work').tap();
	const save = async (text: string, name: string, body: string) => {
		await words(page).fill(text);
		await button(page, 'Save as written').tap();
		await expect(page.getByRole('status')).toContainText(`Saved: ${name}`);
		await expect(words(page)).toHaveValue('');
		const made = (await issues(page)).find((i) => i.title === name)!;
		expect(made.type).toBe('work');
		const r = await ok(page, 'IssueService/GetIssue', { id: made.id });
		expect(r.issue.body.trim()).toBe(body);
		await expect(page.getByRole('link', { name: 'Open issue' })).toHaveAttribute('href', `/local/issue?id=${encodeURIComponent(made.id)}`);
	};
	await save('Sort the notes\n\nBy date.\nNewest first.', 'Sort the notes', 'By date.\nNewest first.');
	await save('Print the notes', 'Print the notes', 'Print the notes');

	for (const id of started) await ok(page, 'TerminalService/CancelSession', { id });
	for (const path of [dir, other]) await api(page, 'LocalService/RemoveRepo', { path });
});

test('what is typed in New issue outlives a change of layout and a sign-in that ends', async ({ page, browser, baseURL }) => {
	const dirs = [repo(), repo()];
	for (const path of dirs) await ok(page, 'LocalService/AddRepo', { path });
	const { defaultBrowserType: _, ...iPhone } = devices['iPhone 15'];
	const phone = await browser.newContext({ ...iPhone, baseURL, storageState: { cookies: [], origins: [] } });
	const seen = await phone.newPage();
	const signIn = async () => {
		await seen.getByLabel('Password').fill(PASSWORD);
		await button(seen, 'Sign in').tap();
	};
	await seen.goto('/new-issue');
	await signIn();
	await into(seen).selectOption({ label: basename(dirs[1]) });
	await button(seen, 'Work').tap();
	await words(seen).fill('Half an iss');
	const agent = seen.getByLabel('Agent', { exact: true });
	const model = (await agent.locator('option').nth(2).textContent())!;
	await agent.selectOption({ label: model });

	// A computer's window has the same text.
	await onComputer(seen, async () => {
		await expect.poll(() => editorText(seen, 'The problem')).toBe('Half an iss');
		await expect(seen.getByRole('group', { name: 'Type' }).getByRole('button', { name: 'Work' })).toHaveAttribute('aria-pressed', 'true');
	});
	const kept = async () => {
		await expect(words(seen)).toHaveValue('Half an iss');
		await expect(button(seen, 'Work')).toHaveAttribute('aria-pressed', 'true');
		await expect(into(seen).locator('option:checked')).toHaveText(basename(dirs[1]));
		await expect(agent.locator('option:checked')).toHaveText(model);
	};
	await kept();

	await ok(seen, 'AccessService/SignOutEverywhere', {});
	await expect(seen).toHaveURL(/\/sign-in\?to=/, { timeout: 30_000 });
	await signIn();
	await kept();
	await phone.close();
	for (const path of dirs) await api(page, 'LocalService/RemoveRepo', { path });
});
