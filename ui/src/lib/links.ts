/** A Local PR's page query (`path=…&n=1`) from its url (`local:<main checkout>#<n>`); none for a forge's PR. */
export function localPrQuery(url: string): string | undefined {
	const m = /^local:(.*)#(\d+)$/.exec(url);
	return m ? new URLSearchParams({ path: m[1], n: m[2] }).toString() : undefined;
}

/** The route params of Anvil's page for a PR, from its `owner/name` and number: `resolve('/pr/[owner]/[repo]/[index]', prParams(…))`. */
export function prParams(repo: string, number: number | bigint) {
	const [owner = '', name = ''] = repo.split('/');
	return { owner, repo: name, index: String(number) };
}
