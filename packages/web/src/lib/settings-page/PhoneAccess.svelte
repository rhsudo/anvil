<!-- Settings › Browser access on a phone. Its behaviour is browserAccess.svelte.ts's. -->
<script lang="ts">
	import { CopyButton, PhoneTextField, phone, press } from '@anvil/design-system';
	import { TailscaleStep } from '../../client/anvil/v1/access_pb.ts';
	import type { BrowserAccess } from './browserAccess.svelte.ts';

	let { access }: { access: BrowserAccess } = $props();

	const now = $derived(access.now);
	const block = 'grid gap-3 border-b border-border px-4 py-3';
	const copy = 'min-h-11 min-w-11 flex-none';
</script>

{#if now}
	<div class={block}>
		<div>
			<span class={phone.fieldLabel} data-testid="access-state">{access.tailscale ? 'On, through Tailscale' : access.on ? 'On, for this Mac only' : 'Off'}</span>
			<span class={phone.fieldHelp}>
				{#if !access.on}No browser can use Anvil. {now.passwordSet ? '' : 'Set a password below to turn it on.'}
				{:else}{now.browsers === 1 ? '1 browser is' : `${now.browsers} browsers are`} signed in. A browser stays signed in until you sign it out, change the password, or don't use it for 30 days.{/if}
			</span>
		</div>
		{#if access.on}<button type="button" class={phone.btn('danger')} disabled={access.busy} onclick={press(access.turnOff)}>Turn off</button>
		{:else}<button type="button" class={phone.btn('primary')} disabled={access.busy || !(access.password || now.passwordSet)} onclick={press(access.turnOn)}>Turn on</button>{/if}
	</div>
	{#if !access.tailscale || access.step || access.problem}
		<div class={block} role="group" aria-label="Tailscale" data-testid="access-tailscale">
			<span class={phone.fieldLabel}>Your other devices, through Tailscale</span>
			{#if access.step}
				<span role="status" class={phone.fieldHelp}>{access.step}</span>
				{#if now.step !== TailscaleStep.REMOVING}<button type="button" class={phone.btn()} disabled={access.busy} onclick={press(access.dropTailscale)}>Stop</button>{/if}
			{:else if access.offer}
				<span class={phone.fieldHelp}>Anvil will add these two addresses to Tailscale on this Mac, and nothing else:</span>
				<dl class="grid gap-2 text-[13px]">
					<div><dt class="text-muted-foreground">Anvil</dt><dd class="font-mono [overflow-wrap:anywhere]">{access.offer.anvil}</dd></div>
					<div><dt class="text-muted-foreground">VS Code previews</dt><dd class="font-mono [overflow-wrap:anywhere]">{access.offer.previews}</dd></div>
				</dl>
				<span class={phone.fieldHelp}>
					Only devices on your Tailscale network reach them, and they need the password.
					Browsers then use the first address only, and every browser signs in again.
					As with any Tailscale HTTPS address, this Mac's name is listed in the public certificate log. That lets nobody in.
				</span>
				<div class={phone.btns}>
					<button type="button" class={phone.btn()} disabled={access.busy} onclick={() => (access.offer = undefined)}>Cancel</button>
					<button type="button" class={phone.btn('primary')} disabled={access.busy} onclick={press(access.agree)}>Add to Tailscale</button>
				</div>
			{:else if access.problem}
				<span role="alert" class={phone.fieldError}>{access.problem}</span>
				{#if !access.tailscale}
					<div class={phone.btns}>
						<button type="button" class={phone.btn()} disabled={access.busy} onclick={press(access.dropTailscale)}>Cancel</button>
						<button type="button" class={phone.btn()} disabled={access.busy} onclick={press(access.lookAtTailscale)}>Retry</button>
					</div>
				{/if}
			{:else}
				<span class={phone.fieldHelp}>Anvil gets an HTTPS address that only devices on your Tailscale network reach. You see what is added first.</span>
				<button type="button" class={phone.btn()} disabled={access.busy || !(access.password || now.passwordSet)} onclick={press(access.lookAtTailscale)}>Set up</button>
			{/if}
		</div>
	{/if}
	{#if access.on}
		<div class="{phone.field()} justify-between">
			<span class="min-w-0">
				<span class={phone.fieldLabel}>Address</span>
				<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- a whole address, opened in a browser -->
				<a class="inline-flex min-h-11 items-center font-mono text-[13px] underline [overflow-wrap:anywhere]" href={now.address} target="_blank" rel="noreferrer" data-testid="access-address">{now.address}</a>
			</span>
			<CopyButton class={copy} label="Copy the address" text={() => now.address} />
		</div>
	{/if}
	<form
		onsubmit={press(() => access.setPassword())}
	>
		<input type="text" name="username" value="anvil" autocomplete="username" hidden />
		{#if !access.inApp}<PhoneTextField id="access-current" type="password" autocomplete="current-password" label="Current password" bind:value={access.current} disabled={access.busy} />{/if}
		<PhoneTextField
			id="access-password"
			type="password"
			autocomplete="new-password"
			label="New password"
			help="Whoever knows it can do everything here, terminals included. Anvil keeps only a hash of it."
			bind:value={access.password}
			disabled={access.busy}
		/>
		<div class={block}>
			{#if access.shown}
				<div class="flex items-center gap-3">
					<span class="min-w-0 flex-1">
						<span class={phone.fieldHelp}>Copy it now: Anvil won't show it again.</span>
						<code class="font-mono text-[15px] [overflow-wrap:anywhere]" data-testid="generated-password">{access.shown}</code>
					</span>
					<CopyButton class={copy} label="Copy the password" text={() => access.shown} />
				</div>
			{/if}
			<div class={phone.btns}>
				<button type="button" class={phone.btn()} disabled={access.busy} onclick={access.generate}>Generate</button>
				<button type="submit" class={phone.btn()} disabled={access.busy || !access.password}>{now.passwordSet ? 'Change password' : 'Set password'}</button>
			</div>
		</div>
	</form>
	{#if access.on}
		<div class={block}>
			{#if !access.inApp}<button type="button" class={phone.btn()} disabled={access.busy} onclick={press(access.signOut)}>Sign out</button>{/if}
			<button type="button" class={phone.btn()} disabled={access.busy} onclick={press(access.signOutEverywhere)}>Sign out everywhere</button>
		</div>
	{/if}
	<PhoneTextField
		literal
		id="access-name"
		label="This Anvil's name"
		help="On the password page, beside Anvil's own name and in every browser tab. Empty: this Mac's name."
		bind:value={access.name}
		disabled={access.busy}
		onchange={access.saveName}
	/>
{/if}
{#if access.error}<p role="alert" class="px-4 py-3 {phone.fieldError}">{access.error}</p>{/if}
{#if access.said}<p role="status" class="px-4 py-3 {phone.fieldHelp}">{access.said}</p>{/if}
