<script lang="ts">
	// The merge confirmation (donor components/PrActions.tsx) as a sheet: style, commit title and message, and whether
	// the branch goes after. Opened from the PR's inspector and the Overview's Merge rows. Its behaviour is
	// pr/actions.svelte.ts's.
	import { Button, CheckboxField, press, SelectField, Sheet, TextArea, TextField, btn } from '@anvil/design-system';
	import type { MergeForm } from '#lib/pr/actions.svelte.ts';

	let { form }: { form: MergeForm } = $props();

	// The form's id, so the footer's submit reaches it; unique per sheet (the Overview has one per row).
	const uid = $props.id();
	const id = `merge-${uid}`;
</script>

<Sheet bind:open={form.open} title={form.heading} label="Merge #{form.number}">
	<form {id} class="flex flex-col gap-3" onsubmit={press(form.submit)} data-testid="merge-panel">
		{#if form.skips}<p class="m-0 font-sans text-[12px] text-[var(--ds-warning)]">{form.skips}</p>{/if}
		{#if form.asksWhy}<TextField label="Why merge without them" bind:value={form.why} placeholder="Kept on the pull request" />{/if}
		<SelectField label="Merge style" bind:value={form.method} options={form.methods} />
		{#if form.titled}
			<!-- Optional, as on Forgejo's page: left closed and empty, the commit gets the defaults. -->
			<details class="font-sans text-[12px]" bind:open={form.editing}>
				<summary class="cursor-pointer text-muted-foreground hover:text-foreground">Edit commit message</summary>
				<div class="mt-2 flex flex-col gap-2">
					<TextField label="Commit title" bind:value={form.title} placeholder={form.defaults.title} />
					<TextArea label="Commit message" rows={3} bind:value={form.message} placeholder={form.defaults.message} />
				</div>
			</details>
		{/if}
		{#if form.deletesBranch}<CheckboxField label="Delete {form.actions?.headBranch} after merging" bind:checked={form.deleteBranch} />{/if}
		{#if form.error}<p role="alert" class="m-0 font-sans text-[12px] text-[var(--ds-danger)]">{form.error}</p>{/if}
	</form>
	{#snippet footer()}
		<Button onclick={() => (form.open = false)}>Cancel</Button>
		<button type="submit" form={id} class={btn('primary')} disabled={form.busy || (form.asksWhy && !form.why.trim())}>{form.confirm}</button>
	{/snippet}
</Sheet>
