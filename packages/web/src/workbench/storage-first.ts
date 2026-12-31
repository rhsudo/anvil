// VS Code builds many of its services when the page is idle, and some read its storage as they are built.
// monaco-vscode-api opens the storage beside everything else that starts, so a service built before the browser had
// opened it read nothing, and the workbench did not start (ANVIL-510). This opens the storage first, as VS Code's own
// start does. An upgrade that changes what it relies on fails the build here.
import type { Plugin } from 'vite';

const START = 'async function startup(instantiationService) {\n';
const changed = () => new Error("monaco-vscode-api's lifecycle.js changed: opening VS Code's storage first (packages/web/src/workbench/storage-first.ts) no longer fits it");

/** `lifecycle.js`: the start waits for the storage before it asks for any other service. */
export function patchLifecycle(source: string): string {
	if (!source.includes(START)) throw changed();
	return `import { IStorageService } from './vscode/src/vs/platform/storage/common/storage.service.js';\n${source.replace(START, `${START}    await instantiationService.invokeFunction((accessor) => accessor.get(IStorageService)).initialize();\n`)}`;
}

export function storageFirst(): Plugin {
	let patched = false;
	return {
		name: 'anvil-storage-first',
		transform: {
			filter: { id: /\/@codingame\/monaco-vscode-api\/lifecycle\.js$/ },
			handler(source) {
				patched = true;
				return { code: patchLifecycle(source), map: null };
			}
		},
		generateBundle(options) {
			// SvelteKit builds the server too; the workbench is in the client's.
			if (options.dir?.endsWith('client') && !patched) this.error(changed().message);
		}
	};
}
