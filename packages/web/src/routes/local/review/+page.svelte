<script lang="ts">
	// A local review's page (lib/local-review): a worktree's changes that are not in a pull request yet
	// (`?path=…&mode=…&base=…`). Needs no Forgejo sign-in.
	import Desktop from '#lib/local-review/Desktop.svelte';
	import Phone from '#lib/local-review/Phone.svelte';
	import { LocalReview } from '#lib/local-review/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';

	const view = new LocalReview();
</script>

{#if phoneWindow()}<Phone {view} />{:else}<Desktop {view} />{/if}
