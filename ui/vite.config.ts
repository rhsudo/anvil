import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

const packageRoot = fileURLToPath(new URL('../packages/design-system', import.meta.url));

export default defineConfig({
	resolve: {
		// The design system is a source package in this repo: exact aliases keep its subpaths resolving to files.
		alias: [
			{ find: /^@anvil\/design-system$/, replacement: `${packageRoot}/src/index.ts` },
			{ find: /^@anvil\/design-system\/classes$/, replacement: `${packageRoot}/src/classes.ts` },
			{ find: /^@anvil\/design-system\/theme\.css$/, replacement: `${packageRoot}/src/theme.css` }
		]
	},
	plugins: [
		tailwindcss(),
		sveltekit({
			compilerOptions: {
				// Force runes mode for the project, except for libraries. Can be removed in svelte 6.
				runes: ({ filename }) =>
					filename.split(/[/\\]/).includes('node_modules') ? undefined : true
			},
			adapter: adapter({ fallback: 'index.html' })
		})
	],
	server: {
		proxy: { '/api': 'http://127.0.0.1:7878' }
	}
});
