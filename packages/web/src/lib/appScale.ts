// The app's text and layout scale (Settings › Appearance), 100% being the design's own size. It is the window's native
// zoom, so the editor, the terminals and pointer positions scale with everything else. Kept per machine, in localStorage.
// Only in the app: a browser tab has its browser's zoom.
import { getCurrentWebview } from '@tauri-apps/api/webview';

const KEY = 'anvil.scale';
export const SCALES = [80, 90, 100, 110, 125, 150, 175, 200];

/** A stored scale: one of SCALES, else 100. */
export function parseScale(stored: string | null | undefined): number {
	const n = Number(stored);
	return SCALES.includes(n) ? n : 100;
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
