<!--
	Settings › Browser access: the password, whether a browser may sign in, and this Anvil's name. Saved by each button.
	The app's window sets a password outright; a browser gives the current one (the server decides which it is).
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { ConnectError } from '@connectrpc/connect';
	import { btn, CopyButton, TextField } from '@anvil/design-system';
	import { AccessState } from '../client/anvil/v1/access_pb.ts';
	import { access } from '#lib/api.ts';
	import { accessCall, browserAccess, loadAccess } from '#lib/access.svelte.ts';
	import { inTauri } from '#lib/ipc.ts';
	import { toSignIn } from '#lib/signIn.ts';

	const inApp = inTauri();
	const now = $derived(browserAccess.now);
	const on = $derived(now?.state === AccessState.THIS_MAC);
	let password = $state('');
	let current = $state('');
	/** Made here, so shown: until the reader leaves this section. A typed one never is. */
	let generated = $state('');
	let name = $state('');
	let busy = $state(false);
	let error = $state('');
	let said = $state('');

	onMount(() => void run('', async () => (await loadAccess(), (name = now?.name ?? ''))));

	/** Five groups of five, over 120 bits. No letters that look alike (i l o 0 1): the reader may type it on a phone. */
	function generate() {
		const letters = 'abcdefghjkmnpqrstuvwxyz23456789';
		const picked = Array.from(crypto.getRandomValues(new Uint8Array(25)), (byte) => letters[byte % letters.length]).join('');
		password = generated = picked.replace(/.{5}(?=.)/g, '$&-');
	}

	async function run(done: string, action: () => Promise<unknown>) {
		busy = true;
		error = said = '';
		try {
			await action();
			said = done;
		} catch (e) {
			error = ConnectError.from(e).rawMessage;
		} finally {
			busy = false;
		}
	}
	async function savePassword() {
		await accessCall(access.setPassword({ password, current }));
		password = current = '';
	}
	const setPassword = () =>
		run('The password is set. Every browser is signed out.', async () => {
			await savePassword();
			// This one too.
			if (!inApp) toSignIn();
		});
	const turnOn = () =>
		run('', async () => {
			if (password) await savePassword();
			await accessCall(access.setAccess({ state: AccessState.THIS_MAC }));
		});
	function turnOff() {
		if (!confirm(inApp ? 'Turn browser access off? Every browser is signed out.' : 'Turn browser access off? Every browser is signed out, this one too. Only the Anvil app or “sudo anvil access on” turns it on again.')) return;
		void run('', async () => {
			await accessCall(access.setAccess({ state: AccessState.OFF }));
			if (!inApp) toSignIn();
		});
	}
	const signOut = () => run('', async () => (await access.signOut({}), toSignIn()));
	const signOutEverywhere = () =>
		run('Every browser is signed out.', async () => {
			await accessCall(access.signOutEverywhere({}));
			if (!inApp) toSignIn();
		});
	const row = 'grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-8 gap-y-2 border-b border-[var(--ds-line)] py-3.5 font-sans';
	const small = 'text-[12px] leading-[1.45] text-muted-foreground';
</script>

{#if now}
	<div class={row}>
		<span class="grid gap-0.5">
			<span class="text-[13px] font-medium text-foreground" data-testid="access-state">{on ? 'On, for this Mac only' : 'Off'}</span>
			<span class={small}>
				{#if !on}No browser can use Anvil. {now.passwordSet ? '' : 'Set a password below to turn it on.'}
				{:else}{now.browsers === 1 ? '1 browser is' : `${now.browsers} browsers are`} signed in. A browser stays signed in until you sign it out, change the password, or don't use it for 30 days.{/if}
			</span>
		</span>
		{#if on}<button type="button" class={btn()} disabled={busy} onclick={turnOff}>Turn off</button>
		{:else}<button type="button" class={btn('primary')} disabled={busy || !(password || now.passwordSet)} onclick={turnOn}>Turn on</button>{/if}
	</div>
	{#if on}
		<div class={row}>
			<span class="grid gap-0.5">
				<span class="text-[13px] font-medium text-foreground">Address</span>
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a whole address, opened in a browser -->
				<a class="font-mono text-[13px] text-foreground underline" href={now.address} target="_blank" rel="noreferrer" data-testid="access-address">{now.address}</a>
			</span>
			<CopyButton label="Copy the address" text={() => now.address} />
		</div>
	{/if}
	<form
		class="border-b border-[var(--ds-line)] pb-3.5"
		onsubmit={(event) => {
			event.preventDefault();
			void setPassword();
		}}
	>
		<input type="text" name="username" value="anvil" autocomplete="username" hidden />
		{#if !inApp}<TextField layout="row" id="access-current" type="password" autocomplete="current-password" label="Current password" bind:value={current} disabled={busy} />{/if}
		<TextField
			layout="row"
			id="access-password"
			type="password"
			autocomplete="new-password"
			label="New password"
			help="Whoever knows it can do everything here, terminals included. Anvil keeps only a hash of it."
			bind:value={password}
			disabled={busy}
		/>
		{#if generated && (!password || password === generated)}
			<p class="m-0 flex items-center justify-end gap-2 pt-3.5 {small}">
				<span>Copy it now: Anvil won't show it again.</span>
				<code class="font-mono text-[13px] text-foreground" data-testid="generated-password">{generated}</code>
				<CopyButton label="Copy the password" text={() => generated} />
			</p>
		{/if}
		<span class="flex justify-end gap-2 pt-3.5">
			<button type="button" class={btn()} disabled={busy} onclick={generate}>Generate</button>
			<button type="submit" class={btn()} disabled={busy || !password}>{now.passwordSet ? 'Change password' : 'Set password'}</button>
		</span>
	</form>
	{#if on}
		<div class="flex justify-end gap-2 border-b border-[var(--ds-line)] py-3.5">
			{#if !inApp}<button type="button" class={btn()} disabled={busy} onclick={signOut}>Sign out</button>{/if}
			<button type="button" class={btn()} disabled={busy} onclick={signOutEverywhere}>Sign out everywhere</button>
		</div>
	{/if}
	<TextField
		layout="row"
		id="access-name"
		label="This Anvil's name"
		help="On the password page, beside Anvil's own name and in every browser tab. Empty: this Mac's name."
		bind:value={name}
		disabled={busy}
		onchange={() => run('Name saved.', async () => (await accessCall(access.setName({ name })), (name = now?.name ?? '')))}
	/>
{/if}
{#if error}<p role="alert" class="m-0 py-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{error}</p>{/if}
{#if said}<p role="status" class="m-0 py-3.5 font-sans text-[12px] text-muted-foreground">{said}</p>{/if}
