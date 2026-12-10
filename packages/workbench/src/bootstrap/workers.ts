// Ported from Chase's packages/workbench/src/bootstrap/workers.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
// Cut to the workers of the services Anvil's workbench loads.
import extensionHostWorkerUrl from '@codingame/monaco-vscode-api/workers/extensionHost.worker?worker&url';
import EditorWorker from '@codingame/monaco-vscode-editor-api/esm/vs/editor/editor.worker?worker';
import TextMateWorker from '@codingame/monaco-vscode-textmate-service-override/worker?worker';
import LocalFileSearchWorker from '@codingame/monaco-vscode-search-service-override/worker?worker';
import OutputLinkDetectionWorker from '@codingame/monaco-vscode-output-service-override/worker?worker';

const moduleWorkers: Record<string, new () => Worker> = {
	editorWorkerService: EditorWorker,
	TextMateWorker,
	LocalFileSearchWorker,
	OutputLinkDetectionWorker
};

/** Installs `MonacoEnvironment` so monaco finds its Vite-bundled workers by label. */
export function setupWorkers(): void {
	self.MonacoEnvironment = {
		getWorker(_moduleId: string, label: string) {
			const Ctor = moduleWorkers[label];
			return Ctor ? new Ctor() : undefined;
		},
		getWorkerUrl(_moduleId: string, label: string) {
			return label === 'extensionHostWorkerMain' ? extensionHostWorkerUrl : undefined;
		},
		getWorkerOptions(_moduleId: string, label: string) {
			return label === 'extensionHostWorkerMain' ? { type: 'module' } : undefined;
		}
	};
}

