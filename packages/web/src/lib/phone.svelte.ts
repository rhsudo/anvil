import { createSubscriber } from 'svelte/reactivity';
import { PHONE_WINDOW, isPhoneWindow } from './phone.ts';

const resized = createSubscriber((update) => {
	const query = window.matchMedia(PHONE_WINDOW);
	query.addEventListener('change', update);
	return () => query.removeEventListener('change', update);
});

/** `isPhoneWindow`, followed as the window changes. */
export function phoneWindow(): boolean {
	resized();
	return isPhoneWindow();
}
