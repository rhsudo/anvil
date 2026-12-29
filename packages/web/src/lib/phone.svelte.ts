import { createSubscriber } from 'svelte/reactivity';
import { keepPhoneScale, savedPhoneScale } from './appScale.ts';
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

/** The size of text and controls on this phone, in percent (Settings › Appearance). */
export const phoneScale = $state({ now: savedPhoneScale() });
export function setPhoneScale(percent: number) {
	phoneScale.now = percent;
	keepPhoneScale(percent);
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
	// In the page's own px: its text size (CSS zoom) makes the window's differ.
	const px = (n: number) => `${(n * 100) / phoneScale.now}px`;
	return `height: ${px(seen.height)}; top: ${px(seen.offsetTop)}; --phone-hidden-above: ${px(seen.offsetTop)}; --phone-hidden-below: ${px(below)}`;
}
