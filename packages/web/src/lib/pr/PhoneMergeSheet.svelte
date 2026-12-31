<script lang="ts">
	// The merge confirmation on a phone, over the PR's page and the Overview: style, commit title and message, and whether the
	// branch goes after. Its behaviour is actions.svelte.ts's.
	import type { Snippet } from 'svelte';
	import { PhoneSelect, PhoneSheet, PhoneSwitch, PhoneTextField, phone, press } from '@anvil/design-system';
	import type { MergeForm } from './actions.svelte.ts';

	/** `children`: what to know first, above the choices. */
	let { form, children }: { form: MergeForm; children?: Snippet } = $props();

	const titles = $derived({
		merge: `Merge #${form.number}?`,
		'merge-anyway': `Merge #${form.number} anyway?`,
		'auto-merge': `Merge #${form.number} when checks succeed?`
	});
</script>

<PhoneSheet title={titles[form.kind]} flush bind:open={form.open}>
	{@render children?.()}
	{#if form.skips}<p class="px-4 pb-3 text-[var(--ds-warning)] [overflow-wrap:anywhere]">{form.skips}</p>{/if}
	<div class={phone.fields}>
		{#if form.asksWhy}<PhoneTextField label="Why merge without them" bind:value={form.why} placeholder="Kept on the pull request" />{/if}
		<PhoneSelect label="Merge style" bind:value={form.method} options={form.methods} />
		{#if form.titled}
			<PhoneTextField label="Commit title" bind:value={form.title} placeholder={form.defaults.title} />
			<PhoneTextField label="Commit message" multiline bind:value={form.message} placeholder={form.defaults.message} />
		{/if}
		{#if form.deletesBranch}<PhoneSwitch label="Delete the branch after" help={form.actions?.headBranch} bind:checked={form.deleteBranch} />{/if}
	</div>
	<div class="px-4 pt-3">
		{#if form.error}<p role="alert" class="pb-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{form.error}</p>{/if}
		<button type="button" class="{phone.btn('primary')} w-full" disabled={form.busy || (form.asksWhy && !form.why.trim())} onclick={press(form.submit)}>{form.confirm}</button>
	</div>
</PhoneSheet>
