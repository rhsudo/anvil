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

const moved = createSubscriber((update) => {
	const seen = window.visualViewport;
	for (const event of ['resize', 'scroll']) seen?.addEventListener(event, update);
	return () => {
		for (const event of ['resize', 'scroll']) seen?.removeEventListener(event, update);
	};
});

/**
 * Where the phone's keyboard leaves the page visible, as a style: opening, it covers the window's end and may move the
 * page, and resizes neither. A sheet lies over the page, so it gets what is hidden above and below as two variables
 * (`sheetDialog`, the design system's). Nothing without a keyboard, or on a page the reader zoomed.
 */
export function aboveKeyboard(): string | undefined {
	moved();
	const seen = window.visualViewport;
	if (!seen || Math.abs(seen.scale - 1) > 0.01 || window.innerHeight - seen.height < 1) return undefined;
	const below = Math.max(0, window.innerHeight - seen.height - seen.offsetTop);
	return `height: ${seen.height}px; top: ${seen.offsetTop}px; --phone-hidden-above: ${seen.offsetTop}px; --phone-hidden-below: ${below}px`;
}
