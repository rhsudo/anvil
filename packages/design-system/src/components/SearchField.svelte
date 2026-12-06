<script lang="ts">
	// A mono search input with its glyph inside the field; width is the caller's, since toolbars size it.
	import { searchIcon, searchInput, searchWrap } from '../classes.ts';
	import Icon from './Icon.svelte';

	let {
		value = $bindable(''),
		placeholder = 'Search…',
		label,
		width = '240px',
		oninput
	}: {
		value?: string;
		placeholder?: string;
		label: string;
		width?: string;
		oninput?: (value: string) => void;
	} = $props();
</script>

<label class={searchWrap} style:width>
	<span class="sr-only">{label}</span>
	<span class={searchIcon}><Icon name="search" size={13} /></span>
	<input
		type="search"
		class={searchInput}
		bind:value
		{placeholder}
		autocomplete="off"
		aria-label={label}
		oninput={() => oninput?.(value)}
	/>
</label>
