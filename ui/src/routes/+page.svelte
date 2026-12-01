<script lang="ts">
	import { onMount } from 'svelte';
	import { auth, health, settings } from '#lib/api.ts';
	import { ConnectError } from '@connectrpc/connect';
	import type { AuthStatus } from '../client/anvil/v1/auth_pb.ts';

	let status = $state('connecting…');
	let version = $state('');
	let tick = $state(0);
	let streamError = $state('');
	let baseUrl = $state('');
	let saveMessage = $state('');
	let token = $state('');
	let authStatus = $state<AuthStatus | undefined>();
	let authError = $state('');
	let authBusy = $state(false);

	const authLine = $derived(
		authError ||
			(authStatus?.login
				? `Signed in as ${authStatus.login} · Forgejo ${authStatus.forgejoVersion}`
				: authStatus?.problem || (authStatus?.hasToken ? '' : 'Not signed in'))
	);

	/** True when the call succeeded. */
	async function authCall(call: () => Promise<{ status?: AuthStatus }>): Promise<boolean> {
		authBusy = true;
		try {
			authStatus = (await call()).status;
			authError = '';
			return true;
		} catch (e) {
			authError = ConnectError.from(e).rawMessage;
			return false;
		} finally {
			authBusy = false;
		}
	}

	async function saveToken(event: SubmitEvent) {
		event.preventDefault();
		// Kept on failure so a typo can be fixed without pasting again.
		if (await authCall(() => auth.setToken({ token }))) token = '';
	}

	onMount(() => {
		const abort = new AbortController();
		void health.check({}).then(
			(r) => ((status = r.status), (version = r.version)),
			(e: Error) => (status = `error: ${e.message}`)
		);
		void settings.getSettings({}).then((r) => (baseUrl = r.settings?.forgejoBaseUrl ?? ''));
		void authCall(() => auth.getAuth({}));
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
			// A new host forgets the token on the server; show that.
			void authCall(() => auth.getAuth({}));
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

	<form onsubmit={saveToken}>
		<label for="token">Forgejo access token (scope all)</label>
		<input id="token" type="password" autocomplete="off" bind:value={token} />
		<button type="submit" disabled={authBusy}>Sign in</button>
		{#if authStatus?.hasToken}
			<button type="button" disabled={authBusy} onclick={() => authCall(() => auth.clearToken({}))}>Sign out</button>
		{/if}
		<p data-testid="auth" aria-live="polite">{authLine}</p>
	</form>
</main>
