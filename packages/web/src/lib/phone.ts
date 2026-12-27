// Two questions, each answered once: is the device a phone (VS Code never loads there), and is the window as small as one
// (it gets the phone's layout).
type Device = { matchMedia: (query: string) => { matches: boolean }; screen: { width: number; height: number } };

/**
 * Whether this is a phone: a small screen used by touch. The screen, not the window: a small window on a computer is no
 * phone, nor is a tablet. The app never is.
 */
export function isPhone(device: Device = window): boolean {
	return !('__TAURI_INTERNALS__' in device) && device.matchMedia('(pointer: coarse)').matches && Math.min(device.screen.width, device.screen.height) < 600;
}

/** Under 640 px wide or 480 px high: a phone either way up, or a very small window on a computer. */
export const PHONE_WINDOW = '(max-width: 639.98px), (max-height: 479.98px)';

/** Whether this window gets the phone's layout. The app's never does: scaled up, it measures as little as a phone's. */
export function isPhoneWindow(device: Pick<Device, 'matchMedia'> = window): boolean {
	return !('__TAURI_INTERNALS__' in device) && device.matchMedia(PHONE_WINDOW).matches;
}
