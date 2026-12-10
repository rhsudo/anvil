// Ported from Chase's packages/workbench/src/platform/monaco/custom-editors.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
const EDIT_CONTEXT_EDITORS = new Set(['vscode.markdown.editor']);

/** Hides custom editors that need `EditContext`, which some webviews (WebKit, so Tauri on macOS) lack. */
export async function hideUnsupportedCustomEditors(): Promise<void> {
	if ('EditContext' in window) return;
	const { ContributedCustomEditors } = await import(
		'@codingame/monaco-vscode-view-common-service-override/vscode/vs/workbench/contrib/customEditor/common/contributedCustomEditors'
	);
	const proto = ContributedCustomEditors.prototype as unknown as { add: (this: unknown, info: { id: string }) => void };
	const add = proto.add;
	proto.add = function (this: unknown, info) {
		if (EDIT_CONTEXT_EDITORS.has(info.id)) return;
		add.call(this, info);
	};
}
