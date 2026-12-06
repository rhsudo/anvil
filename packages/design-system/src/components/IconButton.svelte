<script lang="ts">
	// A square chrome control that carries only a glyph; the label is its accessible name and its tooltip.
	import { iconBtn } from '../classes.ts';
	import Icon from './Icon.svelte';
	import type { IconName } from '../types.ts';

	let {
		icon,
		label,
		size = 14,
		disabled = false,
		pressed,
		onclick
	}: {
		icon: IconName;
		label: string;
		size?: number;
		disabled?: boolean;
		pressed?: boolean;
		onclick?: (event: MouseEvent) => void;
	} = $props();
</script>

<button
	type="button"
	{disabled}
	title={label}
	aria-label={label}
	aria-pressed={pressed === undefined ? undefined : pressed}
	class={iconBtn}
	onclick={onclick}
>
	<Icon name={icon} {size} />
</button>
