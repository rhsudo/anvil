// Ported from Chase's packages/workbench/src/platform/monaco/index.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
// Cut to the services of the explorer, editor, search, source control, settings, terminal, tasks, debugger, tests and comment
// threads; Chase's Tauri file systems, dialogs, clipboard, request and terminal backends are gone: files, search, git
// and the terminal run in the server, and the rest uses the browser's.
import type { IEditorOverrideServices } from '@codingame/monaco-vscode-api';
import { constObservable } from '@codingame/monaco-vscode-api/vscode/vs/base/common/observableInternal/observables/constObservable';
import { IAgentHostEnablementService } from '@codingame/monaco-vscode-api/vscode/vs/platform/agentHost/common/agentHostEnablementService.service';
import { getMcpServiceOverride } from './mcp.ts';
import { getExtensionGalleryServiceOverride } from './extension-gallery.ts';
import { getSignServiceOverride } from './sign.ts';
import { getEditTelemetryServiceOverride } from './edit-telemetry.ts';
import { getWebviewServiceOverride } from './webview.ts';

export async function initUserConfiguration(configurationJson: string): Promise<void> {
	const { initUserConfiguration: init } = await import('@codingame/monaco-vscode-configuration-service-override');
	await init(configurationJson);
}

/** VS Code's agent host starts GitHub Copilot's own program, which reads and writes `~/.copilot`: always off, whatever
 * the settings say. */
const AGENT_HOST_OFF: IAgentHostEnablementService = {
	_serviceBrand: undefined,
	enabled: constObservable(false),
	managedSandboxEnforced: constObservable(false),
	managedSandboxAllowsBypass: constObservable(false)
};

/** Merges the service overrides; literal imports keep each one code-split by Vite. */
/** `webviewOrigin`: where webviews load their host files (Anvil's webview host). `ai`: with VS Code's chat. */
export async function buildServiceOverrides(webviewOrigin: string, ai: boolean): Promise<IEditorOverrideServices> {
	const overrides = await Promise.all([
		import('@codingame/monaco-vscode-log-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-extensions-service-override').then((m) =>
			m.default({ enableWorkerExtensionHost: true })
		),
		getExtensionGalleryServiceOverride(),
		import('@codingame/monaco-vscode-model-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-notifications-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-dialogs-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-configuration-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-keybindings-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-textmate-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-theme-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-languages-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-multi-diff-editor-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-timeline-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-outline-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-relauncher-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-user-data-profile-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-preferences-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-view-banner-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-view-status-bar-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-view-title-bar-service-override').then((m) => m.default()),
		getWebviewServiceOverride(webviewOrigin),
		import('@codingame/monaco-vscode-snippets-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-output-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-terminal-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-task-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-debug-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-comments-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-testing-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-search-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-markers-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-accessibility-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-storage-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-remote-agent-service-override').then((m) =>
			m.default({ scanRemoteExtensions: true })
		),
		import('@codingame/monaco-vscode-lifecycle-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-environment-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-workspace-trust-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-working-copy-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-scm-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-quickaccess-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-explorer-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-secret-storage-service-override').then((m) => m.default()),
		import('@codingame/monaco-vscode-workbench-service-override').then((m) => m.default()),
		...(ai
			? [
					import('@codingame/monaco-vscode-chat-service-override').then((m) => m.default()),
					getMcpServiceOverride(),
					// Chat asks for the notebook services, whose stand-ins throw.
					import('@codingame/monaco-vscode-notebook-service-override').then((m) => m.default())
				]
			: [])
	]);
	return Object.assign(
		{},
		...overrides,
		{ [IAgentHostEnablementService.toString()]: AGENT_HOST_OFF },
		// No connection token: Anvil's relay does the checks (crates/server/src/workbench.rs).
		getSignServiceOverride(undefined),
		getEditTelemetryServiceOverride()
	) as IEditorOverrideServices;
}
