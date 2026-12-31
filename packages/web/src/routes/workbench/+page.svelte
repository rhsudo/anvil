<!--
	VS Code's workbench on one folder (?path), alone in its page: the Workbench sub-tab (WorkbenchPane) shows it in an
	iframe and hears `ready` or `error` from it. It is always on HTTP, in the app too (Anvil's loopback server), since
	VS Code needs an `http` origin; its server is reached over Anvil's HTTP relay with the token from StartWorkbench.
-->
<script lang="ts">
	import Title from '#lib/Title.svelte';
	import { onMount } from 'svelte';
	import { page } from '$app/state';
	import { Code, ConnectError } from '@connectrpc/connect';
	import type { UserData, UserDataError } from '@anvil/workbench';
	import { settings, workbench } from '#lib/api.ts';
	import { Mode } from '../../client/anvil/v1/settings_pb.ts';
	import OpenOnComputer from '#lib/OpenOnComputer.svelte';
	import { isPhone } from '#lib/phone.ts';

	const phone = isPhone();
	let host = $state<HTMLDivElement>();

	/** The app menu's items (crates/desktop/src/main.rs) and the workbench commands they mean here. */
	const MENU: Record<string, string> = { 'close-tab': 'workbench.action.closeActiveEditor', settings: 'workbench.action.openSettings' };

	/** The pane's origin: this one in a browser tab; the app's window (`tauri://localhost`) in the app. Only those may
	 * frame this page (`frame-ancestors`, crates/server/src/lib.rs). Firefox has no `ancestorOrigins`; there it is a tab. */
	const paneOrigin = location.ancestorOrigins?.[0] ?? location.origin;

	const tell = (message: { type: 'ready' } | { type: 'error'; message: string; detail?: string }) => parent.postMessage(message, paneOrigin);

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

	/** The workbench's settings on Anvil's disk (WorkbenchService's user-data calls), failures in the kinds VS Code
	 * tells apart. */
	function userData(Failure: typeof UserDataError): UserData {
		const fail = (e: unknown): never => {
			const c = ConnectError.from(e);
			throw new Failure(c.rawMessage, c.code === Code.NotFound ? 'missing' : c.code === Code.AlreadyExists ? 'exists' : 'other');
		};
		return {
			stat: (path) =>
				workbench.statUserData({ path }).then((s) => ({ folder: s.folder, size: Number(s.size), modifiedMs: Number(s.modifiedMs) }), fail),
			list: (path) => workbench.listUserData({ path }).then((r) => r.entries.map(({ name, folder }) => ({ name, folder })), fail),
			read: (path) => workbench.readUserData({ path }).then((r) => r.content, fail),
			write: (path, content) => workbench.writeUserData({ path, content }).then(() => undefined, fail),
			makeFolder: (path) => workbench.makeUserDataFolder({ path }).then(() => undefined, fail),
			delete: (path, recursive) => workbench.deleteUserData({ path, recursive }).then(() => undefined, fail),
			rename: (from, to, overwrite) => workbench.renameUserData({ from, to, overwrite }).then(() => undefined, fail)
		};
	}

	onMount(() => {
		if (!host) return;
		const into = host;
		const folder = page.url.searchParams.get('path') ?? '';
		void (async () => {
			try {
				if (!folder) throw new Error('No folder to open');
				// Starts the server (or says why it can't) and gives the browser's relay its token.
				const [{ token, webviewOrigin, trusted, tools }, { settings: kept }] = await Promise.all([workbench.startWorkbench({ folder }), settings.getSettings({})]);
				const { runWorkbenchCommand, saveWorkbenchState, startWorkbench, UserDataError } = await import('@anvil/workbench');
				// The pane asks before it moves to another folder, so this folder's open editors come back.
				addEventListener('message', (event: MessageEvent<{ type?: string; id?: string } | null>) => {
					if (event.source !== parent || event.origin !== paneOrigin) return;
					if (event.data?.type === 'save') {
						void saveWorkbenchState()
							.catch((e) => console.error('Anvil: the workbench did not save its state', e))
							.finally(() => parent.postMessage({ type: 'saved' }, paneOrigin));
					} else if (event.data?.type === 'menu' && event.data.id && MENU[event.data.id]) {
						// The app's menu keys (⌘W, ⌘,), pressed while the workbench has focus: its own commands for them.
						void runWorkbenchCommand(MENU[event.data.id]);
					}
				});
				await startWorkbench(into, {
					folder,
					trusted,
					// Webviews run an extension's content: another origin than Anvil's pages (the same host, so WebKit renders them).
					webviewOrigin,
					// Quiet mode shows no AI: a workbench without it, from its next load.
					ai: kept?.mode !== Mode.QUIET,
					userData: userData(UserDataError),
					vsCodeModels: () =>
						workbench.listVsCodeModels({}).then((r) =>
							r.groups.map(({ name, configurationJson, hasKey, hasHeaders }) => ({ name, configuration: JSON.parse(configurationJson) as Record<string, unknown>, hasKey, hasHeaders }))
						),
					resources: `${location.origin}/workbench/resource`,
					relay: { token },
					tools
				});
				tell({ type: 'ready' });
			} catch (e) {
				console.error('Anvil: the workbench did not start', e);
				tell({ type: 'error', ...describe(e) });
			}
		})();
	});
</script>

<Title page="Workbench" />

{#if phone}<OpenOnComputer />{:else}
	<!-- The class: VS Code 1.145 means a view that says how to add a model to hide the chat's box, but its rule misses it. -->
	<div bind:this={host} class="h-dvh w-full [&_.chat-view-welcome-visible>.chat-controls-container]:hidden!"></div>
{/if}
