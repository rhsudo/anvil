// Anvil's own: what keeps extensions the reader's choice (goal port-chase, fact 5). Plain values, no monaco imports, so
// the safety test reads exactly what the workbench starts with.

/** Open VSX only: no Microsoft Marketplace, so no Copilot or other Microsoft-only extensions. */
export const EXTENSIONS_GALLERY = {
	serviceUrl: 'https://open-vsx.org/vscode/gallery',
	resourceUrlTemplate: 'https://open-vsx.org/api/{publisher}/{name}/{version}/file/{path}',
	extensionUrlTemplate: 'https://open-vsx.org/vscode/gallery/{publisher}/{name}/latest',
	controlUrl: '',
	nlsBaseUrl: ''
};

/** The product's own settings for extensions: none preinstalled from the gallery, none recommended, no chat agent. */
const PRODUCT_CONFIGURATION = {
	nameShort: 'Anvil',
	nameLong: 'Anvil',
	applicationName: 'anvil',
	dataFolderName: '.anvil',
	extensionsGallery: EXTENSIONS_GALLERY,
	// monaco-vscode-api's own product names GitHub's Copilot service here, and VS Code merges ours over it: said to be
	// none, so its sign-in, plan and quota parts never start.
	defaultChatAgent: undefined
};

/** What the workbench starts with: the pinned VS Code (the server refuses a client of another commit), then Anvil's
 * product, last, so nothing before it can bring another gallery. */
export function productConfiguration(vscode: { version: string; commit: string }) {
	return { version: vscode.version, commit: vscode.commit, quality: 'stable', ...PRODUCT_CONFIGURATION };
}

/** Default settings: versions stay as installed until the reader updates; nothing is checked or installed behind them. */
export const SAFETY_DEFAULTS = {
	// A string enum (on/off): the Extensions menu compares against "off".
	'extensions.autoUpdate': 'off',
	'extensions.autoCheckUpdates': false
};

/** The name the workspace's `vscode-remote` URIs carry; the relay ignores it. */
export const REMOTE_AUTHORITY = 'anvil';

/** The bundled extension: Microsoft's MIT Copilot, built by scripts/build-copilot.sh. */
export const COPILOT_EXTENSION = 'anvil.copilot-chat';

/** Default settings of VS Code's chat: it answers what the reader asks, on their own models, and nothing more. */
export const CHAT_DEFAULTS = {
	'telemetry.telemetryLevel': 'off',
	// Titles and summaries run on the model the reader picked, not on GitHub's.
	'chat.byokUtilityModelDefault': 'mainAgent',
	// No model runs until the reader asks: no suggestions while typing, no names offered on a rename.
	'github.copilot.enable': { '*': false },
	'github.copilot.nextEditSuggestions.enabled': false,
	'github.copilot.renameSuggestions.triggerAutomatically': false,
	// Copilot's folders VS Code doesn't read by itself; its own stay (promptFileLocations.js).
	'chat.agentFilesLocations': { '~/.agents/agents': true },
	'chat.promptFilesLocations': { '~/.copilot/prompts': true },
	// A folder's hooks, and the reader's Claude Code hooks, are programs: not run by a chat.
	'chat.useHooks': false,
	'chat.useClaudeHooks': false,
	// GitHub's services and Copilot's own program.
	'github.copilot.chat.githubMcpServer.enabled': false,
	'github.copilot.chat.cloudAgent.enabled': false,
	'github.copilot.chat.backgroundAgent.enabled': false,
	'chat.plugins.enabled': false,
	// Its panel opens when the reader opens it.
	'workbench.secondarySideBar.defaultVisibility': 'hidden',
	// No sign-in entries; the status bar's is hidden in start.ts.
	'chat.commandCenter.enabled': false,
	'chat.titleBar.signIn.enabled': false,
	'chat.welcomePage.signIn.enabled': false
};
