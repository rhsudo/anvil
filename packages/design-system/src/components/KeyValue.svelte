<script lang="ts">
	import { kv, kvKey, kvValue } from '../classes.ts';

	let { key, value }: { key: string; value: string } = $props();
</script>

<div class={kv}>
	<span class={kvKey}>{key}</span>
	<span class={kvValue} title={value}>{value}</span>
</div>
