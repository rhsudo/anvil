<script lang="ts">
	// An on/off setting drawn as a switch: still a real checkbox (role="switch"), so Space, forms and screen readers
	// work as they should. Stacked, the label sits beside it; as a row, the label and help are on the left.
	import { fieldHelp, fieldLabel, fieldRow, toggle } from '../classes.ts';

	let {
		checked = $bindable(false),
		label,
		help,
		disabled = false,
		name,
		id,
		layout = 'stacked',
		onchange
	}: {
		checked?: boolean;
		label: string;
		help?: string;
		disabled?: boolean;
		name?: string;
		id?: string;
		layout?: 'stacked' | 'row';
		onchange?: (checked: boolean) => void;
	} = $props();

	const fallbackId = $props.id();
	const inputId = $derived(id ?? fallbackId);
</script>

{#if layout === 'row'}
	<div class={fieldRow}>
		<div class="grid content-start gap-1">
			<label for={inputId} class={fieldLabel}>{label}</label>
			{#if help}<p class={fieldHelp}>{help}</p>{/if}
		</div>
		<span class="justify-self-end">
			<input id={inputId} type="checkbox" role="switch" {name} {disabled} bind:checked class={toggle} onchange={() => onchange?.(checked)} />
		</span>
	</div>
{:else}
	<div class="grid gap-1 py-1">
		<span class="flex items-center gap-2.5">
			<input id={inputId} type="checkbox" role="switch" {name} {disabled} bind:checked class={toggle} onchange={() => onchange?.(checked)} />
			<label for={inputId} class="{fieldLabel} {disabled ? 'opacity-50' : 'cursor-pointer'}">{label}</label>
		</span>
		{#if help}<p class="{fieldHelp} pl-[40px]">{help}</p>{/if}
	</div>
{/if}
