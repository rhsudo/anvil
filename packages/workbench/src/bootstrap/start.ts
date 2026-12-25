// Ported from Chase's packages/workbench/src/bootstrap/start.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
// Cut to one folder on Anvil's server: no launch paths, recents, start screen, sidecar boot, composer, login, ssh,
// native menu or window; the server is started by Anvil (StartWorkbench) and reached through its relay.
import { Uri } from '@codingame/monaco-vscode-editor-api';
import { setupWorkers } from './workers.ts';
import { buildServiceOverrides, initUserConfiguration } from '../platform/monaco/index.ts';
import { hideUnsupportedCustomEditors } from '../platform/monaco/custom-editors.ts';
import { explainMissingDebugger } from '../platform/monaco/debug.ts';
import { logMissingServices } from '../platform/monaco/missing-services.ts';
import { relaySocketFactory, type Relay } from '../platform/socket.ts';
import { registerUserData, type UserData } from '../platform/user-data.ts';
import { DEFAULT_COLOR_THEME, WORKBENCH_CONFIGURATION_DEFAULTS } from '../shell/layout.ts';
import { productConfiguration, SAFETY_DEFAULTS } from '../shell/product.ts';
import pin from '../../server.json';

/** The name the workspace's `vscode-remote` URIs carry; the relay ignores it. */
const REMOTE_AUTHORITY = 'anvil';

export type WorkbenchOptions = {
	/** The folder to open, as a path on the reader's machine. */
	folder: string;
	/** Whether the folder is the reader's own (`StartWorkbench`). Any other opens in VS Code's Restricted Mode, which runs
	 * no program its files name until the reader trusts it. */
	trusted: boolean;
	relay: Relay;
	/** Where settings, keybindings and snippets are kept: Anvil's disk, so a reload keeps them. */
	userData: UserData;
	/** Where the page loads an extension's files by URL (`?path=` is added): Anvil's `/workbench/resource`. */
	resources: string;
	/** Anvil's webview host (`StartWorkbench`), where webviews load their frame. */
	webviewOrigin: string;
};

/** Starts VS Code's workbench in `container` on `folder`. Once per page: the services cannot start twice. */
export async function startWorkbench(container: HTMLElement, { folder, trusted, relay, userData, resources, webviewOrigin }: WorkbenchOptions): Promise<void> {
	setupWorkers();
	logMissingServices();
	explainMissingDebugger();
	await registerUserData(userData);
	// Written only when there is no settings file yet: after that, the reader's own.
	await initUserConfiguration(
		JSON.stringify({
			'workbench.colorTheme': DEFAULT_COLOR_THEME,
			'workbench.iconTheme': 'vs-seti',
			'workbench.startupEditor': 'none',
			'editor.minimap.enabled': false,
			'files.autoSave': 'afterDelay'
		})
	);
	const [{ initialize }, services] = await Promise.all([
		import('@codingame/monaco-vscode-api'),
		hideUnsupportedCustomEditors().then(() => buildServiceOverrides(webviewOrigin)),
		import('@codingame/monaco-vscode-theme-defaults-default-extension'),
		import('@codingame/monaco-vscode-theme-seti-default-extension'),
		import('@codingame/monaco-vscode-all-language-default-extensions')
	]);
	await initialize(
		services,
		container,
		{
			workspaceProvider: {
				trusted,
				// One folder per tab: Anvil opens another by reloading the page on it.
				open: () => Promise.resolve(false),
				workspace: { folderUri: Uri.from({ scheme: 'vscode-remote', authority: REMOTE_AUTHORITY, path: folder }) }
			},
			productConfiguration: productConfiguration(pin.vscode),
			configurationDefaults: {
				'window.title': '${rootName}${separator}${activeEditorShort}',
				'workbench.sideBar.location': 'left',
				'files.simpleDialog.enable': true,
				'remote.extensionKind': { 'vscode.git-base': ['workspace'], 'vscode.theme-seti': ['ui'] },
				...WORKBENCH_CONFIGURATION_DEFAULTS,
				...SAFETY_DEFAULTS
			},
			// What decides (nothing reads the provider's `trusted`): off, VS Code trusts every folder.
			enableWorkspaceTrust: !trusted,
			remoteAuthority: REMOTE_AUTHORITY,
			webSocketFactory: relaySocketFactory(relay),
			// An extension's file on the server (an icon, a theme) by URL: Anvil serves the extension folders' files.
			resourceUriProvider: (uri) => Uri.parse(`${resources}?path=${encodeURIComponent(uri.path)}`),
			disabledExtensions: ['vscode.github', 'vscode.github-authentication']
		},
		{ userHome: Uri.file(folder) }
	);
}

/** Saves the workbench's state (its open editors, layout) now: the page is about to go, and VS Code's own save on
 * shutdown is not waited for, so another folder's start would otherwise lose it. */
export async function saveWorkbenchState(): Promise<void> {
	const [{ getService, IStorageService }, { WillSaveStateReason }] = await Promise.all([
		import('@codingame/monaco-vscode-api'),
		import('@codingame/monaco-vscode-api/vscode/vs/platform/storage/common/storage')
	]);
	await (await getService(IStorageService)).flush(WillSaveStateReason.SHUTDOWN);
}

/** Runs one of the workbench's commands, as its own keybinding would. */
export async function runWorkbenchCommand(id: string): Promise<void> {
	const { getService, ICommandService } = await import('@codingame/monaco-vscode-api');
	await (await getService(ICommandService)).executeCommand(id);
}
