import { expect, test, type Page } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { chmodSync, writeFileSync } from 'node:fs';
import { createConnection } from 'node:net';
import { basename, join } from 'node:path';
import { scratch } from './scratch.ts';

// Agent terminals: a session started from the Local tab runs the agent CLI (the fake, set in Settings as a reader
// would) in a real PTY. It takes the first prompt and a session id, echoes typing, follows resizes, survives a reload
// and a second tab, shows in the header, wants the reader after a bell, sits beside a review, and stops.

// Quoted: the server splits the command like a shell, and the checkout's path may hold a space.
const fake = `node ${JSON.stringify(join(import.meta.dirname, '../tests/fake-cli/fake-cli.mjs'))}`;

function repo(): string {
	const dir = scratch('term-');
	const git = (...args: string[]) =>
		execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'init.defaultBranch=main', ...args], { cwd: dir });
	git('init', '-q');
	git('config', 'core.excludesFile', '/dev/null');
	writeFileSync(join(dir, 'a.txt'), 'a\n');
	git('add', '.');
	git('commit', '-qm', 'base');
	return dir;
}

async function setCommands(page: Page, command: string) {
	await page.goto('/');
	await page.getByLabel('Claude Code command').fill(command);
	await page.getByLabel('pi command').fill(command);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
}

const screen = (page: Page) => page.getByTestId('terminal').locator('.xterm-rows');

async function say(page: Page, text: string) {
	await page.getByTestId('terminal').click();
	await page.keyboard.type(text);
	await page.keyboard.press('Enter');
}

test('an agent terminal runs beside a review, survives a reload and a second tab, and stops', async ({ page, context }) => {
	await setCommands(page, fake);
	try {
		const dir = repo();
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await expect(page.getByTestId('worktree').filter({ hasText: 'main' })).toBeVisible();

		// New session: Claude Code with a first prompt opens at full width. The view's first token request fails (Anvil
		// restarting, say): it says so and tries again rather than staying blank.
		let failOnce = true;
		await page.route('**/GetTerminalToken', (route) => (failOnce ? ((failOnce = false), route.abort()) : route.continue()));
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'New session in main' }).click();
		await page.getByLabel('First prompt (optional)').fill('fix the bug');
		await page.getByRole('button', { name: 'Start' }).click();
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		await expect(screen(page)).toContainText(/argv:--mcp-config\|\/[^|]*\/terminal\/claude-mcp\.json\|--session-id\|[0-9a-f-]{36}\|--\|fix the bug/);
		await say(page, 'hello');
		await expect(screen(page)).toContainText('you said: hello');

		// The view's size follows the window.
		await page.setViewportSize({ width: 900, height: 600 });
		await expect(screen(page)).toContainText(/size:\d+x\d+/);

		// The header counts it; a reload redraws the screen as it was.
		await expect(page.getByTestId('terminal-count')).toHaveText('terminals 1');
		await page.reload();
		await expect(screen(page)).toContainText('you said: hello');

		// A second tab shows the same session; what one types, both see.
		const second = await context.newPage();
		await second.goto(page.url());
		await expect(screen(second)).toContainText('you said: hello');
		await say(second, 'from two');
		await expect(screen(page)).toContainText('you said: from two');
		await second.close();

		// A bell wants the reader: the status bar and the list say so, cleared by opening the session.
		await say(page, 'bell');
		await expect(screen(page)).toContainText('rang');
		await page.getByRole('link', { name: 'Local' }).click();
		const row = page.getByTestId('terminal-session');
		await expect(row.getByLabel('Wants you')).toBeVisible();
		await expect(page.getByTestId('attention')).toHaveText('● A session wants you');
		await row.getByRole('link').click();
		await expect(screen(page)).toContainText('rang');
		await expect(page.getByTestId('attention')).toHaveCount(0);

		// Collapse returns to the review with the session in its panel; a shell joins it there.
		await page.getByRole('link', { name: 'Back to the review panel' }).click();
		const panel = page.getByTestId('side-panel');
		// The tab is named by the session's first prompt (its title); its CLI is the tooltip.
		await expect(panel.getByRole('tab', { name: 'fix the bug' })).toBeVisible();
		await expect(screen(page)).toContainText('you said: hello');
		await panel.getByRole('button', { name: '+ New session' }).click();
		// The panel lists the sessions in its own folder; a repository session runs in the main checkout, so it isn't offered.
		await expect(panel.getByLabel(/Repository session/)).toHaveCount(0);
		await panel.getByLabel('Shell').check();
		await expect(panel.getByLabel('First prompt (optional)')).toHaveCount(0);
		await panel.getByRole('button', { name: 'Start' }).click();
		await expect(panel.getByRole('tab', { name: 'Shell' })).toBeVisible();
		await expect(page.getByTestId('terminal-count')).toHaveText('terminals 2');

		// A second Claude Code with the same first prompt, after the shell: tabs of one name are numbered among
		// themselves (1 and 2, not by their place in the row).
		await panel.getByRole('button', { name: '+ New session' }).click();
		await panel.getByLabel('First prompt (optional)').fill('fix the bug');
		await panel.getByRole('button', { name: 'Start' }).click();
		await expect(panel.getByRole('tab', { name: 'fix the bug 2', exact: true })).toBeVisible();
		await expect(panel.getByRole('tab', { name: 'fix the bug 1', exact: true })).toBeVisible();
		await expect(panel.getByRole('tab', { name: 'Shell', exact: true })).toBeVisible();
		await expect(page.getByTestId('terminal-count')).toHaveText('terminals 3');
		await panel.getByRole('link', { name: 'Expand' }).click();
		await expect(page).toHaveURL(/\/local\/terminal\?id=/);
		// The status bar's terminals menu opens any running session.
		const expanded = new URL(page.url()).searchParams.get('id') ?? '';
		await page.getByTestId('terminal-count').click();
		const other = page.locator(`a[role=menuitem][href*="?id="]:not([href$="${expanded}"])`).first();
		const id = new URL((await other.getAttribute('href')) ?? '', page.url()).searchParams.get('id');
		await other.click();
		await expect(page).toHaveURL(new RegExp(`/local/terminal\\?id=${id}$`));

		// Stop all ends both; ended sessions stay listed until dismissed.
		await page.getByRole('link', { name: 'Local' }).click();
		await page.getByRole('button', { name: 'Stop all' }).click();
		await expect(row.filter({ hasText: 'ended' })).toHaveCount(3);
		await expect(page.getByTestId('terminal-count')).toHaveCount(0);
		for (let n = 3; n > 0; n--) {
			await row.first().getByRole('button', { name: 'Dismiss' }).click();
			await expect(row).toHaveCount(n - 1);
		}
	} finally {
		await setCommands(page, '');
	}
});

test('a view whose session cannot attach says it ended instead of retrying forever', async ({ page }) => {
	await setCommands(page, fake);
	try {
		const dir = repo();
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'New session in main' }).click();
		await page.getByRole('button', { name: 'Start' }).click();
		await expect(screen(page)).toContainText('ready');
		// Every socket opens and closes at once without a byte, as when the helper cannot attach the session.
		let opened = 0;
		await page.routeWebSocket(/\/terminal\//, (ws) => {
			opened++;
			// Open first (the page sees it connect), then close with nothing sent.
			setTimeout(() => void ws.close(), 100);
		});
		await page.reload();
		await expect(page.getByText('The session has ended.')).toBeVisible();
		await page.waitForTimeout(3000);
		expect(opened).toBeLessThanOrEqual(3);
		await page.unrouteAll();
		await page.getByRole('button', { name: 'Stop' }).click();
		await page.getByRole('link', { name: 'Local' }).click();
		await page.getByTestId('terminal-session').getByRole('button', { name: 'Dismiss' }).click();
		await expect(page.getByTestId('terminal-session')).toHaveCount(0);
	} finally {
		await setCommands(page, '');
	}
});

// A redraw is drawn at the width the view had when it connected. If the view narrows before the redraw arrives
// (the layout settling), it must take the redraw at that width first and only then fit, or the long line wraps
// differently from where the redraw put the cursor and the next output overwrites a line (CI lost `ready` this way).
test('a view that narrows before its redraw arrives keeps every line', async ({ page }) => {
	await setCommands(page, fake);
	try {
		const dir = repo();
		await page.setViewportSize({ width: 1600, height: 900 });
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'New session in main' }).click();
		// A prompt long enough to wrap over a different number of rows at the two widths.
		await page.getByLabel('First prompt (optional)').fill(`long ${'word '.repeat(60)}end`);
		await page.getByRole('button', { name: 'Start' }).click();
		await expect(screen(page)).toContainText('ready');
		// Hold what the session sends (the redraw first) until the view has narrowed.
		const held: (string | Buffer)[] = [];
		let release = () => {};
		await page.routeWebSocket(/\/terminal\//, (ws) => {
			const server = ws.connectToServer();
			let holding = true;
			server.onMessage((m) => (holding ? held.push(m) : ws.send(m)));
			release = () => {
				holding = false;
				for (const m of held.splice(0)) ws.send(m);
			};
		});
		await page.reload();
		await expect.poll(() => held.length).toBeGreaterThan(0);
		await page.setViewportSize({ width: 900, height: 900 });
		await page.waitForTimeout(500);
		release();
		await say(page, 'after');
		await expect(screen(page)).toContainText('after');
		await expect(screen(page)).toContainText('ready');
		await page.unrouteAll();
		await page.getByRole('button', { name: 'Stop' }).click();
		await page.getByRole('link', { name: 'Local' }).click();
		await page.getByTestId('terminal-session').getByRole('button', { name: 'Dismiss' }).click();
		await expect(page.getByTestId('terminal-session')).toHaveCount(0);
	} finally {
		await setCommands(page, '');
	}
});

// Resume a conversation: New session reopens a conversation of the reader's by its id, with Anvil's server added
// (docs/decisions.md, "Terminal agents get Anvil's tools"); the first prompt is not offered.
test('New session resumes a conversation by its id', async ({ page }) => {
	await setCommands(page, fake);
	try {
		const dir = repo();
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add' }).click();
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'New session in main' }).click();
		await page.getByLabel('Resume a conversation (optional)').fill('conv-42');
		await expect(page.getByLabel('First prompt (optional)')).toHaveCount(0);
		await page.getByRole('button', { name: 'Start' }).click();
		await expect(screen(page)).toContainText(/argv:--mcp-config\|\/[^|]*\/terminal\/claude-mcp\.json\|--resume\|conv-42ready/);
		await page.getByRole('button', { name: 'Stop' }).click();
		await page.getByRole('link', { name: 'Local' }).click();
		await page.getByTestId('terminal-session').getByRole('button', { name: 'Dismiss' }).click();
		await expect(page.getByTestId('terminal-session')).toHaveCount(0);
	} finally {
		await setCommands(page, '');
	}
});

// A repository session from New session: the reader's own setup plus Anvil's server and draft gate, reopening a
// conversation (docs/decisions.md, "One session per repository"); Start again gives the same session, not a second.
test('New session starts the repository session, reopening a conversation, and only one', async ({ page }) => {
	await setCommands(page, fake);
	try {
		const dir = repo();
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		const region = page.getByRole('region', { name: basename(dir), exact: true });
		await region.getByRole('button', { name: 'New session in main' }).click();
		await page.getByLabel(/Repository session/).check();
		await page.getByLabel('Resume a conversation (optional)').fill('conv-7');
		await page.getByRole('button', { name: 'Start' }).click();
		await expect(screen(page)).toContainText(/--mcp-config\|[^|]*claude-mcp\.json\|--settings\|[^|]*claude-repo-settings\.json\|--resume\|conv-7ready/);
		const first = new URL(page.url()).searchParams.get('id');
		await page.getByRole('link', { name: 'Local' }).click();
		await region.getByRole('button', { name: 'New session in main' }).click();
		await page.getByLabel(/Repository session/).check();
		await page.getByRole('button', { name: 'Start' }).click();
		await expect(page).toHaveURL(new RegExp(`id=${first}`));
		// Idle, Cancel ends it; then it's dismissed like any ended session.
		await page.getByRole('button', { name: 'Cancel' }).click();
		await page.getByRole('link', { name: 'Local' }).click();
		await page.getByTestId('terminal-session').getByRole('button', { name: 'Dismiss' }).click();
		await expect(page.getByTestId('terminal-session')).toHaveCount(0);
	} finally {
		await setCommands(page, '');
	}
});

/** The `anvil pty` helper's PID, asked over its socket beside this run's database (playwright.config.ts). */
function helperPid(): Promise<number> {
	return new Promise((resolve, reject) => {
		const sock = createConnection(join(process.env.ANVIL_E2E_DATA!, 'pty.sock'));
		let got = '';
		sock.on('connect', () => sock.write('{"op":"hello"}\n'));
		sock.on('data', (d) => {
			got += d.toString();
			if (got.includes('\n')) {
				sock.end();
				resolve((JSON.parse(got) as { hello: { pid: number } }).hello.pid);
			}
		});
		sock.on('error', reject);
	});
}

test('after the terminal helper crashes, an agent session shows its last screen and resumes its conversation', async ({ page }) => {
	await setCommands(page, fake);
	try {
		const dir = repo();
		await page.goto('/local');
		await page.getByLabel('Repository folder').fill(dir);
		await page.getByRole('button', { name: 'Add', exact: true }).click();
		await page.getByRole('region', { name: basename(dir), exact: true }).getByRole('button', { name: 'New session in main' }).click();
		await page.getByRole('button', { name: 'Start' }).click();
		await say(page, 'remember me');
		await expect(screen(page)).toContainText('you said: remember me');
		// Anvil saves a changed screen every 2 s; let it.
		await page.waitForTimeout(2500);

		process.kill(await helperPid(), 'SIGKILL');
		await expect(page.getByTestId('last-screen')).toContainText('you said: remember me');
		await page.getByRole('button', { name: 'Resume' }).click();
		await expect(screen(page)).toContainText(/argv:--mcp-config\|\/[^|]*\/terminal\/claude-mcp\.json\|--resume\|[0-9a-f-]{36}ready/);
		await say(page, 'back again');
		await expect(screen(page)).toContainText('you said: back again');

		await page.getByRole('button', { name: 'Stop' }).click();
		await expect(page.getByTestId('last-screen')).toBeVisible();
		await page.getByRole('link', { name: 'Local' }).click();
		await page.getByTestId('terminal-session').getByRole('button', { name: 'Dismiss' }).click();
		await expect(page.getByTestId('terminal-session')).toHaveCount(0);
	} finally {
		await setCommands(page, '');
	}
});

// Session tools (docs/decisions.md, "Agent sessions: Anvil's CLI directories with the reader's essentials"): Settings
// shows each tool Anvil installs into its own CLI directories; Install missing runs each project's commands through the
// agent command (a fake that lists what it installed). The e2e server never installs at start (ANVIL_SESSION_TOOLS).
test('Settings lists the session tools and Install missing installs them', async ({ page }) => {
	const dir = scratch('tools-');
	const bin = join(dir, 'fake-cli');
	writeFileSync(
		bin,
		`#!/bin/sh
who=$1; shift
case "$*" in
  "plugin list"|list) cat "${dir}/state-$who" 2>/dev/null; exit 0 ;;
esac
case "$1 $2" in
  "plugin install") echo "$3" >> "${dir}/state-$who" ;;
  "install "*) echo "$2" >> "${dir}/state-$who" ;;
esac
`
	);
	chmodSync(bin, 0o755);
	await page.goto('/');
	await page.getByLabel('Claude Code command').fill(`'${bin}' claude`);
	await page.getByLabel('pi command').fill(`'${bin}' pi`);
	await page.getByRole('button', { name: 'Save' }).click();
	await expect(page.getByRole('status').filter({ hasText: 'Saved' })).toBeVisible();
	try {
		const rows = page.getByRole('list', { name: 'Session tools' }).getByTestId('session-tool');
		await expect(rows).toHaveCount(5);
		await expect(rows.getByTestId('session-tool-state').first()).toHaveText('not checked yet');
		await page.getByRole('button', { name: 'Install missing' }).click();
		for (const row of await rows.all()) await expect(row.getByTestId('session-tool-state')).toHaveText('installed');
		await expect(rows.filter({ hasText: 'pi-subagents' })).toContainText('pi');
	} finally {
		await setCommands(page, '');
	}
});

