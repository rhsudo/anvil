<!--
	The model a pi session starts on: pi's default first, then the models pi has (ListModels). Every place where the
	reader starts pi shows it (source-guards.test.ts), and sends its value with pi only.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { SelectField } from '@anvil/design-system';
	import { ai, loadAi } from './ai.svelte.ts';

	let { value = $bindable(''), label = 'pi model', disabled = false }: { value?: string; label?: string; disabled?: boolean } = $props();

	const options = $derived([
		{ value: '', label: "pi's default" },
		// A goal's model that pi no longer lists stays shown, as it is what would run.
		...(value && !ai.models.some((m) => m.id === value) ? [{ value, label: value }] : []),
		...ai.models.map((m) => ({ value: m.id, label: m.id }))
	]);

	onMount(() => void loadAi());
</script>

<div class="w-44 min-w-0"><SelectField ariaLabel={label} compact bind:value {options} {disabled} /></div>
