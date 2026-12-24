import { expect, test } from './anvil.ts';
import { choose } from './combobox.ts';
import type { Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { toSessionPage } from './dock.ts';
import { api, fake, PLAN, repo, say, screen, setCommands } from './goal.ts';

// A lane's page (initiatives are first-class, group 2): reached from its board row; its header, its goal edited on
// Overview, issues added and moved on Issues through SetIssueLane, the changes on Activity, and its issues' PRs and CI
// one click away. Forgejo only as an address for the linked PR.

const json = async (page: Page, method: string, body: object) => (await api(page, method, body)).json();

test("a lane's page shows its progress and moves its issues", async ({ page }) => {
	const dir = repo();
	try {
		const added = await json(page, 'LocalService/AddRepo', { path: dir });
		const issue = async (title: string) => (await json(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title, body: 'B.' })).issue.id as string;
		const [a, b] = [await issue('Write the lane page'), await issue('Link it from the board')];
		const lane = async (name: string) => (await json(page, 'IssueService/CreateLane', { cwd: added.path, name })).lane.id as string;
		const [alpha, beta] = [await lane('Alpha'), await lane('Beta')];
		expect((await api(page, 'IssueService/SetIssueLane', { id: a, laneId: alpha })).ok()).toBe(true);
		expect((await api(page, 'SettingsService/UpdateSettings', { settings: { forgejoBaseUrl: 'https://forge.test' } })).ok()).toBe(true);
		expect((await api(page, 'IssueService/LinkIssuePr', { id: a, url: 'https://forge.test/rh/anvil/pulls/7' })).ok()).toBe(true);

		// From the board's row to the lane's page: its header.
		await page.goto('/issues');
		await page.locator(`[id="${dir}"]`).getByTestId('lane-name').getByText('Alpha', { exact: true }).click();
		await expect(page).toHaveURL(new RegExp(`/lane\\?id=${alpha}$`));
		await expect(page.getByTestId('lane-state')).toHaveText('planned');
		await expect(page.getByTestId('lane-started')).toHaveText('Not started');
		await expect(page.getByTestId('lane-progress')).toHaveText('0 of 1');

		// Overview: the goal, edited.
		await page.getByRole('button', { name: 'Edit' }).click();
		await page.getByLabel('Lane goal (markdown)').fill('# Ship the lane page\n\nOne place per lane.');
		await page.getByRole('button', { name: 'Save' }).click();
		await expect(page.getByTestId('lane-goal').getByRole('heading', { name: 'Ship the lane page' })).toBeVisible();

		// Issues: the PR and its CI one click away.
		const tabs = page.getByRole('tablist', { name: 'Lane sections' });
		await tabs.getByRole('tab', { name: /Issues/ }).click();
		await expect(page.getByTestId('lane-issue')).toHaveCount(1);
		await expect(page.getByTestId('lane-ci')).toHaveAttribute('href', '/pr/rh/anvil/7?tab=checks');
		await page.getByTestId('lane-pr').click();
		await expect(page).toHaveURL(/\/pr\/rh\/anvil\/7$/);
		await page.goBack();
		await tabs.getByRole('tab', { name: /Issues/ }).click();

		// Add B from No lane.
		await choose(page, 'Add an issue', 'Link it from the board');
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByTestId('lane-issue')).toHaveCount(2);
		await expect(page.getByTestId('lane-progress')).toHaveText('0 of 2');

		// Activity: B's lane change first, the goal edit listed.
		await tabs.getByRole('tab', { name: /Activity/ }).click();
		const events = page.getByTestId('lane-event');
		await expect(events.first()).toContainText('Link it from the board');
		await expect(events.first()).toContainText('lane');
		await expect(events.filter({ hasText: 'Lane' }).filter({ hasText: 'goal' })).toHaveCount(1);

		// Issues: A to Beta, B to No lane; the lane is empty and the issues are where they were moved.
		await tabs.getByRole('tab', { name: /Issues/ }).click();
		await choose(page, 'Move Write the lane page', 'Beta');
		await expect(page.getByTestId('lane-issue')).toHaveCount(1);
		await choose(page, 'Move Link it from the board', 'No lane');
		await expect(page.getByTestId('lane-issue')).toHaveCount(0);
		expect((await json(page, 'IssueService/GetIssue', { id: a })).issue.laneId).toBe(beta);
		expect((await json(page, 'IssueService/GetIssue', { id: b })).issue.laneId).toBeUndefined();
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

// Group 3: the Progress tab draws Anvil's numbers: done of total, a pace and a finish once one issue is closed, the
// issues by state, the reader as the one who closed it, and a burnup day's values on hover.
test("a lane's Progress tab shows its burnup, states and people", async ({ page }) => {
	const dir = repo();
	try {
		const added = await json(page, 'LocalService/AddRepo', { path: dir });
		const gamma = (await json(page, 'IssueService/CreateLane', { cwd: added.path, name: 'Gamma' })).lane.id as string;
		const ids: string[] = [];
		for (const title of ['Draw the burnup', 'Count the states', 'List the people']) {
			const id = (await json(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title, body: 'B.' })).issue.id as string;
			expect((await api(page, 'IssueService/SetIssueLane', { id, laneId: gamma })).ok()).toBe(true);
			ids.push(id);
		}
		expect((await api(page, 'IssueService/SetIssueState', { id: ids[0], state: 'in_progress' })).ok()).toBe(true);
		expect((await api(page, 'IssueService/SetIssueState', { id: ids[0], state: 'closed', evidenceKind: 'note', evidence: 'Drawn.' })).ok()).toBe(true);
		expect((await api(page, 'IssueService/SetIssueState', { id: ids[1], state: 'in_progress' })).ok()).toBe(true);

		await page.goto(`/lane?id=${gamma}`);
		const tabs = page.getByRole('tablist', { name: 'Lane sections' });
		await tabs.getByRole('tab', { name: 'Progress' }).click();
		await expect(page.getByTestId('lane-done')).toHaveText('1 of 3 done');
		await expect(page.getByTestId('lane-pace')).toHaveText(/^\d+(\.\d)? per week$/);
		await expect(page.getByTestId('lane-finish')).toHaveText(/^Finish \S+$/);
		const states = page.getByTestId('lane-states');
		for (const text of ['1 open', '1 in progress', '1 closed']) await expect(states).toContainText(text);
		await expect(page.getByTestId('lane-person')).toHaveCount(1);
		await expect(page.getByTestId('lane-person')).toContainText('You');
		await expect(page.getByTestId('lane-person')).toContainText('100%');

		await page.getByTestId('burnup-day').last().hover();
		await expect(page.getByTestId('burnup-value')).toHaveText(/: scope 3, done 1$/);

		// Time in each state, with the cycle time of the issue that was in progress before it closed.
		for (const word of ['Open', 'In progress']) await expect(page.getByTestId('stage-bar')).toContainText(word);
		await expect(page.getByTestId('lane-cycle')).toHaveText(/^Cycle time \S+/);

		// A change made on Issues shows on the hovered day after the reload.
		await tabs.getByRole('tab', { name: /Issues/ }).click();
		await choose(page, 'Move Count the states', 'No lane');
		await expect(page.getByTestId('lane-issue')).toHaveCount(2);
		await tabs.getByRole('tab', { name: 'Progress' }).click();
		await expect(page.getByTestId('burnup-value')).toHaveText(/: scope 2, done 1$/);
	} finally {
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});

// Group 3 of "A goal runs per initiative": a lane's goal, set up from its page through the fake CLI, shows on Overview
// (its stage and a bar per group), and Issues marks the issue its plan names as covered and the other as added after.
test("a lane's goal shows on its page and marks its issues", async ({ page }) => {
	const dir = repo();
	let session = '';
	try {
		await setCommands(page, fake);
		const added = await json(page, 'LocalService/AddRepo', { path: dir });
		const delta = (await json(page, 'IssueService/CreateLane', { cwd: added.path, name: 'Delta' })).lane.id as string;
		const ids: string[] = [];
		for (const title of ['Draw the goal panel', 'Mark the issues']) {
			const id = (await json(page, 'IssueService/CreateIssue', { cwd: added.path, type: 'work', title, body: 'B.' })).issue.id as string;
			expect((await api(page, 'IssueService/SetIssueLane', { id, laneId: delta })).ok()).toBe(true);
			ids.push(id);
		}
		// Group 1 finishes the first issue; the plan names the second nowhere.
		writeFileSync(join(dir, 'plan.md'), PLAN.replace('Facts: 1', `Facts: 1\nIssues: ${ids[0]}`));
		// Committed: the goal's work session reads it in the goal's worktree.
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', 'commit', '-qam', 'plan'], { cwd: dir });

		await page.goto(`/lane?id=${delta}`);
		await page.getByRole('button', { name: 'Set up goal with Claude Code' }).click();
		await toSessionPage(page);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'facts');
		const facts = page.getByRole('region', { name: 'Facts' });
		await expect(facts.getByTestId('fact')).toHaveCount(2);
		await facts.getByRole('button', { name: 'Accept all' }).click();
		await facts.getByRole('button', { name: 'Accept facts' }).click();
		await expect(screen(page)).toContainText('answer: accepted');
		await say(page, 'plan plan.md');
		await page.getByRole('region', { name: 'Proposed plan' }).getByRole('button', { name: 'Approve', exact: true }).click();
		await expect(screen(page)).toContainText('the goal is ready');

		await page.goto(`/lane?id=${delta}`);
		const panel = page.getByTestId('lane-goal-panel');
		await expect(panel).toContainText('not started');
		await expect(panel.getByTestId('lane-goal-group')).toHaveCount(2);
		await page.getByRole('tablist', { name: 'Lane sections' }).getByRole('tab', { name: /Issues/ }).click();
		const row = (title: string) => page.getByTestId('lane-issue').filter({ hasText: title });
		await expect(row('Draw the goal panel').getByTestId('lane-mark')).toHaveText('Covered · group 1');
		await expect(row('Mark the issues').getByTestId('lane-mark')).toHaveText('Added after');

		// An issue's own goal, on its row: where it is, never "ready".
		const shot = await api(page, 'GoalService/OneShot', { issueId: ids[1], kind: 'claude', openPr: false });
		expect(shot.ok(), await shot.text()).toBe(true);
		session = (await shot.json()).sessionId;
		await page.reload();
		await page.getByRole('tablist', { name: 'Lane sections' }).getByRole('tab', { name: /Issues/ }).click();
		await expect(row('Mark the issues').getByTestId('lane-goal-link')).toHaveText('Goal: Mark the issues (building)');
	} finally {
		if (session) await api(page, 'TerminalService/CancelSession', { id: session });
		await api(page, 'LocalService/RemoveRepo', { path: dir });
	}
});
