// What a browser runs when a notification arrives, with Anvil open or not. Settings › Notifications registers it, once they
// are turned on. It only shows notifications: it keeps no page and answers no request (no `fetch` handler), so an old
// version of Anvil never shows.
import type { Opens } from '#lib/notifications.ts';

const worker = self as unknown as ServiceWorkerGlobalScope;

/** What Anvil sends (`post`, crates/server/src/push.rs). `url`: a path of Anvil's own. */
interface Told {
	title: string;
	body: string;
	url: string;
	waiting: number;
}

// Nothing here depends on the version before.
worker.addEventListener('install', () => void worker.skipWaiting());

worker.addEventListener('push', (event) => {
	const { title, body, url, waiting } = event.data!.json() as Told;
	event.waitUntil(
		Promise.all([
			worker.registration.showNotification(title, { body, data: url }),
			// The count on the icon, where the browser has one; without it the notification still shows.
			worker.navigator.setAppBadge?.(waiting).catch(() => {})
		])
	);
});

worker.addEventListener('notificationclick', (event) => {
	event.notification.close();
	event.waitUntil(open(event.notification.data as string));
});

/** Anvil's page goes there by itself, so nothing typed is lost; with none open, a new one. */
async function open(url: string) {
	const pages = await worker.clients.matchAll({ type: 'window', includeUncontrolled: true });
	// Not VS Code's frame.
	const page = pages.find((p) => p.frameType !== 'nested');
	if (!page) return worker.clients.openWindow(url);
	page.postMessage({ open: url } satisfies Opens);
	return page.focus();
}
