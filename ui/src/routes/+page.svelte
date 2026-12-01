<script lang="ts">
	import { onMount } from 'svelte';
	import { health, settings } from '#lib/api.ts';

	let status = $state('connecting…');
	let version = $state('');
	let tick = $state(0);
	let streamError = $state('');
	let baseUrl = $state('');
	let saveMessage = $state('');

	onMount(() => {
		const abort = new AbortController();
		void health.check({}).then(
			(r) => ((status = r.status), (version = r.version)),
			(e: Error) => (status = `error: ${e.message}`)
		);
		void settings.getSettings({}).then((r) => (baseUrl = r.settings?.forgejoBaseUrl ?? ''));
		void (async () => {
			try {
				for await (const event of health.watch({}, { signal: abort.signal })) tick = Number(event.tick);
			} catch (e) {
				if (!abort.signal.aborted) streamError = (e as Error).message;
			}
		})();
		return () => abort.abort();
	});

	async function save(event: SubmitEvent) {
		event.preventDefault();
		try {
			const r = await settings.updateSettings({ settings: { forgejoBaseUrl: baseUrl } });
			baseUrl = r.settings?.forgejoBaseUrl ?? '';
			saveMessage = 'Saved';
		} catch (e) {
			saveMessage = `Not saved: ${(e as Error).message}`;
		}
	}
</script>

<main>
	<h1>Anvil</h1>
	<dl>
		<dt>Service</dt>
		<dd data-testid="status">{status}</dd>
		<dt>Version</dt>
		<dd data-testid="version">{version}</dd>
		<dt>Events received</dt>
		<dd data-testid="tick">{tick}</dd>
	</dl>
	{#if streamError}<p role="alert">Event stream stopped: {streamError}</p>{/if}

	<form onsubmit={save}>
		<label for="base-url">Forgejo base URL</label>
		<input id="base-url" type="url" bind:value={baseUrl} placeholder="https://forgejo.example" />
		<button type="submit">Save</button>
		<span role="status">{saveMessage}</span>
	</form>
</main>
