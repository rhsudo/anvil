import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath } from 'node:url';
import { defineConfig, type Plugin } from 'vite';
import { webviewPatch } from './src/webview/patch.ts';
import { missingServicesLog } from './src/workbench/missing-services.ts';
import { storageFirst } from './src/workbench/storage-first.ts';

const packageRoot = fileURLToPath(new URL('../design-system', import.meta.url));
const workbenchRoot = fileURLToPath(new URL('../workbench', import.meta.url));

// Ported from Chase's app/vite.config.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md): what monaco-vscode-api needs.
/** monaco-vscode-api injects its CSS itself, so its stylesheets load as strings. */
function vscodeCssAsString(): Plugin {
	return {
		name: 'load-vscode-css-as-string',
		enforce: 'pre',
		async resolveId(source, importer, options) {
			const resolved = await this.resolve(source, importer, options);
			if (resolved?.id.match(/node_modules\/(@codingame\/monaco-vscode|vscode|monaco-editor).*\.css$/)) {
				return { ...resolved, id: `${resolved.id}?inline` };
			}
			return undefined;
		}
	};
}

/** monaco-vscode imports `@xterm/addon-ligatures`, whose published bundle pulls in Node's `diagnostics_channel`. */
function xtermLigaturesStub(): Plugin {
	const id = '\0anvil:xterm-addon-ligatures';
	return {
		name: 'xterm-ligatures-stub',
		enforce: 'pre',
		resolveId: (source) => (source === '@xterm/addon-ligatures' ? id : undefined),
		load: (loaded) => (loaded === id ? 'export class LigaturesAddon { activate() {} dispose() {} }\n' : undefined)
	};
}

/** Workers are bundled on their own; Vite's dependency optimizer must leave them alone. */
const workers = [
	'@codingame/monaco-vscode-api/workers/extensionHost.worker',
	'@codingame/monaco-vscode-editor-api/esm/vs/editor/editor.worker',
	'@codingame/monaco-vscode-textmate-service-override/worker',
	'@codingame/monaco-vscode-search-service-override/worker',
	'@codingame/monaco-vscode-output-service-override/worker'
];

export default defineConfig({
	resolve: {
		// The design system is a source package in this repo: exact aliases keep its subpaths resolving to files.
		alias: [
			{ find: /^@anvil\/design-system$/, replacement: `${packageRoot}/src/index.ts` },
			{ find: /^@anvil\/design-system\/classes$/, replacement: `${packageRoot}/src/classes.ts` },
			{ find: /^@anvil\/design-system\/theme\.css$/, replacement: `${packageRoot}/src/theme.css` },
			// The workbench too (VS Code's, in the Workbench sub-tab), and the one Monaco Anvil's editors share with it.
			{ find: /^@anvil\/workbench$/, replacement: `${workbenchRoot}/src/index.ts` },
			{ find: /^@anvil\/workbench\/editor$/, replacement: `${workbenchRoot}/src/editor.ts` }
		]
	},
	worker: { format: 'es' },
	optimizeDeps: {
		exclude: [...workers, ...workers.map((w) => `${w}?worker`), '@codingame/monaco-vscode-api/workers/extensionHost.worker?worker&url']
	},
	plugins: [
		vscodeCssAsString(),
		xtermLigaturesStub(),
		webviewPatch(),
		missingServicesLog(),
		storageFirst(),
		tailwindcss(),
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except for libraries. Can be removed in svelte 6.
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			adapter: adapter({ fallback: 'index.html' }),
			// Settings › Notifications registers it, once the reader turns them on.
			serviceWorker: { register: false }
		})
	],
	server: {
		// Keeps `Host`: Anvil refuses a call whose `Origin` isn't the address it was sent to.
		proxy: {
			'/api': { target: 'http://127.0.0.1:7878', changeOrigin: false },
			'/stream': { target: 'http://127.0.0.1:7878', changeOrigin: false, ws: true },
			// The password page, so a browser here signs in as anywhere.
			'/sign-in': { target: 'http://127.0.0.1:7878', changeOrigin: false }
		}
	}
});
