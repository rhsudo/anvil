// Local changes' Checks tab (goal local-checks): the folder's working tree runs the repository's workflows through the
// same act runner Local PRs use, only when the reader presses Run. The fakes replay the snapshot's `.fake-act`, which
// is untracked here, so only the working tree carries it.
import { expect, test } from "./anvil.ts";
import { api } from "./goal.ts";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { scratch } from "./scratch.ts";

test.use({
  serverEnv: {
    PATH: `${join(import.meta.dirname, "../tests/fake-act")}:${process.env.PATH}`,
  },
});

const WORKFLOW =
  "on: pull_request\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make\n";
const PASSES = [
  '{"job":"CI/build  ","step":"Run make","msg":"built it\\n","raw_output":true}',
  '{"job":"CI/build  ","step":"Run make","msg":"✅  Success - Run make","stepResult":"success"}',
  '{"job":"CI/build  ","msg":"🏁  Job succeeded","jobResult":"success"}',
].join("\n");
const SLOW =
  '{"job":"CI/slow","step":"Run wait","msg":"waiting\\n","raw_output":true}\nsleep 30';

const git = (dir: string, ...args: string[]) =>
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
    { cwd: dir, encoding: "utf8" },
  );

/** A repository on main with `a.txt` and, unless told otherwise, a committed workflow; `.fake-act` left untracked. */
function repo(fakeAct: string, workflow = true): string {
  const dir = scratch("checks-");
  git(dir, "init", "-q");
  git(dir, "config", "core.excludesFile", "/dev/null");
  writeFileSync(join(dir, "a.txt"), "a1\n");
  if (workflow) {
    mkdirSync(join(dir, ".github/workflows"), { recursive: true });
    writeFileSync(join(dir, ".github/workflows/ci.yml"), WORKFLOW);
  }
  git(dir, "add", ".");
  git(dir, "commit", "-qm", "base");
  writeFileSync(join(dir, ".fake-act"), fakeAct);
  return dir;
}

async function open(page: Page, dir: string) {
  expect((await api(page, "LocalService/AddRepo", { path: dir })).ok()).toBe(
    true,
  );
  await page.goto(`/local/review?path=${encodeURIComponent(dir)}&tab=checks`);
  await expect(page.getByRole("button", { name: "Run checks" })).toBeVisible();
}

const row = (page: Page, name: string) =>
  page
    .getByTestId("checks-list")
    .getByTestId("check-row")
    .filter({ hasText: name });
const nothingYet = /No checks have run on these files yet/;

test("opening the tab runs nothing; Run passes with steps and log; a change marks it stale", async ({
  page,
}) => {
  const dir = repo(PASSES);
  await open(page, dir);
  await expect(page.getByTestId("checks")).toContainText(nothingYet);
  // Wait as long as a run would take to show (the fake act ends in well under a second), then look again.
  await page.waitForTimeout(3_000);
  await page.reload();
  await expect(page.getByTestId("checks")).toContainText(nothingYet);
  await expect(page.getByTestId("check-row")).toHaveCount(0);

  await page.getByRole("button", { name: "Run checks" }).click();
  await expect(row(page, "build")).toHaveAttribute("data-state", "passed", {
    timeout: 30_000,
  });
  await expect(page.getByTestId("check-steps")).toBeVisible();
  await page
    .getByTestId("check-steps")
    .getByRole("button", { name: /Run make/ })
    .click();
  await expect(page.getByTestId("step-log")).toContainText("built it");

  writeFileSync(join(dir, "a.txt"), "a2\n");
  await page.reload();
  await expect(row(page, "build")).toHaveAttribute("data-state", "passed");
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Ran on an earlier state of the files." }),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "Run again" })).toBeVisible();
});

test("Stop ends a running run, and it shows as stopped", async ({ page }) => {
  const dir = repo(SLOW);
  await open(page, dir);
  await page.getByRole("button", { name: "Run checks" }).click();
  await expect(row(page, "slow")).toHaveAttribute("data-state", "running", {
    timeout: 30_000,
  });
  // Its log is live: with Guide and Review watching too, Stop still gets through.
  await expect(page.getByTestId("step-log")).toContainText("waiting");
  await page.getByRole("button", { name: "Stop" }).click();
  await expect(row(page, "slow")).toContainText("Cancelled");
  await expect(page.getByTestId("run-state")).toContainText("Stopped");
  await expect(page.getByRole("button", { name: "Run checks" })).toBeVisible();
});

test("a run queued behind another shows Stop and Queued, then Stopped", async ({
  page,
}) => {
  const dir = repo(PASSES);
  const other = join(scratch("other-"), "wt");
  git(dir, "worktree", "add", "-q", "-b", "other", other);
  writeFileSync(join(other, ".fake-act"), SLOW);
  expect(
    (
      await api(page, "LocalService/RunLocalChecks", { path: other, number: 0 })
    ).ok(),
  ).toBe(true);
  try {
    await open(page, dir);
    await page.getByRole("button", { name: "Run checks" }).click();
    await expect(page.getByTestId("run-state")).toContainText("Queued");
    await page.getByRole("button", { name: "Stop" }).click();
    await expect(page.getByTestId("run-state")).toContainText("Stopped");
    await expect(
      page.getByRole("button", { name: "Run checks" }),
    ).toBeVisible();
  } finally {
    await api(page, "LocalService/StopLocalChecks", { path: other, number: 0 });
  }
});

test("a Local PR's run queued behind another shows Stop and Queued, then Stopped", async ({
  page,
}) => {
  const dir = repo(PASSES);
  git(dir, "branch", "feature");
  const wt = join(scratch("feature-"), "wt");
  git(dir, "worktree", "add", "-q", wt, "feature");
  writeFileSync(join(wt, "b.txt"), "b\n");
  git(wt, "add", "b.txt");
  git(wt, "commit", "-qm", "feature");
  writeFileSync(join(dir, ".fake-act"), SLOW);
  const folder = { path: dir, number: 0 };
  expect((await api(page, "LocalService/AddRepo", { path: dir })).ok()).toBe(
    true,
  );
  expect((await api(page, "LocalService/RunLocalChecks", folder)).ok()).toBe(
    true,
  );
  try {
    // Opening the PR queues its head's run behind the folder's.
    const res = await api(page, "LocalService/CreateLocalPr", {
      path: dir,
      head: "feature",
      base: "main",
      title: "Feature",
    });
    expect(res.ok()).toBe(true);
    await page.goto(
      `/local/pr?path=${encodeURIComponent(dir)}&n=1&tab=checks`,
    );
    await expect(page.getByTestId("run-state")).toContainText("Queued", {
      timeout: 20_000,
    });
    await expect(page.getByTestId("check-row")).toHaveCount(0);
    await page
      .getByTestId("checks")
      .getByRole("button", { name: "Stop" })
      .click();
    await expect(page.getByTestId("run-state")).toContainText("Stopped");
    await expect(
      page.getByRole("button", { name: "Run checks" }),
    ).toBeVisible();
  } finally {
    await api(page, "LocalService/StopLocalChecks", folder);
  }
});

test("a folder without workflows has nothing to run", async ({ page }) => {
  await open(page, repo(PASSES, false));
  await page.getByRole("button", { name: "Run checks" }).click();
  await expect(page.getByRole("alert")).toContainText(
    "there is nothing to run",
  );
});

test("with Docker down, the tab shows the Local PR refusal", async ({
  page,
}) => {
  const dir = repo(PASSES);
  writeFileSync(join(dir, ".docker-down"), "");
  await open(page, dir);
  await page.getByRole("button", { name: "Run checks" }).click();
  await expect(page.getByRole("alert")).toContainText(
    "Local checks can't run: Docker is not running",
  );
});

test("a run whose workflows have no job for the event says so", async ({
  page,
}) => {
  await open(page, repo("Could not find any stages to run"));
  await page.getByRole("button", { name: "Run checks" }).click();
  await expect(page.getByTestId("run-state")).toContainText("No jobs", {
    timeout: 30_000,
  });
  await expect(page.getByTestId("checks")).toContainText(
    "No checks reported for these files.",
  );
});
