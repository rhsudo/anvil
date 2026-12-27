<!-- New issue as a page of its own, for any repository: what + opens on a phone. -->
<script lang="ts">
	import Desktop from '#lib/new-issue/Desktop.svelte';
	import Phone from '#lib/new-issue/Phone.svelte';
	import { NewIssue } from '#lib/new-issue/state.svelte.ts';
	import { phoneWindow } from '#lib/phone.svelte.ts';
	import Title from '#lib/Title.svelte';

	const form = new NewIssue();
</script>

<Title page="New issue" />
{#if phoneWindow()}<Phone {form} />{:else}<div class="h-full overflow-y-auto p-4"><Desktop {form} /></div>{/if}
