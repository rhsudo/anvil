// The app's text and layout scale (Settings › Appearance), 100% being the design's own size. It is the window's native
// zoom, so the editor, the terminals and pointer positions scale with everything else. Kept per machine, in localStorage.
// Only in the app: a browser tab has its browser's zoom.
import { getCurrentWebview } from '@tauri-apps/api/webview';

const KEY = 'anvil.scale';
export const SCALES = [80, 90, 100, 110, 125, 150, 175, 200];

/** A stored scale: one of `steps`, else 100. */
export function parseScale(stored: string | null | undefined, steps = SCALES): number {
	const n = Number(stored);
	return steps.includes(n) ? n : 100;
}

/** The next scale up (1) or down (-1); undefined at the end. */
export const nextScale = (from: number, by: 1 | -1): number | undefined => SCALES[SCALES.indexOf(from) + by];

export const savedScale = () => parseScale(globalThis.localStorage?.getItem(KEY));

/** Scales the window. The title bar's room for the traffic lights, which don't scale, follows `--app-scale`. */
export async function applyScale(percent: number) {
	await getCurrentWebview().setZoom(percent / 100);
	document.documentElement.style.setProperty('--app-scale', String(percent / 100));
}

export async function setScale(percent: number) {
	await applyScale(percent);
	localStorage.setItem(KEY, String(percent));
}

// The phone's own size, in this browser only: a phone's browser has no zoom that stays. It is CSS `zoom` on the page
// (routes/+layout.svelte), so what is measured in the window's px is divided by `--phone-scale`.
const PHONE_KEY = 'anvil.phone.scale';
export const PHONE_SCALES = [90, 100, 110, 125];
export const savedPhoneScale = () => parseScale(globalThis.localStorage?.getItem(PHONE_KEY), PHONE_SCALES);
export const keepPhoneScale = (percent: number) => localStorage.setItem(PHONE_KEY, String(percent));

/** Draws the page at `percent`. Smaller, a field's text stays 16 px on the screen (app.css). */
export function drawPhoneScale(percent: number, { style, dataset } = document.documentElement) {
	style.setProperty('zoom', percent === 100 ? '' : String(percent / 100));
	style.setProperty('--phone-scale', String(percent / 100));
	dataset.phoneScale = percent < 100 ? 'small' : '';
}
