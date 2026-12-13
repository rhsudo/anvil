import { toSessionPage } from './dock.ts';
import { expect, test } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { api, fake, finishThroughAnvil, repo, say, screen, setCommands, setUpGoal } from './goal.ts';

// A goal's verifier (goals/a-verifier-agent-per-goal-it-proves-each): its one group's close starts a verifier round in
// the goal's worktree; the fake CLI, as the verifier, records its verdicts through /mcp and concludes; the goal page
// shows the round (head, CI, fact and finding verdicts, conclusion), and Verify again starts the next one, which Stop
// ends.

const ONE = `# Plan: one file

## Group 1: The file

Facts: 1, 2

- [ ] Make made.txt — verify: \`test -f made.txt\`
`;

type Round = { n: number; sessionId: string; ci?: string; findingsTotal?: number };

test("the goal page shows a verifier round's verdicts, and Verify again starts the next", async ({ page }) => {
	test.setTimeout(180_000);
	const errors: string[] = [];
	page.on('pageerror', (e) => errors.push(e.message));
	await setCommands(page, fake);
	const dir = repo(ONE);
	const sessions: string[] = [];
	try {
		await setUpGoal(page, dir, sessions);
		const goalUrl = page.url();
		const goalId = new URL(goalUrl).searchParams.get('id')!;
		const rounds = async () => ((await (await api(page, 'GoalService/GetGoal', { id: goalId })).json()) as { verifyRounds?: Round[] }).verifyRounds ?? [];

		// The goal's one group, closed by its finish_group: the verifier starts.
		await page.getByRole('button', { name: 'Start goal with Claude Code' }).click();
		sessions.push(await toSessionPage(page));
		await expect(screen(page)).toContainText('Use the group-session skill');
		await say(page, 'make made.txt');
		await say(page, 'commit Add made.txt');
		await expect(screen(page)).toContainText('committed');
		await say(page, 'step 1.1');
		await expect(screen(page)).toContainText('answer: passed');
		await finishThroughAnvil(page);
		await expect(screen(page)).toContainText('A verifier session now proves');

		// The verifier, through /mcp: the round's review and CI, a verdict on every finding and fact, then its conclusion.
		await expect.poll(async () => (await rounds())[0]?.sessionId ?? '').not.toBe('');
		const verifier = (await rounds())[0].sessionId;
		sessions.push(verifier);
		await page.goto(`/local/terminal?id=${verifier}`);
		await expect(screen(page)).toContainText('ready');
		await say(page, 'tool verify_status {}');
		// Its answer outruns the terminal's rows: the round's record says when the review and CI are in.
		await expect.poll(async () => (await rounds())[0].ci ?? '').toBe('none');
		const total = (await rounds())[0].findingsTotal ?? 0;
		expect(total).toBeGreaterThan(0);
		const verdicts = Array.from({ length: total }, (_, i) => ({ finding: i + 1, verdict: 'Not a bug', evidence: `finding ${i + 1} names a file this goal never touched` }));
		await say(page, `tool record_finding_verdicts ${JSON.stringify({ verdicts })}`);
		await say(page, 'tool record_fact {"id":"1","verdict":"APPROVE","evidence":"made.txt is there"}');
		await say(page, 'tool record_fact {"id":"2","verdict":"APPROVE","evidence":"the bar shows"}');
		await say(page, 'tool verify_conclude {}');
		await expect(screen(page)).toContainText('answer: approved');

		// The goal page: round 1 at the branch's head, with its CI, verdicts and conclusion.
		const branch = ((await (await api(page, 'GoalService/GetGoal', { id: goalId })).json()) as { groups: { branch: string }[] }).groups[0].branch;
		const head = execFileSync('git', ['rev-parse', branch], { cwd: dir }).toString().trim();
		await page.goto(goalUrl);
		const section = page.getByRole('region', { name: 'Verifier rounds' });
		const round = section.getByTestId('verify-round');
		await expect(round).toHaveCount(1);
		await expect(round).toContainText('Round 1');
		await expect(round).toContainText('approved');
		await expect(round).toContainText(head.slice(0, 10));
		await expect(round).toContainText('CI none');
		await expect(round.getByTestId('fact-verdict')).toHaveCount(2);
		await expect(round.getByTestId('fact-verdict').first()).toContainText('APPROVE');
		await expect(round.getByTestId('fact-verdict').first()).toContainText('made.txt is there');
		await round.getByText(`Review: ${total} finding`).click();
		await expect(round.getByTestId('finding-verdict')).toHaveCount(total);
		await expect(round.getByTestId('finding-verdict').first()).toContainText('Not a bug');

		// Verify again: round 2 runs, its session in the dock; Stop ends it.
		await section.getByRole('button', { name: 'Verify again' }).click();
		await expect(section.getByTestId('verify-round')).toHaveCount(2);
		await expect(section.getByTestId('verify-round').first()).toContainText('running');
		sessions.push((await rounds())[1].sessionId);
		await section.getByRole('button', { name: 'Stop' }).click();
		await expect(section.getByTestId('verify-round').first()).toContainText('stopped');
		await expect(section.getByRole('button', { name: 'Verify again' })).toBeEnabled();
		expect(errors).toEqual([]);
	} finally {
		for (const id of sessions) await api(page, 'TerminalService/CancelSession', { id });
		for (const id of sessions) await expect.poll(async () => (await api(page, 'TerminalService/DismissTerminal', { id })).ok()).toBe(true);
		await api(page, 'LocalService/RemoveRepo', { path: dir });
		await setCommands(page, '');
	}
});
