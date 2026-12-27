// A browser whose sign-in ended (signed out, the password changed, access turned off) goes to the password page, and
// comes back to where it was. The app's own window has no sign-in and never comes here.

/** On every refusal of the check's own (crates/server/src/access/http.rs); a forge's 401 comes without it. */
const SIGN_IN_FIRST = 'x-anvil-sign-in';

/** What the workbench's frame tells the page around it (WorkbenchPane). */
export const SIGNED_OUT = 'signed-out';

// What the reader was typing is kept for this tab while it is on the password page, then taken back. Only what a part of
// the app registers here (the Inbox's and the proposals' drafts); never a password.
const KEPT = 'anvil.typed.';
const typed: Record<string, () => unknown> = {};

/** Keeps what `now` returns when the page goes to the password page. */
export const keepTyped = (name: string, now: () => unknown) => void (typed[name] = now);

/** What was kept under `name`, once. */
export function takeTyped<T>(name: string, storage = globalThis.sessionStorage): T | undefined {
	const kept = storage?.getItem(KEPT + name);
	storage?.removeItem(KEPT + name);
	return kept ? (JSON.parse(kept) as T) : undefined;
}

type Page = Pick<Window, 'top' | 'parent' | 'postMessage' | 'sessionStorage'> & { location: Pick<Location, 'pathname' | 'search' | 'origin' | 'assign' | 'ancestorOrigins'> };

/** Leaves `page` for the password page: once, however many of its calls are refused together. */
export function leaver(page: Page): () => void {
	let left = false;
	return () => {
		if (left) return;
		left = true;
		const { pathname, search, origin, ancestorOrigins } = page.location;
		// A frame can't show the password page: the page around it goes. Firefox has no `ancestorOrigins`; there it is a tab.
		if (page.top !== page) return page.parent.postMessage({ type: SIGNED_OUT }, ancestorOrigins?.[0] ?? origin);
		for (const [name, now] of Object.entries(typed)) {
			// A full storage loses the text, never the way to the password page.
			try {
				page.sessionStorage.setItem(KEPT + name, JSON.stringify(now()));
			} catch (e) {
				console.error(`keeping what was typed (${name})`, e);
			}
		}
		page.location.assign(`/sign-in?to=${encodeURIComponent(pathname + search)}`);
	};
}

let leave: (() => void) | undefined;
export const toSignIn = () => (leave ??= leaver(window))();

/** `call`, which also runs `leave` when Anvil answers that this browser isn't signed in. */
export function watchSignIn(call: typeof fetch, leave: () => void): typeof fetch {
	return async (input, init) => {
		const response = await call(input, init);
		if (response.headers.has(SIGN_IN_FIRST)) leave();
		return response;
	};
}
