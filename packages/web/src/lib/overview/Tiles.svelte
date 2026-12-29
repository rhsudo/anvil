<script lang="ts">
	// Eight big numbers in two rows, each counted by the server and linking to the page that lists its items.
	import { StatTile } from '@anvil/design-system';
	import { counts } from '../overview-page/words.ts';

	let { tiles }: { tiles: ReturnType<typeof counts> } = $props();
</script>

<div class="grid grid-cols-2 gap-3 md:grid-cols-4">
	{#each tiles as t (t.label)}<StatTile {...t} />{/each}
</div>
