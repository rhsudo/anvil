<script lang="ts">
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import Desktop from '#lib/review-list/Desktop.svelte';
	import Phone from '#lib/review-list/Phone.svelte';
	import { ReviewList } from '#lib/review-list/state.svelte.ts';

	const list = new ReviewList();
</script>

{#if phoneWindow()}<Phone {list} />{:else}<Desktop {list} />{/if}
