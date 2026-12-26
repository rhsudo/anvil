type Device = { matchMedia: (query: string) => { matches: boolean }; screen: { width: number; height: number } };

/**
 * Whether this is a phone: a small screen used by touch. The screen, not the window: a small window on a computer is no
 * phone, nor is a tablet. The app never is.
 */
export function isPhone(device: Device = window): boolean {
	return !('__TAURI_INTERNALS__' in device) && device.matchMedia('(pointer: coarse)').matches && Math.min(device.screen.width, device.screen.height) < 600;
}
