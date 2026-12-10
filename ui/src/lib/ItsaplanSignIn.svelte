<!--
	Settings → itsaplan: its URL and an API key (created in itsaplan under Account → API keys). Anvil checks the key with
	itsaplan before storing it, and never shows it again; Sign out forgets it.
-->
<script lang="ts">
	import { btn, TextField } from '@anvil/design-system';
	import { itsaplan as api } from './api.ts';
	import { itsaplan, loadItsaplan, reason } from './itsaplan.svelte.ts';

	let url = $state('');
	let key = $state('');
	let busy = $state(false);
	let error = $state('');
	$effect(() => {
		if (!url && itsaplan.status?.url) url = itsaplan.status.url;
	});
	const status = $derived(itsaplan.status);
	const line = $derived(
		error ||
			(!status?.signedIn
				? 'Not signed in.'
				: status.problem
					? `Signed in, but: ${status.problem}`
					: `Signed in to ${status.url} as ${status.userName}.`)
	);

	async function run(work: () => Promise<unknown>) {
		busy = true;
		error = '';
		try {
			await work();
			await loadItsaplan();
			return true;
		} catch (e) {
			error = reason(e);
			return false;
		} finally {
			busy = false;
		}
	}

	async function signIn(e: SubmitEvent) {
		e.preventDefault();
		// Kept on failure so a typo can be fixed without pasting again.
		if (await run(() => api.signIn({ url, key }))) key = '';
	}
</script>

<form id="itsaplan-form" onsubmit={signIn} hidden></form>
<TextField layout="row" form="itsaplan-form" id="itsaplan-url" type="url" label="itsaplan URL" bind:value={url} placeholder="https://itsaplan.example" disabled={busy} />
<TextField
	layout="row"
	form="itsaplan-form"
	id="itsaplan-key"
	type="password"
	autocomplete="off"
	label="itsaplan API key"
	help="Account → API keys in itsaplan. Never logged, printed or returned."
	bind:value={key}
	disabled={busy}
/>
<div class="grid grid-cols-[minmax(0,1fr)_minmax(0,1.15fr)] items-center gap-x-8 py-3.5">
	<p data-testid="itsaplan-auth" aria-live="polite" class="m-0 font-sans text-[13px] {error ? 'text-[var(--ds-danger)]' : 'text-muted-foreground'}">{line}</p>
	<span class="flex gap-2 justify-self-end">
		{#if status?.signedIn}
			<button type="button" class={btn()} disabled={busy} onclick={() => run(() => api.signOut({}))}>Sign out</button>
		{/if}
		<button type="submit" form="itsaplan-form" class={btn('primary')} disabled={busy || !url.trim() || !key.trim()}>Sign in</button>
	</span>
</div>
