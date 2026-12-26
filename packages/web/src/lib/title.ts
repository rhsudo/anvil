/** A page's title: its own name, then this Anvil's, so a browser's tabs tell two Anvils apart. */
export const fullTitle = (page: string, anvil: string) => [page, anvil, 'Anvil'].filter(Boolean).join(' · ');

/** The page's own name in its title, for Anvil's own tabs. */
export function pageOf(title: string, anvil: string): string {
	const rest = fullTitle('', anvil);
	return title.endsWith(` · ${rest}`) ? title.slice(0, -rest.length - 3) : '';
}
