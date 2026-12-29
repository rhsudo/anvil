// Notifications in this browser, outside their section in Settings: a tap on one opens its item, and Anvil's icon shows how
// many things wait. The worker that shows them is src/service-worker.ts.

/** The worker's word to a page: the reader tapped a notification. */
export interface Opens {
	/** A path of Anvil's own. */
	open: string;
}

/** Calls `go` with what each tapped notification opens; returns what ends that. */
export function onTapped(go: (path: string) => void) {
	const heard = (e: MessageEvent) => go((e.data as Opens).open);
	// Only over HTTPS and on this Mac does a browser have one.
	navigator.serviceWorker?.addEventListener('message', heard);
	return () => navigator.serviceWorker?.removeEventListener('message', heard);
}

/** The count on Anvil's icon. Shown only where notifications are allowed, so nothing is asked of a browser without them. */
export function setBadge(waiting: number) {
	if (!('setAppBadge' in navigator) || globalThis.Notification?.permission !== 'granted') return;
	navigator.setAppBadge(waiting).catch(() => {});
}
