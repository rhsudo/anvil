// The design system's own server: `just design` runs it on 127.0.0.1:5174, apart from Anvil (127.0.0.1:7878) and its
// Vite dev server (5173). Nothing here talks to the app's API; the stories are sample data.
import tailwindcss from '@tailwindcss/vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vite';

export default defineConfig({
	plugins: [tailwindcss(), svelte()],
	// Two pages: the storybook, and the phone's prototype it shows in a frame.
	build: { rolldownOptions: { input: ['index.html', 'mobile-prototype/index.html'] } },
	server: {
		host: '127.0.0.1',
		port: 5174,
		strictPort: true
	},
	preview: {
		host: '127.0.0.1',
		port: 5174,
		strictPort: true
	}
});
