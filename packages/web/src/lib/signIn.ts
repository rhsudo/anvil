// A browser whose sign-in ended (signed out, the password changed, access turned off) goes to the password page, and
// comes back to where it was. The app's own window has no sign-in and never comes here.

/** On every refusal of the check's own (crates/server/src/access/http.rs); a forge's 401 comes without it. */
const SIGN_IN_FIRST = 'x-anvil-sign-in';

/** What the workbench's frame tells the page around it (WorkbenchPane). */
export const SIGNED_OUT = 'signed-out';

type Page = Pick<Window, 'top' | 'parent' | 'postMessage'> & { location: Pick<Location, 'pathname' | 'search' | 'origin' | 'assign' | 'ancestorOrigins'> };

/** Leaves `page` for the password page: once, however many of its calls are refused together. */
export function leaver(page: Page): () => void {
	let left = false;
	return () => {
		if (left) return;
		left = true;
		const { pathname, search, origin, ancestorOrigins } = page.location;
		// A frame can't show the password page: the page around it goes. Firefox has no `ancestorOrigins`; there it is a tab.
		if (page.top !== page) return page.parent.postMessage({ type: SIGNED_OUT }, ancestorOrigins?.[0] ?? origin);
		// Whatever must outlive the page (what the reader was typing: ANVIL-443) is kept here, before it goes.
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
