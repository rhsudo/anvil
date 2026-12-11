// Ported from Chase's packages/workbench/src/platform/monaco/webview.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
// Cut to Anvil's two places: in a browser the host files stay on Anvil's origin; in the app they come from its
// loopback webview host (docs/decisions.md, "Webview host in the app"), as WebKit runs no service worker on `tauri://`.
import type { IEditorOverrideServices } from '@codingame/monaco-vscode-api';
import { registerAssets } from '@codingame/monaco-vscode-api/assets';
import { FileAccess } from '@codingame/monaco-vscode-api/vscode/vs/base/common/network';

const WEBVIEW_PRE = 'vs/workbench/contrib/webview/browser/pre';
const WEBVIEW_PRE_FILES = ['index.html', 'service-worker.js', 'fake.html'] as const;
/** Without it, a webview's frame in a dark theme gets an opaque white page behind light text. */
const WEBVIEW_FRAME_CSS = 'iframe.webview { color-scheme: normal; }';

/** Webviews (Markdown Preview, an extension's page), their host files served from `origin` when given. */
export async function getWebviewServiceOverride(origin: string | undefined): Promise<IEditorOverrideServices> {
	document.head.append(Object.assign(document.createElement('style'), { textContent: WEBVIEW_FRAME_CSS }));
	const viewCommon = await import('@codingame/monaco-vscode-view-common-service-override');
	if (origin) {
		// The same built files, on the webview host's origin; registered after view-common's, so these win.
		registerAssets(
			Object.fromEntries(
				WEBVIEW_PRE_FILES.map((file) => {
					const key = `${WEBVIEW_PRE}/${file}` as const;
					return [key, `${origin}${new URL(FileAccess.asBrowserUri(key).toString(true), location.href).pathname}`];
				})
			)
		);
	}
	return viewCommon.default();
}
