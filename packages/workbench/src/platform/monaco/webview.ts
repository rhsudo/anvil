// Ported from Chase's packages/workbench/src/platform/monaco/webview.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
// Cut to Anvil's: the host files come from Anvil's webview host, another origin than its pages on the same host
// (docs/decisions.md, "Workbench on loopback HTTP").
import type { IEditorOverrideServices } from '@codingame/monaco-vscode-api';
import { registerAssets } from '@codingame/monaco-vscode-api/assets';
import { FileAccess } from '@codingame/monaco-vscode-api/vscode/vs/base/common/network';

const WEBVIEW_PRE = 'vs/workbench/contrib/webview/browser/pre';
const WEBVIEW_PRE_FILES = ['index.html', 'service-worker.js', 'fake.html'] as const;
/** Without it, a webview's frame in a dark theme gets an opaque white page behind light text. */
const WEBVIEW_FRAME_CSS = 'iframe.webview { color-scheme: normal; }';

/** Webviews (Markdown Preview, an extension's page), their host files served from `origin`. */
export async function getWebviewServiceOverride(origin: string): Promise<IEditorOverrideServices> {
	document.head.append(Object.assign(document.createElement('style'), { textContent: WEBVIEW_FRAME_CSS }));
	const viewCommon = await import('@codingame/monaco-vscode-view-common-service-override');
	// The same built files, on the webview host's origin; registered after view-common's, so these win.
	registerAssets(
		Object.fromEntries(
			WEBVIEW_PRE_FILES.map((file) => {
				const key = `${WEBVIEW_PRE}/${file}` as const;
				const built = new URL(FileAccess.asBrowserUri(key).toString(true), location.href).pathname;
				// Under its own name: in WebKit, a webview without scripts waits for a frame whose path ends in `/fake.html`,
				// and the build renames it (packages/web/src/webview/patch.ts adds it under both).
				return [key, `${origin}${file === 'fake.html' ? built.replace(/[^/]*$/, file) : built}`];
			})
		)
	);
	return viewCommon.default();
}
