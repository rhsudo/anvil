<!--
	The Workbench sub-tab (goal port-chase, fact 2): VS Code's workbench on this tab's folder, in its own page (an iframe
	at /workbench), since monaco-vscode-api's services start once per page and Anvil's own editors use Monaco too. In the
	app that page is on Anvil's loopback HTTP server (`http_origin`), since VS Code needs an `http` origin.
	Until the iframe says it is ready, a skeleton of the workbench's layout and a status line stand in; a failed start
	shows its error and a Retry.
-->
<script lang="ts">
	import { Skeleton, Spinner, btn } from '@anvil/design-system';
	import { resolve } from '$app/paths';
	import { invoke } from '@tauri-apps/api/core';
	import { untrack } from 'svelte';
	import { inTauri } from '#lib/ipc.ts';
	import OpenOnComputer from '#lib/OpenOnComputer.svelte';
	import { isPhone } from '#lib/phone.ts';
	import { SIGNED_OUT, toSignIn } from '#lib/signIn.ts';

	let { folder }: { folder: string } = $props();

	const phone = isPhone();

	/** Bumped by Retry: a new iframe, so a new start. */
	let attempt = $state(0);
	let ready = $state(false);
	let error = $state('');
	/** Where it failed (a stack's first lines), for a report. */
	let detail = $state('');
	let frame = $state<HTMLIFrameElement>();

	/** Where the workbench page is served: this page's origin in a tab, the app's loopback server in the app. */
	let base = $state(inTauri() || phone ? '' : location.origin);
	if (inTauri()) {
		invoke<string>('http_origin').then(
			(origin) => (base = origin),
			(e: unknown) => (error = String(e))
		);
	}
	const src = $derived(base && `${base}${resolve('/workbench')}?${new URLSearchParams({ path: folder })}`);
	/** The page the iframe has: `src` once the folder before it has saved its state (its open editors). */
	let shown = $state(untrack(() => src));
	/** Where a frame loads `page` from: in the app with a new ticket, which works once and signs the frame in
	 * (crates/server/src/access.rs). */
	function address(page: string): string | Promise<string> {
		if (!page || !inTauri()) return page;
		return invoke<string>('workbench_ticket').then(
			(ticket) => `${page}&${new URLSearchParams({ ticket })}`,
			(e: unknown) => ((error = String(e)), '')
		);
	}
	/** Answers the workbench's `saved`. */
	let onSaved: (() => void) | undefined;

	$effect(() => {
		const next = src;
		if (next === untrack(() => shown)) return;
		const live = untrack(() => ready) && frame?.contentWindow;
		if (!live) {
			shown = next;
			return;
		}
		// Ask the workbench to save, then swap; a workbench that never answers is not waited on for long.
		const swap = () => {
			clearTimeout(late);
			onSaved = undefined;
			if (src === next) shown = next;
		};
		const late = setTimeout(swap, 2000);
		onSaved = swap;
		live.postMessage({ type: 'save' }, base);
	});

	$effect(() => {
		// A new folder or a retry starts over.
		void [src, attempt];
		ready = false;
		error = '';
		detail = '';
		// A page that never loads says nothing: give up after a generous wait (a first start of the server is slow).
		const stall = setTimeout(() => {
			if (!ready && !error) error = 'the workbench page did not answer within 2 minutes';
		}, 120_000);
		return () => clearTimeout(stall);
	});

	function heard(event: MessageEvent<{ type?: string; message?: string; detail?: string }>) {
		// Only our own iframe: any other window could post.
		if (event.origin !== base || !frame || event.source !== frame.contentWindow) return;
		if (event.data.type === 'ready') ready = true;
		else if (event.data.type === 'saved') onSaved?.();
		else if (event.data.type === SIGNED_OUT) {
			// The app has no password page: Retry gives the frame a new ticket.
			if (inTauri()) [ready, error] = [false, 'its sign-in ended'];
			else toSignIn();
		}
		else if (event.data.type === 'error') {
			error = event.data.message || 'no reason given';
			detail = event.data.detail ?? '';
		}
	}
</script>

<svelte:window onmessage={heard} />

{#if phone}
	<OpenOnComputer />
{:else}
	<div class="relative flex min-h-0 flex-1 flex-col" data-testid="workbench" data-folder={folder}>
		{#key `${shown}#${attempt}`}
			{#await address(shown) then url}
				<iframe bind:this={frame} src={url || undefined} title="Workbench" class="min-h-0 w-full flex-1 border-0 {ready ? '' : 'invisible'}"></iframe>
			{/await}
		{/key}
		{#if !ready}
			<!-- The workbench's own layout while it starts: the activity bar on top, the explorer, the editor, the status bar. -->
			<div class="absolute inset-0 grid grid-cols-[240px_1px_minmax(0,1fr)] grid-rows-[35px_minmax(0,1fr)_22px] bg-background" data-testid="workbench-skeleton">
				<div class="col-span-3 flex items-center gap-3 border-b border-[var(--ds-line)] px-3">
					{#each { length: 5 }, i (i)}<Skeleton class="w-5" />{/each}
				</div>
				<div class="flex flex-col gap-3 p-3"><Skeleton lines={6} /></div>
				<div class="bg-border"></div>
				<div class="flex flex-col gap-4 p-6">
					{#if error}
						<div role="alert" class="flex flex-col items-start gap-2 rounded-md border border-[var(--ds-danger)] p-3 text-[var(--ds-danger)]">
							<p class="m-0">The workbench did not start: {error}</p>
							{#if detail}<pre class="m-0 max-w-full overflow-auto text-[11px] whitespace-pre-wrap" data-testid="workbench-error-detail">{detail}</pre>{/if}
							<button type="button" class={btn('ghost')} onclick={() => attempt++}>Retry</button>
						</div>
					{:else}
						<p class="m-0 flex items-center gap-2 text-muted-foreground" role="status"><Spinner label="Starting the workbench" />Starting the workbench…</p>
						<Skeleton lines={8} />
					{/if}
				</div>
				<div class="col-span-3 border-t border-[var(--ds-line)]"></div>
			</div>
		{/if}
	</div>
{/if}
