<script lang="ts">
	// One action and its choices: the main part runs the chosen action; the right part, a fixed 20px whatever the label, opens
	// a Menu of choices.
	import { btn } from '../classes.ts';
	import type { ButtonVariant, MenuItemData } from '../types.ts';
	import Menu from './Menu.svelte';

	let {
		label,
		items,
		variant = 'primary',
		disabled = false,
		menuLabel = 'More choices',
		onclick
	}: {
		label: string;
		items: MenuItemData[];
		variant?: ButtonVariant;
		disabled?: boolean;
		/** The right part's accessible name. */
		menuLabel?: string;
		onclick?: (event: MouseEvent) => void;
	} = $props();

	let open = $state(false);
	let toggle = $state<HTMLButtonElement>();
</script>

<div class="inline-grid grid-cols-[minmax(0,1fr)_20px]">
	<button type="button" {disabled} class="{btn(variant)} justify-center rounded-r-none" {onclick}>{label}</button>
	<button
		bind:this={toggle}
		type="button"
		{disabled}
		class="{btn(variant)} justify-center rounded-l-none border-l-[color-mix(in_oklab,currentColor_35%,transparent)] px-0"
		aria-label={menuLabel}
		aria-haspopup="menu"
		aria-expanded={open}
		onclick={() => (open = !open)}
		onkeydown={(event) => {
			if (event.key === 'ArrowDown') {
				event.preventDefault();
				open = true;
			}
		}}>▾</button
	>
</div>
<Menu bind:open {items} anchor={toggle} />
