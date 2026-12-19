import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ciHref,
  goalPrHref,
  issuePrHref,
  localPr,
  prHref,
  prLabel,
} from "./prLinks.ts";

void test("a Local PR opens the Local PR page with its folder and number", () => {
  const url = "local:/Users/me/My Repo#12";
  assert.deepEqual(localPr(url), { path: "/Users/me/My Repo", n: "12" });
  assert.equal(prHref(url), "/local/pr?path=%2FUsers%2Fme%2FMy+Repo&n=12");
  assert.equal(
    prHref(url, "/base/local/pr"),
    "/base/local/pr?path=%2FUsers%2Fme%2FMy+Repo&n=12",
  );
  assert.equal(prLabel(url), "#12");
});

void test("a folder with a # keeps it: the number is after the last one", () => {
  assert.deepEqual(localPr("local:/w/a#b#3"), { path: "/w/a#b", n: "3" });
});

void test("a Forgejo PR opens as it is, labelled by its number", () => {
  const url = "https://git.example/o/r/pulls/7";
  assert.equal(localPr(url), undefined);
  assert.equal(prHref(url), url);
  assert.equal(prLabel(url), "#7");
});

void test("a local: url with no number is not a Local PR", () => {
  assert.equal(localPr("local:/w/a"), undefined);
  assert.equal(localPr("local:#3"), undefined);
});

void test("an issue's Forgejo PR opens Anvil's own PR page, a Local one the Local PR page; CI is its Checks tab", () => {
  const forgejo = {
    url: "https://forge.test/rh/anvil/pulls/7",
    repo: "rh/anvil",
    number: 7n,
  };
  assert.equal(issuePrHref(forgejo), "/pr/rh/anvil/7");
  assert.equal(ciHref(issuePrHref(forgejo)), "/pr/rh/anvil/7?tab=checks");
  const local = { url: "local:/w/repo#3", repo: "", number: 3n };
  assert.equal(issuePrHref(local), "/local/pr?path=%2Fw%2Frepo&n=3");
  assert.equal(
    ciHref(issuePrHref(local)),
    "/local/pr?path=%2Fw%2Frepo&n=3&tab=checks",
  );
});

void test("a goal group's Local PR opens the Local PR page", () => {
  assert.equal(goalPrHref("local:/w/repo#3"), "/local/pr?path=%2Fw%2Frepo&n=3");
});

void test("a goal group's Forgejo PR opens Anvil's own PR page, under any base path", () => {
  assert.equal(
    goalPrHref("http://forge.test/rh/anvil/pulls/7"),
    "/pr/rh/anvil/7",
  );
  assert.equal(
    goalPrHref(
      "https://host/git/rh/anvil/pulls/12/",
      (r, n) => `/base/pr/${r}/${n}`,
    ),
    "/base/pr/rh/anvil/12",
  );
});

void test("a goal group's other url opens as it is", () => {
  assert.equal(
    goalPrHref("https://example.com/elsewhere"),
    "https://example.com/elsewhere",
  );
});
