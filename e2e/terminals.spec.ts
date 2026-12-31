import { editor, typeIn } from "./editor.ts";
import { expect, test } from "./anvil.ts";
import { choose, combobox } from "./combobox.ts";
import type { Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { chmodSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { scratch } from "./scratch.ts";
import { toSessionPage } from "./dock.ts";
import {
  api,
  buildApprovedPlan,
  repo as goalRepo,
  say as goalSay,
  screen as goalScreen,
  sessionId,
  setCommands as goalSetCommands,
  setUpGoal,
  settingsSaved,
  startGoal,
} from "./goal.ts";

// Agent terminals: a session started from the Local tab runs the agent CLI (the fake, set in Settings as a reader
// would) in a real PTY. It takes the first prompt and a session id, echoes typing, follows resizes, survives a reload
// and a second tab, shows in the header, wants the reader after a bell, sits beside a review, and stops.

// Quoted: the server splits the command like a shell, and the checkout's path may hold a space.
const fake = `node ${JSON.stringify(join(import.meta.dirname, "../tests/fake-cli/fake-cli.mjs"))}`;

function repo(prefix = "term-"): string {
  const dir = scratch(prefix);
  const git = (...args: string[]) =>
    execFileSync(
      "git",
      [
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@example.com",
        "-c",
        "init.defaultBranch=main",
        ...args,
      ],
      { cwd: dir },
    );
  git("init", "-q");
  git("config", "core.excludesFile", "/dev/null");
  writeFileSync(join(dir, "a.txt"), "a\n");
  git("add", ".");
  git("commit", "-qm", "base");
  return dir;
}

async function setCommands(page: Page, command: string) {
  await page.goto("/?section=terminals");
  await page.getByLabel("Claude Code command").fill(command);
  await page.getByLabel("pi command").fill(command);
  await settingsSaved(page);
}

const screen = (page: Page) =>
  page.getByTestId("terminal").locator(".xterm-rows");

/** Stops the dock's session, then dismisses every ended one from the dock's list. */
async function stopAndDismiss(page: Page) {
  await page
    .getByTestId("repo-side-panel")
    .getByRole("button", { name: "Stop" })
    .click();
  await dismissAll(page);
}

/** Dismisses every ended session from the dock's list. */
async function dismissAll(page: Page) {
  const dock = page.getByTestId("repo-side-panel");
  if (!(await dock.isVisible())) {
    // A session's own page has no dock: Local has it, folded or open.
    await page.goto("/local");
    const opener = page.getByRole("button", { name: "Open the console" });
    await expect(dock.filter({ visible: true }).or(opener)).toBeVisible();
    if (await opener.isVisible()) await opener.click();
  }
  await dock.getByRole("button", { name: "Switch session" }).click();
  await page.getByRole("menuitem", { name: "All sessions" }).click();
  const rows = dock.getByTestId("terminal-session");
  while ((await rows.count()) > 0) {
    const n = await rows.count();
    await rows.first().getByRole("button", { name: "Dismiss" }).click();
    await expect(rows).toHaveCount(n - 1);
  }
}

async function say(page: Page, text: string) {
  await page.getByTestId("terminal").click();
  await page.keyboard.type(text);
  await page.keyboard.press("Enter");
}

/** Stops every running session and dismisses all of them, so the next test starts with an empty dock. */
async function stopAllAndDismiss(page: Page) {
  const dock = page.getByTestId("repo-side-panel");
  const opener = page.getByRole("button", { name: "Open the console" });
  await expect(dock.filter({ visible: true }).or(opener)).toBeVisible();
  if (await opener.isVisible()) await opener.click();
  await dock.getByRole("button", { name: "Switch session" }).click();
  await page.getByRole("menuitem", { name: "All sessions" }).click();
  const stopAll = dock.getByRole("button", { name: "Stop all" });
  if (await stopAll.isVisible()) await stopAll.click();
  await dismissAll(page);
}

test("an agent terminal runs in the dock, survives a reload and a second tab, and stops", async ({
  page,
  context,
}) => {
  await setCommands(page, fake);
  try {
    const dir = repo();
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await expect(
      page
        .getByRole("region", { name: basename(dir), exact: true })
        .getByTestId("worktree"),
    ).toBeVisible();

    // New session: Claude Code with a first prompt opens in the dock. The view's first token request fails (Anvil
    // restarting, say): it says so and tries again rather than staying blank.
    let failOnce = true;
    await page.route("**/GetTerminalToken", (route) =>
      failOnce ? ((failOnce = false), route.abort()) : route.continue(),
    );
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    await typeIn(page, page, "First prompt", "fix the bug");
    await page.getByRole("button", { name: "Start" }).click();
    const dock = page.getByTestId("repo-side-panel");
    await expect(
      dock.getByRole("button", { name: "Switch session" }),
    ).toContainText("fix the bug");
    await expect(screen(page)).toContainText(
      /argv:--mcp-config\|\/[^|]*\/terminal\/claude-mcp\.json\|--settings\|\/[^|]*\/terminal\/claude-repo-settings\.json\|--session-id\|[0-9a-f-]{36}\|--\|fix the bug/,
    );
    await say(page, "hello");
    await expect(screen(page)).toContainText("you said: hello");

    // The view's size follows the window.
    await page.setViewportSize({ width: 900, height: 600 });
    await expect(screen(page)).toContainText(/size:\d+x\d+/);

    // The status bar counts it; a reload keeps the dock on it and redraws the screen as it was.
    await expect(page.getByTestId("terminal-count")).toHaveText("terminals 1");
    await page.reload();
    await expect(screen(page)).toContainText("you said: hello");

    // Shift+Enter starts a new line in the prompt (ESC CR, as Claude Code and pi read it); Enter sends.
    await page.getByTestId("terminal").click();
    await page.keyboard.type("one");
    await page.keyboard.press("Shift+Enter");
    await page.keyboard.type("two");
    await page.keyboard.press("Enter");
    await expect(screen(page)).toContainText("you said: one⏎two");

    // Expand gives it its own page; a second tab there shows the same session, and what one types, both see.
    const expand = (await dock
      .getByRole("link", { name: "Session page" })
      .getAttribute("href"))!;
    const second = await context.newPage();
    await second.goto(expand);
    await expect(screen(second)).toContainText("you said: hello");
    await say(second, "from two");
    await expect(screen(page)).toContainText("you said: from two");
    await second.close();

    // A bell wants the reader: the status bar and the dock's list of sessions say so, cleared by opening it.
    await say(page, "bell");
    await expect(screen(page)).toContainText("rang");
    await expect(page.getByTestId("attention")).toHaveText(
      "● A session wants you",
    );
    await dock.getByRole("button", { name: "Switch session" }).click();
    await page.getByRole("menuitem", { name: "All sessions" }).click();
    const row = dock.getByTestId("terminal-session");
    await expect(row.getByLabel("Wants you")).toBeVisible();
    await row.getByRole("button", { name: "fix the bug" }).click();
    await expect(screen(page)).toContainText("rang");
    await expect(page.getByTestId("attention")).toHaveCount(0);

    // + starts another session in the same folder: a shell, which takes no first prompt.
    await dock.getByRole("button", { name: "New session" }).click();
    await dock.getByLabel("Shell").check();
    await expect(editor(dock, "First prompt")).toHaveCount(0);
    await dock.getByRole("button", { name: "Start", exact: true }).click();
    await expect(
      dock.getByRole("button", { name: "Switch session" }),
    ).toContainText("Shell");
    await expect(page.getByTestId("terminal-count")).toHaveText("terminals 2");

    // Tabs reach each running session in one click. Split right: a running session joins the shown tab, a group of two.
    const tabsRow = dock.getByRole("tablist", { name: "Running sessions" });
    await expect(tabsRow.getByRole("tab")).toHaveCount(2);
    await tabsRow.getByRole("tab", { name: "fix the bug" }).click();
    await expect(
      dock.getByRole("button", { name: "Switch session" }),
    ).toContainText("fix the bug");
    // Escape closes the Split menu, and the next click opens it again.
    const splitRight = dock.getByRole("button", { name: "Split right" });
    await splitRight.click();
    await expect(page.getByRole("menuitem", { name: /Shell/ })).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(splitRight).toHaveAttribute("aria-expanded", "false");
    await splitRight.click();
    await page.getByRole("menuitem", { name: /Shell/ }).click();
    const split = dock.getByTestId("console-split");
    await expect(split).toHaveAttribute("data-dir", "row");
    await expect(split.getByTestId("terminal")).toHaveCount(2);
    await expect(
      split.getByRole("region", { name: "fix the bug" }),
    ).toBeVisible();
    await expect(tabsRow.getByRole("tab")).toHaveCount(1);
    await expect(tabsRow.getByRole("tab")).toContainText("fix the bug + ");

    // The group is the reader's layout: a reload keeps it, and expanding the console over the page keeps it.
    await page.reload();
    await expect(split.getByTestId("terminal")).toHaveCount(2);
    await dock.getByRole("button", { name: "Expand the console" }).click();
    await expect(split.getByTestId("terminal")).toHaveCount(2);
    await dock.getByRole("button", { name: "Restore the console" }).click();

    // Zoom fills the console with one pane at the console's width (not the page's); Restore shows the group again.
    const fix = split.getByRole("region", { name: "fix the bug" });
    const consoleWidth = (await split.boundingBox({ timeout: 5_000 }))!.width;
    await dock.getByRole("button", { name: "Zoom: fix the bug" }).click({ timeout: 5_000 });
    await expect(split.getByTestId("console-pane").filter({ visible: true })).toHaveCount(1);
    await expect.poll(async () => Math.round((await fix.boundingBox({ timeout: 2_000 }))?.width ?? 0)).toBe(Math.round(consoleWidth));
    await expect(dock.getByRole("button", { name: "Expand the console" })).toBeVisible();
    await dock.getByRole("button", { name: "Restore the group: fix the bug" }).click({ timeout: 5_000 });
    await expect(split.getByTestId("console-pane").filter({ visible: true })).toHaveCount(2);

    // Unsplit: each in a tab of its own again.
    await dock.getByRole("button", { name: "Unsplit the group" }).click();
    await expect(split).toHaveCount(0);
    await expect(tabsRow.getByRole("tab")).toHaveCount(2);
    await expect(dock.getByTestId("terminal")).toHaveCount(1);

    // A tab dragged onto the shown terminal's lower edge joins it there, one above the other.
    await tabsRow.getByRole("tab", { name: "fix the bug" }).click();
    const pane = dock.getByRole("region", { name: "fix the bug" });
    const box = (await pane.boundingBox())!;
    await tabsRow.getByRole("tab", { name: /Shell/ }).dragTo(pane, {
      targetPosition: { x: box.width / 2, y: box.height - 8 },
    });
    await expect(split).toHaveAttribute("data-dir", "col");
    await expect(split.getByTestId("terminal")).toHaveCount(2);

    // In a group, each pane ends its own session: Stop in Shell's stops Shell, and the group is one session again.
    await expect(
      split
        .getByRole("region", { name: "fix the bug" })
        .getByRole("button", { name: "Stop" }),
    ).toBeVisible();
    await split
      .getByRole("region", { name: /Shell/ })
      .getByRole("button", { name: "Stop" })
      .click();
    await expect(page.getByTestId("terminal-count")).toHaveText("terminals 1");
    await expect(split).toHaveCount(0);
    await expect(
      dock.getByRole("button", { name: "Switch session" }),
    ).toContainText("fix the bug");
    await expect(screen(page)).toContainText("you said: hello");
    // A second shell, so two run again.
    await dock.getByRole("button", { name: "New session" }).click();
    await dock.getByLabel("Shell").check();
    await dock.getByRole("button", { name: "Start", exact: true }).click();
    await expect(page.getByTestId("terminal-count")).toHaveText("terminals 2");

    // The status bar's terminals menu shows any running session in the dock.
    await page.getByTestId("terminal-count").click();
    await page.getByRole("menuitem", { name: "fix the bug" }).click();
    await expect(
      dock.getByRole("button", { name: "Switch session" }),
    ).toContainText("fix the bug");

    // Stop all ends both; ended sessions stay listed until dismissed.
    await dock.getByRole("button", { name: "Switch session" }).click();
    await page.getByRole("menuitem", { name: "All sessions" }).click();
    await dock.getByRole("button", { name: "Stop all" }).click();
    await expect(row.filter({ hasText: "ended" })).toHaveCount(3);
    await expect(page.getByTestId("terminal-count")).toHaveCount(0);
    // One by one, or every ended one at once from beside Close.
    await row.first().getByRole("button", { name: "Dismiss", exact: true }).click();
    await expect(row).toHaveCount(2);
    await dock.getByRole("button", { name: "Dismiss ended (2)" }).click();
    await expect(row).toHaveCount(0);
    await expect(dock.getByRole("button", { name: /^Dismiss ended/ })).toHaveCount(0);
  } finally {
    await setCommands(page, "");
  }
});

test("a view whose session cannot attach says it ended instead of retrying forever", async ({
  page,
}) => {
  await setCommands(page, fake);
  try {
    const dir = repo();
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    await page.getByRole("button", { name: "Start" }).click();
    await expect(screen(page)).toContainText("ready");
    // Every socket opens and closes at once without a byte, as when the helper cannot attach the session.
    let opened = 0;
    await page.routeWebSocket(/\/terminal\//, (ws) => {
      opened++;
      // Open first (the page sees it connect), then close with nothing sent.
      setTimeout(() => void ws.close(), 100);
    });
    await page.reload();
    await expect(page.getByText("The session has ended.")).toBeVisible();
    await page.waitForTimeout(3000);
    expect(opened).toBeLessThanOrEqual(3);
    await page.unrouteAll();
    await stopAndDismiss(page);
  } finally {
    await setCommands(page, "");
  }
});

// A redraw is drawn at the width the view had when it connected. If the view narrows before the redraw arrives
// (the layout settling), it must take the redraw at that width first and only then fit, or the long line wraps
// differently from where the redraw put the cursor and the next output overwrites a line (CI lost `ready` this way).
test("a view that narrows before its redraw arrives keeps every line", async ({
  page,
}) => {
  await setCommands(page, fake);
  try {
    const dir = repo();
    await page.setViewportSize({ width: 1600, height: 900 });
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    // A prompt long enough to wrap over a different number of rows at the two widths.
    await typeIn(page, page, "First prompt", `long ${"word ".repeat(60)}end`);
    await page.getByRole("button", { name: "Start" }).click();
    await expect(screen(page)).toContainText("ready");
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
    await say(page, "after");
    await expect(screen(page)).toContainText("after");
    await expect(screen(page)).toContainText("ready");
    await page.unrouteAll();
    await stopAndDismiss(page);
  } finally {
    await setCommands(page, "");
  }
});

// Resume a conversation: New session reopens a conversation of the reader's by its id, with Anvil's server added
// (docs/decisions.md, "Terminal agents get Anvil's tools"); the first prompt is not offered.
test("New session resumes a conversation by its id", async ({ page }) => {
  await setCommands(page, fake);
  try {
    const dir = repo();
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add" }).click();
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    await page.getByRole("button", { name: "Resume by id…" }).click();
    await page.getByLabel("Resume a conversation (optional)").fill("conv-42");
    await expect(editor(page, "First prompt")).toHaveCount(0);
    await page.getByRole("button", { name: "Start" }).click();
    await expect(screen(page)).toContainText(
      /argv:--mcp-config\|\/[^|]*\/terminal\/claude-mcp\.json\|--settings\|\/[^|]*\/terminal\/claude-repo-settings\.json\|--resume\|conv-42ready/,
    );
    await stopAndDismiss(page);
  } finally {
    await setCommands(page, "");
  }
});

test("New session with pi runs the picked model", async ({ page }) => {
  await setCommands(page, fake);
  try {
    const dir = repo();
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    const form = page.getByRole("form", { name: "New session" });
    const model = combobox(page, "pi model");
    // Claude Code is picked first, then Shell: no model to pick.
    await expect(form.getByRole("button", { name: "Start" })).toBeVisible();
    await expect(model).toHaveCount(0);
    await form.getByRole("radio", { name: "Shell" }).check();
    await expect(model).toHaveCount(0);

    await form.getByRole("radio", { name: "pi" }).check();
    await expect(model).toHaveText("pi's default");
    await model.click();
    await expect(page.getByRole("option").first()).toHaveText("pi's default");
    await page.keyboard.press("Escape");
    await choose(page, "pi model", "local/fast");

    // A conversation reopened by its id is sent no model.
    await form.getByRole("button", { name: "Resume by id…" }).click();
    const conversation = form.getByLabel("Resume a conversation (optional)");
    await conversation.fill("conv-42");
    await expect(model).toHaveCount(0);
    await conversation.fill("");
    await expect(model).toHaveText("local/fast");

    await form.getByRole("button", { name: "Start" }).click();
    await expect(screen(page)).toContainText(/argv:--model\|local\/fast\|/);
    await stopAndDismiss(page);
  } finally {
    await setCommands(page, "");
  }
});

test("a tab says that Anvil's messages wait on unsent text", async ({
  page,
}) => {
  await setCommands(page, fake);
  try {
    const dir = repo();
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    await page
      .getByRole("form", { name: "New session" })
      .getByRole("button", { name: "Start" })
      .click();
    await expect(screen(page)).toContainText("argv:");
    const dock = page.getByTestId("repo-side-panel");
    const href = await dock
      .getByRole("link", { name: "Session page" })
      .getAttribute("href");
    const id = new URL(href!, page.url()).searchParams.get("id")!;

    await page.getByTestId("terminal").click();
    await page.keyboard.type("half a message");
    const sent = await api(page, "InboxService/StartThread", {
      repo: dir,
      subject: "Held",
      body: "x",
      tags: [id],
    });
    expect(sent.ok()).toBe(true);
    // Words, not a tooltip: the desktop app shows none.
    const tab = dock.getByRole("tab").first();
    await expect(tab).toContainText("messages wait", { timeout: 20_000 });
    await dock.getByRole("button", { name: "Switch session" }).click();
    await page.getByRole("menuitem", { name: "All sessions" }).click();
    const row = dock.getByTestId("terminal-session");
    await expect(row).toContainText(
      "Anvil's messages wait: the prompt holds unsent text",
    );
    await tab.click();

    await page.getByTestId("terminal").click();
    await page.keyboard.press("Enter");
    await expect(screen(page)).toContainText("thread Held", {
      timeout: 20_000,
    });
    await expect(tab).not.toContainText("messages wait");
    await stopAndDismiss(page);
  } finally {
    await setCommands(page, "");
  }
});

test("once stopped, an agent session shows its last screen and resumes its conversation", async ({
  page,
}) => {
  await setCommands(page, fake);
  try {
    const dir = repo();
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    await page.getByRole("button", { name: "Start" }).click();
    await say(page, "remember me");
    await expect(screen(page)).toContainText("you said: remember me");
    // Anvil saves a changed screen every 2 s; let it.
    await page.waitForTimeout(2500);
    // An ended session shows on its own page: its last screen, and Resume.
    const expand = (await page
      .getByTestId("repo-side-panel")
      .getByRole("link", { name: "Session page" })
      .getAttribute("href"))!;
    // The dock folds away, so the page's own Stop and Resume are the only ones.
    await page
      .getByTestId("repo-side-panel")
      .getByRole("button", { name: "Collapse" })
      .click();
    await page.goto(expand);

    await page.getByRole("button", { name: "Stop" }).click();
    await expect(page.getByTestId("last-screen")).toContainText(
      "you said: remember me",
    );
    await page.getByRole("button", { name: "Resume" }).click();
    await expect(screen(page)).toContainText(
      /argv:--mcp-config\|\/[^|]*\/terminal\/claude-mcp\.json\|--settings\|\/[^|]*\/terminal\/claude-repo-settings\.json\|--resume\|[0-9a-f-]{36}ready/,
    );
    await say(page, "back again");
    await expect(screen(page)).toContainText("you said: back again");

    await page.getByRole("button", { name: "Stop" }).click();
    await expect(page.getByTestId("last-screen")).toBeVisible();
    await dismissAll(page);
  } finally {
    await setCommands(page, "");
  }
});

// Session tools (docs/decisions.md, "Agent sessions: Anvil's CLI directories with the reader's essentials"): Settings
// shows each tool Anvil installs into its own CLI directories; Install missing runs each project's commands through the
// agent command (a fake that lists what it installed). The e2e server never installs at start (ANVIL_SESSION_TOOLS).
test("Settings lists the session tools and Install missing installs them", async ({
  page,
}) => {
  const dir = scratch("tools-");
  const bin = join(dir, "fake-cli");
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
`,
  );
  chmodSync(bin, 0o755);
  await page.goto("/?section=terminals");
  await page.getByLabel("Claude Code command").fill(`'${bin}' claude`);
  await page.getByLabel("pi command").fill(`'${bin}' pi`);
  await settingsSaved(page);
  await page.getByRole("link", { name: "Session tools", exact: true }).click();
  try {
    const rows = page
      .getByRole("list", { name: "Session tools" })
      .getByTestId("session-tool");
    // Five plugins, then pi's sandbox-runtime (pinned; Install missing npm-installs it into Anvil's pi directory).
    await expect(rows).toHaveCount(6);
    await expect(rows.last()).toContainText("sandbox-runtime");
    await expect(rows.getByTestId("session-tool-state").first()).toHaveText(
      "not checked yet",
    );
    await page.getByRole("button", { name: "Install missing" }).click();
    for (const row of await rows.all())
      await expect(row.getByTestId("session-tool-state")).toHaveText(
        "installed",
      );
    await expect(rows.filter({ hasText: "pi-subagents" })).toContainText("pi");
  } finally {
    await setCommands(page, "");
  }
});

test("Settings keeps an ordered list of agents: add, set the CLI and model, move, remove", async ({
  page,
}) => {
  await page.goto("/?section=terminals");
  const rows = page.getByTestId("agent");
  await page.getByRole("button", { name: "Add agent" }).click();
  await page.getByRole("button", { name: "Add agent" }).click();
  await page.getByLabel("Agent 1 model").fill("opus");
  await page.getByRole("combobox", { name: "Agent 2 CLI" }).click();
  await page.getByRole("option", { name: "pi" }).click();
  // pi's model is picked from pi's own list, never typed.
  await page.getByRole("combobox", { name: "Agent 2 model" }).click();
  await page.getByRole("option", { name: "Fast · local/fast" }).click();
  await page.getByRole("button", { name: "Move agent 2 up" }).click();
  await settingsSaved(page);

  // Saved in order: pi first now, then Claude Code.
  await page.reload();
  await expect(rows).toHaveCount(2);
  await expect(page.getByRole("combobox", { name: "Agent 1 CLI" })).toHaveText(
    /pi/,
  );
  await expect(
    page.getByRole("combobox", { name: "Agent 1 model" }),
  ).toHaveText(/local\/fast/);
  await expect(page.getByRole("combobox", { name: "Agent 2 CLI" })).toHaveText(
    /Claude Code/,
  );
  await expect(page.getByLabel("Agent 2 model")).toHaveValue("opus");

  // Removed and saved: the list is empty again, for the specs after this one.
  await page.getByRole("button", { name: "Remove agent 1" }).click();
  await page.getByRole("button", { name: "Remove agent 1" }).click();
  await expect(rows).toHaveCount(0);
  await settingsSaved(page);
  await page.reload();
  await expect(page.getByRole("button", { name: "Add agent" })).toBeVisible();
  await expect(rows).toHaveCount(0);
});

test("Settings keeps the point of contact, and it answers everything only once one is set", async ({
  page,
}) => {
  await page.goto("/?section=terminals");
  const everything = page.getByRole("switch", {
    name: "Point of contact answers everything",
  });
  await expect(everything).toBeDisabled();
  await page.getByRole("combobox", { name: "Point of contact" }).click();
  await page.getByRole("option", { name: "Claude Code" }).click();
  await everything.check();
  await settingsSaved(page);
  await page.reload();
  await expect(
    page.getByRole("combobox", { name: "Point of contact" }),
  ).toHaveText(/Claude Code/);
  await expect(everything).toBeChecked();

  // None again: the toggle is off with it, for the specs after this one.
  await page.getByRole("combobox", { name: "Point of contact" }).click();
  await page.getByRole("option", { name: "None: I answer" }).click();
  await expect(everything).toBeDisabled();
  await expect(everything).not.toBeChecked();
  // Picking a CLI again starts from off.
  await page.getByRole("combobox", { name: "Point of contact" }).click();
  await page.getByRole("option", { name: "Claude Code" }).click();
  await expect(everything).not.toBeChecked();
  await page.getByRole("combobox", { name: "Point of contact" }).click();
  await page.getByRole("option", { name: "None: I answer" }).click();
  await settingsSaved(page);
  await page.reload();
  await expect(
    page.getByRole("combobox", { name: "Point of contact" }),
  ).toHaveText(/None/);
});

// Rule one (invariant 6): every running AI session shows in the status bar on any page, with what it is, its goal and
// how long it has run, and a Stop. A goal's work session, building a group, is seen and paused from Overview, not its page.
test("a goal's running work session shows in the status bar on another page, and pauses from there", async ({
  page,
}) => {
  test.setTimeout(180_000);
  await goalSetCommands(page, fake);
  const dir = goalRepo(`# Plan: one file

## Group 1: The file

Facts: 1, 2

- [ ] Make made.txt — verify: \`test -f made.txt\`
`);
  const sessions: string[] = [];
  try {
    await setUpGoal(page, dir, sessions);
    await startGoal(page, sessions);
    await buildApprovedPlan(page, 1, ["1", "2"], [
      "- [ ] Make made.txt — verify: `test -f made.txt`",
    ]);
    await goalSay(page, "make made.txt");
    await goalSay(page, "commit Add made.txt");
    await expect(goalScreen(page)).toContainText("committed");
    // What the CLI copies reaches the clipboard, UTF-8 too.
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await goalSay(page, "copy déjà vu");
    await expect
      .poll(() => page.evaluate(() => navigator.clipboard.readText()))
      .toBe("déjà vu");
    // A full-screen CLI, as Claude Code is: it clears its screen as it exits.
    await goalSay(page, "alt");
    await expect(goalScreen(page)).toContainText("ALT SCREEN");
    // The screen is read with the session list, every few seconds.
    await page.waitForTimeout(5_000);

    await page.goto("/overview");
    const ai = page.getByTestId("ai-sessions");
    await expect(ai).toHaveText(/AI \d+/);
    await ai.click();
    const group = page.getByRole("menuitem", {
      name: /^Work: .+ · \d+[smhd]$/,
    });
    await expect(group).toBeVisible();
    const name = (await group.textContent())!
      .trim()
      .replace(/ · \d+[smhd]$/, "");
    await page
      .getByRole("menuitem", { name: `Stop ${name}`, exact: true })
      .click();
    // Paused: it resumes in the same conversation, from the dock, so the status bar offers no Stop for it now.
    await page.goto("/overview");
    await ai.click();
    await expect(
      page.getByRole("menuitem", { name: `Stop ${name}`, exact: true }),
    ).toBeHidden();
    // The console keeps showing its last screen, and says why it is still.
    await page.goto("/local");
    const dock = page.getByTestId("repo-side-panel");
    const opener = page.getByRole("button", { name: "Open the console" });
    await expect(dock.filter({ visible: true }).or(opener)).toBeVisible();
    if (await opener.isVisible()) await opener.click();
    await expect(dock.getByTestId("last-screen")).toContainText("ALT SCREEN");
    await expect(
      dock.getByRole("status").filter({ hasText: "Paused." }),
    ).toBeVisible();
    // Resume brings the terminal back in the same tab, with no reload.
    await dock.getByRole("button", { name: "Resume", exact: true }).click();
    await expect(dock.getByTestId("last-screen")).toBeHidden();
    await expect(goalScreen(page)).toContainText("--resume|");
    await goalSay(page, "still here");
    await expect(goalScreen(page)).toContainText("you said: still here");
  } finally {
    for (const id of sessions)
      await api(page, "TerminalService/CancelSession", { id });
    await api(page, "LocalService/RemoveRepo", { path: dir });
    await goalSetCommands(page, "");
  }
});

// A stateless session's pane shows its cwd beside the title: a long folder path must truncate both, never collapse
// the title to nothing nor push Stop and the pane buttons out of the pane's box.
test("a split pane with a long cwd keeps its title and its buttons", async ({
  page,
}) => {
  test.setTimeout(120_000);
  await setCommands(page, fake);
  try {
    // A repository folder whose name alone is wider than a pane.
    const dir = repo(`term-${"l".repeat(90)}`);
    await page.setViewportSize({ width: 1100, height: 800 });
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    // A plain agent session: no state, so its header shows the cwd as well as the title.
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    await page.getByRole("button", { name: "Start" }).click();
    await expect(screen(page)).toContainText("ready");
    const dock = page.getByTestId("repo-side-panel");
    await dock.getByRole("button", { name: "New session" }).click();
    await dock.getByLabel("Shell").check();
    await dock.getByRole("button", { name: "Start", exact: true }).click();
    const tabsRow = dock.getByRole("tablist", { name: "Running sessions" });
    await expect(tabsRow.getByRole("tab")).toHaveCount(2);
    await expect
      .poll(async () => {
        // The Shell shares this folder, so both names carry it: the agent tab is the Claude Code one.
        const tab = tabsRow.getByRole("tab", { name: /^Claude Code/ });
        if ((await tab.getAttribute("aria-selected")) === "true") return true;
        await tab.click();
        return false;
      })
      .toBe(true);
    await dock.getByRole("button", { name: "Split right" }).click();
    await page.getByRole("menuitem", { name: /Shell/ }).click();
    await dock.getByRole("button", { name: "Expand the console" }).click();
    const pane = dock.getByRole("region", { name: /^Claude Code/ });
    // The title keeps a width of its own: Playwright calls a zero-box element invisible.
    await expect(pane.getByTestId("pane-title")).toBeVisible();
    // And the buttons stay inside the pane.
    const stop = pane.getByRole("button", { name: "Stop" });
    await expect(stop).toBeVisible();
    await expect
      .poll(async () => {
        const box = await pane.boundingBox();
        const b = await stop.boundingBox();
        return !!box && !!b && b.x >= box.x && b.x + b.width <= box.x + box.width;
      })
      .toBe(true);
  } finally {
    await page
      .getByRole("button", { name: "Restore the console" })
      .click({ timeout: 2_000 })
      .catch(() => {});
    await stopAllAndDismiss(page).catch(() => {});
    await setCommands(page, "");
  }
});

// #188 made a narrow pane's header scroll sideways so its buttons never spill under the next pane's. The guard must
// not let a long title push those buttons out of sight: the title truncates, and the buttons stay inside the pane.
// The pane's session is a running issue session: its title is the saved issue's title, and its header has Pause, Restart and Cancel.
test("a split pane with a long title keeps its buttons in the pane", async ({ page }) => {
  test.setTimeout(120_000);
  await setCommands(page, fake);
  let issue = "";
  try {
    const dir = repo();
    await page.setViewportSize({ width: 1100, height: 800 });
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    // A running issue session whose saved issue's title is long enough to eat a whole pane (the server never cuts it).
    const long =
      "Setup: AI off, one switch in Settings hides every AI feature, and the whole loop still works";
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: `New issue in ${basename(dir)}` })
      .click();
    await page.getByTestId("editor").locator(".monaco-editor").click();
    await page.keyboard.type("file it");
    await page.getByRole("button", { name: "Start with Claude Code" }).click();
    await toSessionPage(page);
    issue = sessionId(page);
    await expect(screen(page)).toContainText("ready");
    await say(page, `propose ${long}`);
    await page
      .getByRole("region", { name: "Proposed issue" })
      .getByRole("button", { name: "Approve", exact: true })
      .click();
    const approved = page.getByRole("complementary", { name: "Approved issue" });
    await approved.getByRole("button", { name: "Save" }).click();
    await expect(approved.getByTestId("issue-progress")).toHaveText(
      "Saved in Anvil.",
    );
    // Back to Local with a second, short-named session: split right, the long one becomes a pane in a group.
    await page.goto("/local");
    const dock = page.getByTestId("repo-side-panel");
    const opener = page.getByRole("button", { name: "Open the console" });
    await expect(dock.filter({ visible: true }).or(opener)).toBeVisible();
    if (await opener.isVisible()) await opener.click();
    await dock.getByRole("button", { name: "New session" }).click();
    await dock.getByLabel("Shell").check();
    await dock.getByRole("button", { name: "Start", exact: true }).click();
    const tabsRow = dock.getByRole("tablist", { name: "Running sessions" });
    await expect(tabsRow.getByRole("tab")).toHaveCount(2);
    // The Shell's Start can still take the shown tab while it joins: click the long one until it stays selected.
    await expect
      .poll(async () => {
        const tab = tabsRow.getByRole("tab", { name: long });
        if ((await tab.getAttribute("aria-selected")) === "true") return true;
        await tab.click();
        return false;
      })
      .toBe(true);
    await dock.getByRole("button", { name: "Split right" }).click();
    await page.getByRole("menuitem", { name: /Shell/ }).click();
    // The expanded console gives each pane half the window: room for its buttons, not for its title and its buttons.
    await dock.getByRole("button", { name: "Expand the console" }).click();
    const pane = dock.getByRole("region", { name: long });
    await expect(pane).toBeVisible();
    // A button scrolled out of the pane is still "visible" to Playwright: the check is its box, inside the pane's.
    // A session building a group has the longest label here: "Cancel group 1".
    await pane
      .getByRole("button", { name: "Cancel" })
      .evaluate((b) => (b.textContent = "Cancel group 1"));
    for (const name of ["Pause", "Restart", "Cancel group 1"]) {
      const button = pane.getByRole("button", { name });
      await expect(button).toBeVisible();
      await expect
        .poll(async () => {
          const box = await pane.boundingBox();
          const b = await button.boundingBox();
          return !!box && !!b && b.x >= box.x && b.x + b.width <= box.x + box.width;
        })
        .toBe(true);
    }
    // The truncated title is still all there, in its title.
    await expect(pane.getByTestId("pane-title")).toHaveAttribute(
      "title",
      new RegExp(`^\\w+: ${long}$`),
    );
  } finally {
    // A failed assertion can leave the console expanded, covering the Settings fields setCommands fills.
    await page.getByRole("button", { name: "Restore the console" }).click({ timeout: 2_000 }).catch(() => {});
    if (issue) await api(page, "TerminalService/CancelSession", { id: issue });
    // The Shell stays running beside the cancelled issue: leave the dock empty for the specs after this one.
    await stopAllAndDismiss(page).catch(() => {});
    await setCommands(page, "");
  }
});

test("Revoke agents' access asks first, then says it is done", async ({
  page,
}) => {
  await page.goto("/?section=terminals");
  let revokes = 0;
  page.on("request", (r) => {
    if (r.url().endsWith("/RevokeAgentAccess")) revokes++;
  });
  const revoke = page.getByRole("button", { name: "Revoke agents' access" });
  const said = page.getByTestId("revoked");

  let asked = "";
  page.once("dialog", (d) => {
    asked = d.message();
    void d.dismiss();
  });
  await revoke.click();
  expect(asked).toContain("Every running agent loses Anvil's tools");
  await expect(said).toBeEmpty();
  expect(revokes).toBe(0);

  page.once("dialog", (d) => void d.accept());
  await revoke.click();
  await expect(said).toContainText("Revoked.");
  expect(revokes).toBe(1);

  await page.route("**/RevokeAgentAccess", (route) => route.abort());
  page.once("dialog", (d) => void d.accept());
  await revoke.click();
  await expect(said).toContainText("Not revoked:");
});

// A session has one size, the size of the window used last (docs/decisions.md): the other window draws it at that size
// and says so, until a click there or the first one's closing gives it its own.
test("two windows on one session agree on its size: the one used last sets it", async ({
  page,
  context,
}) => {
  await setCommands(page, fake);
  /** How many times each window asked the CLI to repaint (Ctrl+L). */
  const repaints = new Map<Page, number>();
  const watch = (p: Page) => {
    repaints.set(p, 0);
    p.on("websocket", (ws) =>
      ws.on("framesent", ({ payload }) => {
        if (payload.toString() === "\x0c") repaints.set(p, repaints.get(p)! + 1);
      }),
    );
  };
  const rows = (p: Page) => screen(p).locator("> div").count();
  const notice = (p: Page) =>
    p.getByRole("button", {
      name: "This session fits another screen. Click to fit it here.",
    });
  try {
    const dir = repo();
    watch(page);
    await page.setViewportSize({ width: 1600, height: 1000 });
    await page.goto("/local");
    await page.getByRole("button", { name: "+ Repository" }).click();
    await page.getByLabel("Repository folder").fill(dir);
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await page
      .getByRole("region", { name: basename(dir), exact: true })
      .getByRole("button", { name: "New session in main" })
      .click();
    await page.getByRole("button", { name: "Start" }).click();
    await expect(screen(page)).toContainText("ready");
    const href = (await page
      .getByTestId("repo-side-panel")
      .getByRole("link", { name: "Session page" })
      .getAttribute("href"))!;
    await page.goto(href);
    await expect(screen(page)).toContainText("ready");
    await expect(notice(page)).toHaveCount(0);
    await expect.poll(() => repaints.get(page)).toBeGreaterThan(0);
    const tall = await rows(page);

    // Opened in a smaller window: both have its size, and only the first says so.
    const second = await context.newPage();
    watch(second);
    await second.setViewportSize({ width: 900, height: 600 });
    const asked = repaints.get(page);
    await second.goto(href);
    await expect(screen(second)).toContainText("ready");
    await expect(notice(page)).toBeVisible();
    await expect(notice(second)).toHaveCount(0);
    const short = await rows(second);
    expect(short).toBeLessThan(tall);
    await expect.poll(() => rows(page)).toBe(short);
    await expect.poll(() => repaints.get(second)).toBeGreaterThan(0);

    // A line longer than the smaller window wraps at the same place in both.
    await second.getByTestId("terminal").click();
    await second.keyboard.type("x".repeat(200));
    await second.keyboard.press("Enter");
    await expect(screen(second)).toContainText("you said: x");
    await expect
      .poll(() => screen(page).innerText())
      .toBe(await screen(second).innerText());

    // The first window changes size: its session does not.
    await page.setViewportSize({ width: 1500, height: 900 });
    await page.waitForTimeout(1000);
    await expect(notice(page)).toBeVisible();
    expect(await rows(second)).toBe(short);
    expect(repaints.get(page)).toBe(asked);

    // A click there takes it over, at the size the window has now.
    await notice(page).click();
    await expect(notice(page)).toHaveCount(0);
    await expect(notice(second)).toBeVisible();
    await expect.poll(() => rows(page)).toBeGreaterThan(short);
    const now = await rows(page);
    await expect.poll(() => rows(second)).toBe(now);

    // A key in the second takes it back; closing it gives the first its size again, with no click.
    await second.getByTestId("terminal").locator("textarea").press("a");
    await expect(notice(page)).toBeVisible();
    await expect.poll(() => rows(page)).toBe(short);
    await second.close();
    await expect(notice(page)).toHaveCount(0);
    await expect.poll(() => rows(page)).toBe(now);
    await page.getByRole("button", { name: "Stop", exact: true }).click();
    await dismissAll(page);
  } finally {
    await setCommands(page, "");
  }
});

test("a clicked link in the terminal opens", async ({ page }) => {
  await page.context().route("https://other.test/**", (r) =>
    r.fulfill({ contentType: "text/html", body: "another site" }),
  );
  const asked: string[] = [];
  page.on("dialog", (d) => {
    asked.push(d.message());
    void d.dismiss();
  });
  await page.goto("/local");
  const cwd = repo();
  const started = await api(page, "TerminalService/StartTerminal", {
    kind: "shell",
    cwd,
    prompt: "",
    purpose: "",
  });
  const id = (await started.json()).session.id as string;
  const its = `/local/terminal?id=${encodeURIComponent(id)}`;
  const show = async () => {
    await page.goto(its);
    await expect(screen(page)).toHaveText(/\S/);
  };
  const print = async (text: string) => {
    writeFileSync(join(cwd, "printed"), `${text}\n`);
    await say(page, "clear; cat printed");
    await expect(screen(page)).not.toContainText("cat printed");
  };
  /** The middle of `text`, the last time it shows. */
  const place = async (text: string) => {
    await expect(screen(page)).toContainText(text);
    return screen(page).evaluate((rows, text) => {
      const all = document.createTreeWalker(rows, NodeFilter.SHOW_TEXT);
      const range = document.createRange();
      while (all.nextNode()) {
        const at = all.currentNode.textContent!.indexOf(text);
        if (at < 0) continue;
        range.setStart(all.currentNode, at);
        range.setEnd(all.currentNode, at + text.length);
      }
      const { x, y, width, height } = range.getBoundingClientRect();
      return { x: x + width / 2, y: y + height / 2 };
    }, text);
  };
  const leadsTo = page.getByTestId("link-address");
  const opens = async (text: string, url: string) => {
    const { x, y } = await place(text);
    await page.mouse.move(x, y);
    await expect(leadsTo, "where it leads, before the click").toHaveText(url);
    const [tab] = await Promise.all([
      page.waitForEvent("popup"),
      page.mouse.click(x, y),
    ]);
    await expect(tab).toHaveURL(url);
    await tab.close();
  };

  await show();
  const long = `https://other.test/${"way/".repeat(60)}end?with=1`;
  // Wide letters: two columns each.
  await print(`需求已确认请查看结果 ${long}.`);
  // As printed, and once the screen is drawn again.
  for (const again of [false, true]) {
    if (again) await show();
    await expect(screen(page)).toContainText("end?with=1");
    await opens("other.test", long);
    await opens("end?with=1", long);
  }
  await page.mouse.move(0, 0);
  await expect(leadsTo).toHaveCount(0);

  // A label says anything: its address shows, and no box asks.
  await print("\x1b]8;;https://other.test/real\x07https://bank.test\x1b]8;;\x07 end");
  await opens("bank", "https://other.test/real");
  // Only a web address is a link: these show nothing under the mouse, and a click opens nothing.
  for (const url of ["javascript:window.ran=1", "file:///etc/passwd", "ftp://other.test/x"]) {
    await print(`\x1b]8;;${url}\x07label-${url.slice(0, 3)}\x1b]8;;\x07 end`);
    const { x, y } = await place(`label-${url.slice(0, 3)}`);
    await page.mouse.move(x, y);
    await page.mouse.click(x, y);
    await page.waitForTimeout(500);
    await expect(leadsTo).toHaveCount(0);
  }
  expect(await page.evaluate(() => "ran" in window)).toBe(false);
  expect(page.context().pages()).toHaveLength(1);
  await expect(page).toHaveURL(its);
  expect(asked).toEqual([]);

  // Beside a link, on a right click and as a selection ends on it, nothing opens.
  await print("go https://other.test/one now");
  const link = await place("other.test");
  const beside = await place("now");
  await page.mouse.click(beside.x, beside.y);
  await page.mouse.click(link.x, link.y, { button: "right" });
  await page.mouse.move(link.x - 40, link.y);
  await page.mouse.down();
  await page.mouse.move(link.x, link.y, { steps: 5 });
  await page.mouse.up();
  await page.waitForTimeout(500);
  expect(page.context().pages()).toHaveLength(1);

  // This Anvil's own opens here.
  await print(`${new URL(page.url()).origin}/issues`);
  await expect(screen(page)).toContainText("/issues");
  const own = await place("http");
  await page.mouse.move(own.x, own.y);
  await page.mouse.click(own.x, own.y);
  await expect(page).toHaveURL(/\/issues$/);
  expect(page.context().pages()).toHaveLength(1);
  await api(page, "TerminalService/StopTerminal", { id });
});
