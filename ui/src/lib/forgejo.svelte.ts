// Whether the Forgejo adapter is set up (a token is stored), as the pages that hint at it see it. From GetAuth, never
// from a snapshot's empty login: a signed-in Forgejo whose sync fails keeps its own error.
import { auth } from './api.ts';

export const forgejo = $state<{ setUp: boolean | undefined }>({ setUp: undefined });

export async function loadForgejo() {
	try {
		forgejo.setUp = (await auth.getAuth({})).status?.hasToken ?? false;
	} catch {
		forgejo.setUp = undefined;
	}
}
