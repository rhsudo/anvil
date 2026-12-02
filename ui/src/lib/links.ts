/** The route params of Anvil's page for a PR, from its `owner/name` and number: `resolve('/pr/[owner]/[repo]/[index]', prParams(…))`. */
export function prParams(repo: string, number: number | bigint) {
	const [owner = '', name = ''] = repo.split('/');
	return { owner, repo: name, index: String(number) };
}
