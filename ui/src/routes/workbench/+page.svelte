<!--
	VS Code's workbench on one folder (?path), alone in its page: the Workbench sub-tab (WorkbenchPane) shows it in an
	iframe and hears `ready` or `error` from it. Its server is reached over the app's IPC, or Anvil's HTTP relay with the
	token from StartWorkbench.
-->
<script lang="ts">
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { ConnectError } from '@connectrpc/connect';
	import { workbench } from '#lib/api.ts';
	import { inTauri, IpcSocket } from '#lib/ipc.ts';

	let host: HTMLDivElement;

	/** The app menu's items (app/src-tauri/src/main.rs) and the workbench commands they mean here. */
	const MENU: Record<string, string> = { 'close-tab': 'workbench.action.closeActiveEditor', settings: 'workbench.action.openSettings' };

	const tell = (message: { type: 'ready' } | { type: 'error'; message: string; detail?: string }) => parent.postMessage(message, location.origin);

	/** What failed, said plainly: errors can come from another frame (no `instanceof`), or carry no message at all. */
	function describe(e: unknown): { message: string; detail?: string } {
		// Its message, or its code when it has none; and what caused it: a failed call can say nothing more.
		if (e instanceof ConnectError) return { message: e.rawMessage || e.message, detail: e.cause instanceof Error ? (e.cause.stack ?? e.cause.message) : e.cause ? JSON.stringify(e.cause) : undefined };
		if (e && typeof e === 'object') {
			const { name, message, stack } = e as { name?: string; message?: string; stack?: string };
			const said = [name, message].filter(Boolean).join(': ');
			return { message: said || Object.prototype.toString.call(e), detail: stack?.split('\n').slice(0, 6).join('\n') };
		}
		return { message: String(e) };
	}

	onMount(() => {
		const folder = page.url.searchParams.get('path') ?? '';
		void (async () => {
			try {
				if (!folder) throw new Error('No folder to open');
				// Starts the server (or says why it can't) and gives the browser's relay its token.
				const { token } = await workbench.startWorkbench({});
				const { runWorkbenchCommand, saveWorkbenchState, startWorkbench } = await import('@anvil/workbench');
				// The pane asks before it moves to another folder, so this folder's open editors come back.
				addEventListener('message', (event: MessageEvent<{ type?: string; id?: string } | null>) => {
					if (event.source !== parent || event.origin !== location.origin) return;
					if (event.data?.type === 'save') {
						void saveWorkbenchState()
							.catch((e) => console.error('Anvil: the workbench did not save its state', e))
							.finally(() => parent.postMessage({ type: 'saved' }, location.origin));
					} else if (event.data?.type === 'menu' && event.data.id && MENU[event.data.id]) {
						// The app's menu keys (⌘W, ⌘,), pressed while the workbench has focus: its own commands for them.
						void runWorkbenchCommand(MENU[event.data.id]);
					}
				});
				await startWorkbench(host, {
					folder,
					relay: { token, ipc: inTauri() ? (query) => new IpcSocket(query, undefined, undefined, 'workbench') : undefined }
				});
				tell({ type: 'ready' });
			} catch (e) {
				console.error('Anvil: the workbench did not start', e);
				tell({ type: 'error', ...describe(e) });
			}
		})();
	});
</script>

<svelte:head><title>Workbench · Anvil</title></svelte:head>

<div bind:this={host} class="h-dvh w-full"></div>
