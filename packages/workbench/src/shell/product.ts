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
	extensionsGallery: EXTENSIONS_GALLERY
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
