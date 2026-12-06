<script lang="ts">
	// A one-line notice under the chrome: a warning, an error, or a quiet fact.
	import { banner, bannerTone } from '../classes.ts';
	import Icon from './Icon.svelte';
	import type { Snippet } from 'svelte';

	let {
		tone = 'muted',
		icon,
		children
	}: { tone?: 'warn' | 'danger' | 'info' | 'muted'; icon?: 'alert' | 'info' | 'check'; children: Snippet } = $props();
</script>

<div class="{banner} {bannerTone[tone]}" role={tone === 'danger' ? 'alert' : 'status'}>
	{#if icon}<Icon name={icon} size={13} />{/if}
	{@render children()}
</div>
