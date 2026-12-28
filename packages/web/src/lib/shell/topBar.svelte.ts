import type { Snippet } from 'svelte';

class TopBar {
	/** What the page that shows adds to the phone's top bar, as its TopBar.svelte sets it. */
	now = $state.raw<{ sub?: string; back?: string; actions?: Snippet }>({});
}
export const topBar = new TopBar();
