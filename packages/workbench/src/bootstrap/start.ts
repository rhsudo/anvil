// Ported from Chase's packages/workbench/src/bootstrap/start.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
// Cut to one folder on Anvil's server: no launch paths, recents, start screen, sidecar boot, composer, login, ssh,
// native menu or window; the server is started by Anvil (StartWorkbench) and reached through its relay.
import { Uri } from '@codingame/monaco-vscode-editor-api';
import { setupWorkers } from './workers.ts';
import { buildServiceOverrides, initUserConfiguration } from '../platform/monaco/index.ts';
import { hideUnsupportedCustomEditors } from '../platform/monaco/custom-editors.ts';
import { relaySocketFactory, type Relay } from '../platform/socket.ts';
import { DEFAULT_COLOR_THEME, WORKBENCH_CONFIGURATION_DEFAULTS } from '../shell/layout.ts';
import pin from '../../server.json';

/** The server's version and commit: the server refuses a client of another commit. */
const VSCODE_PRODUCT = { version: pin.vscode.version, commit: pin.vscode.commit, quality: 'stable' };

/** The name the workspace's `vscode-remote` URIs carry; the relay ignores it. */
const REMOTE_AUTHORITY = 'anvil';

export type WorkbenchOptions = {
	/** The folder to open, as a path on the reader's machine. */
	folder: string;
	relay: Relay;
};

/** Starts VS Code's workbench in `container` on `folder`. Once per page: the services cannot start twice. */
export async function startWorkbench(container: HTMLElement, { folder, relay }: WorkbenchOptions): Promise<void> {
	setupWorkers();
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
		hideUnsupportedCustomEditors().then(buildServiceOverrides),
		import('@codingame/monaco-vscode-theme-defaults-default-extension'),
		import('@codingame/monaco-vscode-theme-seti-default-extension'),
		import('@codingame/monaco-vscode-all-language-default-extensions')
	]);
	await initialize(
		services,
		container,
		{
			workspaceProvider: {
				trusted: true,
				// One folder per tab: Anvil opens another by reloading the page on it.
				open: () => Promise.resolve(false),
				workspace: { folderUri: Uri.from({ scheme: 'vscode-remote', authority: REMOTE_AUTHORITY, path: folder }) }
			},
			productConfiguration: {
				nameShort: 'Anvil',
				nameLong: 'Anvil',
				applicationName: 'anvil',
				dataFolderName: '.anvil',
				...VSCODE_PRODUCT,
				extensionsGallery: {
					serviceUrl: 'https://open-vsx.org/vscode/gallery',
					resourceUrlTemplate: 'https://open-vsx.org/api/{publisher}/{name}/{version}/file/{path}',
					extensionUrlTemplate: 'https://open-vsx.org/vscode/gallery/{publisher}/{name}/latest',
					controlUrl: '',
					nlsBaseUrl: ''
				}
			},
			configurationDefaults: {
				'window.title': '${rootName}${separator}${activeEditorShort}',
				'workbench.sideBar.location': 'left',
				'files.simpleDialog.enable': true,
				'remote.extensionKind': { 'vscode.git-base': ['workspace'], 'vscode.theme-seti': ['ui'] },
				...WORKBENCH_CONFIGURATION_DEFAULTS
			},
			remoteAuthority: REMOTE_AUTHORITY,
			webSocketFactory: relaySocketFactory(relay),
			// shortcut: remote extension resources (vscode-remote-resource) are not relayed; group 3 adds a
			// resourceUriProvider over the HTTP relay when extensions need them.
			disabledExtensions: ['vscode.github', 'vscode.github-authentication']
		},
		{ userHome: Uri.file(folder) }
	);
}
