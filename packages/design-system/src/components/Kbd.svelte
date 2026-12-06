<script lang="ts">
	import { kbd } from '../classes.ts';

	let { keys }: { keys: string } = $props();
</script>

<kbd class={kbd}>{keys}</kbd>
