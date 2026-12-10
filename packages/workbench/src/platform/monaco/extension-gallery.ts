// Ported from Chase's packages/workbench/src/platform/monaco/extension-gallery.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
import type { IEditorOverrideServices } from '@codingame/monaco-vscode-api';
import { ExtensionGalleryResourceType } from '@codingame/monaco-vscode-api/vscode/vs/platform/extensionManagement/common/extensionGalleryManifest';

/** Drops `ExtensionLatestVersionUri` so update checks use batch queries; Open VSX 404s per-extension. */
export async function getExtensionGalleryServiceOverride(): Promise<IEditorOverrideServices> {
	const { default: getServiceOverride } = await import('@codingame/monaco-vscode-extension-gallery-service-override');
	return getServiceOverride({
		webOnly: false,
		transformExtensionGalleryManifest: (manifest) => {
			if (!manifest) return null;
			return {
				...manifest,
				resources: manifest.resources.filter(
					(resource) => resource.type !== String(ExtensionGalleryResourceType.ExtensionLatestVersionUri)
				)
			};
		}
	});
}
