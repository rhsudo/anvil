// A goal's PR link: a Local PR's url (`local:<main checkout>#<n>`, as the server stores it) opens Anvil's own Local PR
// page; a Forgejo url opens as it is. The page's route is resolved by the caller, so this stays a plain function its
// tests can run.

const LOCAL = "local:";

/** The main checkout and number of a Local PR's url; `undefined` for any other url. */
export function localPr(url: string): { path: string; n: string } | undefined {
  if (!url.startsWith(LOCAL)) return undefined;
  const at = url.lastIndexOf("#");
  const n = url.slice(at + 1);
  return at > LOCAL.length && /^\d+$/.test(n)
    ? { path: url.slice(LOCAL.length, at), n }
    : undefined;
}

/** Where the PR opens: the Local PR page (`localPage`, resolved by the caller) for a Local PR, else the url itself. */
export function prHref(url: string, localPage = "/local/pr"): string {
  const local = localPr(url);
  return local
    ? `${localPage}?${new URLSearchParams({ path: local.path, n: local.n }).toString()}`
    : url;
}

/** The PR as `#n`: a Local PR's number, or a Forgejo page's last segment. */
export function prLabel(url: string): string {
  return `#${localPr(url)?.n ?? url.replace(/\/+$/, "").split("/").at(-1) ?? ""}`;
}

/** Where an issue's linked PR opens in Anvil: a Local PR's page, else Anvil's own PR page for its `owner/name` and
 * number (`prPage`: the caller's resolved route, `/pr/owner/name/n` by default). */
export function issuePrHref(
  link: { url: string; repo: string; number: bigint },
  prPage = (repo: string, n: bigint) => `/pr/${repo}/${n}`,
  localPage = "/local/pr",
): string {
  return localPr(link.url)
    ? prHref(link.url, localPage)
    : prPage(link.repo, link.number);
}

/** The same PR page on its CI (the Checks tab). */
export const ciHref = (href: string) =>
  `${href}${href.includes("?") ? "&" : "?"}tab=checks`;

/** Where a goal group's PR opens in Anvil: a Local PR's page; a Forgejo PR (`…/<owner>/<name>/pulls/<n>`) Anvil's own
 * PR page (`prPage`, as in `issuePrHref`); any other url as it is. */
export function goalPrHref(
  url: string,
  prPage = (repo: string, n: bigint) => `/pr/${repo}/${n}`,
  localPage = "/local/pr",
): string {
  if (localPr(url)) return prHref(url, localPage);
  const m = /^https?:\/\/.*\/([^/]+)\/([^/]+)\/pulls\/(\d+)\/?$/.exec(url);
  return m ? prPage(`${m[1]}/${m[2]}`, BigInt(m[3])) : url;
}
