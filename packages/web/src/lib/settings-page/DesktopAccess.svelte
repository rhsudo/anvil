<!-- Settings › Browser access on a computer. Its behaviour is browserAccess.svelte.ts's. -->
<script lang="ts">
	import { btn, CopyButton, press, TextField } from '@anvil/design-system';
	import { TailscaleStep } from '../../client/anvil/v1/access_pb.ts';
	import type { BrowserAccess } from './browserAccess.svelte.ts';

	let { access }: { access: BrowserAccess } = $props();

	const now = $derived(access.now);
	const inApp = $derived(access.inApp);
	const row = 'grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-8 gap-y-2 border-b border-[var(--ds-line)] py-3.5 font-sans';
	const small = 'text-[12px] leading-[1.45] text-muted-foreground';
</script>

{#if now}
	<div class={row}>
		<span class="grid gap-0.5">
			<span class="text-[13px] font-medium text-foreground" data-testid="access-state">{access.tailscale ? 'On, through Tailscale' : access.on ? 'On, for this Mac only' : 'Off'}</span>
			<span class={small}>
				{#if !access.on}No browser can use Anvil. {now.passwordSet ? '' : 'Set a password below to turn it on.'}
				{:else}{now.browsers === 1 ? '1 browser is' : `${now.browsers} browsers are`} signed in. A browser stays signed in until you sign it out, change the password, or don't use it for 30 days.{/if}
			</span>
		</span>
		{#if access.on}<button type="button" class={btn()} disabled={access.busy} onclick={press(access.turnOff)}>Turn off</button>
		{:else}<button type="button" class={btn('primary')} disabled={access.busy || !(access.password || now.passwordSet)} onclick={press(access.turnOn)}>Turn on</button>{/if}
	</div>
	{#if !access.tailscale || access.step || access.problem}
		<div class="grid gap-2 border-b border-[var(--ds-line)] py-3.5 font-sans" role="group" aria-label="Tailscale" data-testid="access-tailscale">
			<span class="text-[13px] font-medium text-foreground">Your other devices, through Tailscale</span>
			{#if access.step}
				<span class="flex items-center justify-between gap-8">
					<span role="status" class={small}>{access.step}</span>
					{#if now.step !== TailscaleStep.REMOVING}<button type="button" class={btn()} disabled={access.busy} onclick={press(access.dropTailscale)}>Stop</button>{/if}
				</span>
			{:else if access.offer}
				<span class={small}>Anvil will add these two addresses to Tailscale on this Mac, and nothing else:</span>
				<dl class="m-0 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-[12px]">
					<dt class="text-muted-foreground">Anvil</dt>
					<dd class="m-0 font-mono text-foreground [overflow-wrap:anywhere]">{access.offer.anvil}</dd>
					<dt class="text-muted-foreground">VS Code previews</dt>
					<dd class="m-0 font-mono text-foreground [overflow-wrap:anywhere]">{access.offer.previews}</dd>
				</dl>
				<span class={small}>
					Only devices on your Tailscale network reach them, and they need the password.
					Browsers then use the first address only, and every browser signs in again.
					As with any Tailscale HTTPS address, this Mac's name is listed in the public certificate log. That lets nobody in.
				</span>
				<span class="flex justify-end gap-2">
					<button type="button" class={btn()} disabled={access.busy} onclick={() => (access.offer = undefined)}>Cancel</button>
					<button type="button" class={btn('primary')} disabled={access.busy} onclick={press(access.agree)}>Add to Tailscale</button>
				</span>
			{:else if access.problem}
				<span role="alert" class="text-[12px] text-[var(--ds-danger)] [overflow-wrap:anywhere]">{access.problem}</span>
				{#if !access.tailscale}
					<span class="flex justify-end gap-2">
						<button type="button" class={btn()} disabled={access.busy} onclick={press(access.dropTailscale)}>Cancel</button>
						<button type="button" class={btn()} disabled={access.busy} onclick={press(access.lookAtTailscale)}>Retry</button>
					</span>
				{/if}
			{:else}
				<span class="flex items-center justify-between gap-8">
					<span class={small}>Anvil gets an HTTPS address that only devices on your Tailscale network reach. You see what is added first.</span>
					<button type="button" class={btn()} disabled={access.busy || !(access.password || now.passwordSet)} onclick={press(access.lookAtTailscale)}>Set up</button>
				</span>
			{/if}
		</div>
	{/if}
	{#if access.on}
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
		onsubmit={press(() => access.setPassword())}
	>
		<input type="text" name="username" value="anvil" autocomplete="username" hidden />
		{#if !inApp}<TextField layout="row" id="access-current" type="password" autocomplete="current-password" label="Current password" bind:value={access.current} disabled={access.busy} />{/if}
		<TextField
			layout="row"
			id="access-password"
			type="password"
			autocomplete="new-password"
			label="New password"
			help="Whoever knows it can do everything here, terminals included. Anvil keeps only a hash of it."
			bind:value={access.password}
			disabled={access.busy}
		/>
		{#if access.shown}
			<p class="m-0 flex items-center justify-end gap-2 pt-3.5 {small}">
				<span>Copy it now: Anvil won't show it again.</span>
				<code class="font-mono text-[13px] text-foreground" data-testid="generated-password">{access.shown}</code>
				<CopyButton label="Copy the password" text={() => access.shown} />
			</p>
		{/if}
		<span class="flex justify-end gap-2 pt-3.5">
			<button type="button" class={btn()} disabled={access.busy} onclick={access.generate}>Generate</button>
			<button type="submit" class={btn()} disabled={access.busy || !access.password}>{now.passwordSet ? 'Change password' : 'Set password'}</button>
		</span>
	</form>
	{#if access.on}
		<div class="flex justify-end gap-2 border-b border-[var(--ds-line)] py-3.5">
			{#if !inApp}<button type="button" class={btn()} disabled={access.busy} onclick={press(access.signOut)}>Sign out</button>{/if}
			<button type="button" class={btn()} disabled={access.busy} onclick={press(access.signOutEverywhere)}>Sign out everywhere</button>
		</div>
	{/if}
	<TextField
		layout="row"
		id="access-name"
		label="This Anvil's name"
		help="On the password page, beside Anvil's own name and in every browser tab. Empty: this Mac's name."
		bind:value={access.name}
		disabled={access.busy}
		onchange={access.saveName}
	/>
{/if}
{#if access.error}<p role="alert" class="m-0 py-3.5 font-sans text-[12px] text-[var(--ds-danger)]">{access.error}</p>{/if}
{#if access.said}<p role="status" class="m-0 py-3.5 font-sans text-[12px] text-muted-foreground">{access.said}</p>{/if}
