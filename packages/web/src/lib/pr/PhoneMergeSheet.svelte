<script lang="ts">
	// The merge confirmation on a phone, over the PR's page and the Overview: style, commit title and message, and whether the
	// branch goes after. Its behaviour is actions.svelte.ts's.
	import type { Snippet } from 'svelte';
	import { PhoneSelect, PhoneSheet, PhoneSwitch, PhoneTextField, phone, press } from '@anvil/design-system';
	import type { MergeForm } from './actions.svelte.ts';

	/** `children`: what to know first, above the choices. */
	let { form, children }: { form: MergeForm; children?: Snippet } = $props();
</script>

<PhoneSheet title={form.auto ? `Merge #${form.number} when checks succeed?` : `Merge #${form.number}?`} flush bind:open={form.open}>
	{@render children?.()}
	<div class={phone.fields}>
		<PhoneSelect label="Merge style" bind:value={form.method} options={form.methods} />
		{#if form.titled}
			<PhoneTextField label="Commit title" bind:value={form.title} placeholder="Forgejo's default" />
			<PhoneTextField label="Commit message" multiline bind:value={form.message} placeholder="Forgejo's default" />
		{/if}
		<PhoneSwitch label="Delete the branch after" help={form.actions?.headBranch} bind:checked={form.deleteBranch} />
	</div>
	<div class="px-4 pt-3">
		{#if form.error}<p role="alert" class="pb-2 text-[14px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{form.error}</p>{/if}
		<button type="button" class="{phone.btn('primary')} w-full" disabled={form.busy} onclick={press(form.submit)}>{form.auto ? 'Merge when checks succeed' : 'Confirm merge'}</button>
	</div>
</PhoneSheet>
