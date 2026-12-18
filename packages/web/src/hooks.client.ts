// The Workbench sub-tab's iframe (/workbench) is the app's own page, but the app's IPC may be injected into the top
// window only: borrow the parent's, before anything (`api.ts`, `ipc.ts`) asks whether it runs in Tauri.
if (window !== window.parent && !('__TAURI_INTERNALS__' in window)) {
	try {
		const parent = window.parent as unknown as { __TAURI_INTERNALS__?: unknown };
		if (parent.__TAURI_INTERNALS__) Object.assign(window, { __TAURI_INTERNALS__: parent.__TAURI_INTERNALS__ });
	} catch {
		// A parent of another origin: not the app.
	}
}
