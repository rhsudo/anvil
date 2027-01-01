// The plain address is no page: a phone starts on the Inbox, a computer on Settings. A link from when Settings was here
// still opens its section.
import { redirect } from '@sveltejs/kit';
import { inTauri } from '#lib/ipc.ts';
import { isPhoneWindow } from '#lib/phone.ts';
import type { PageLoad } from './$types';

export const load: PageLoad = ({ url }) => {
	// The app opens here: the layout takes it to its last screen.
	if (inTauri() && !url.search) return;
	redirect(307, isPhoneWindow() && !url.searchParams.has('section') ? '/inbox' : `/settings${url.search}`);
};
