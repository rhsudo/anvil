// Settings › Notifications: whether this browser gets them, and of what. They are on when Anvil has this browser's address
// and the browser still takes messages there; the server says the first, the browser the second.
import { ConnectError } from '@connectrpc/connect';
import { push } from '#lib/api.ts';
import type { Push } from '../../client/anvil/v1/push_pb.ts';

export type Kind = 'waits' | 'checks' | 'goals';
export const KINDS: { kind: Kind; label: string; help: string }[] = [
	{ kind: 'waits', label: 'Something waits for you', help: 'A question, a card to decide, a step to check, a pull request to merge or its failed checks.' },
	{ kind: 'checks', label: 'Checks failed on main', help: 'In any of your repositories.' },
	{ kind: 'goals', label: 'A goal finished', help: 'Its last pull request is merged.' }
];

const able = () => 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
/** Safari on an iPhone, outside the home screen: it alone has `standalone`, and it takes no messages there. */
const inSafari = () => (navigator as { standalone?: boolean }).standalone === false;
const address = async () => (await navigator.serviceWorker.getRegistration())?.pushManager.getSubscription();

export class Notifications {
	#now = $state.raw<Push>();
	/** The browser takes messages. */
	#here = $state(false);
	#denied = $state(false);
	readonly loaded = $derived(!!this.#now);
	readonly switches = $derived(this.#here ? this.#now?.switches : undefined);
	/** Why this browser can't have them. */
	readonly cannot = $derived(
		able()
			? this.#denied
				? "This browser refuses Anvil's notifications. Allow them in its settings for this address, then come back here."
				: ''
			: inSafari()
				? 'Add Anvil to your home screen first: tap Share, then Add to Home Screen. Open Anvil from there, sign in, and turn notifications on here.'
				: "This browser can't show notifications from Anvil."
	);
	busy = $state(false);
	error = $state('');
	said = $state('');

	/** Read as the section opens. */
	async watch(signal: AbortSignal) {
		signal.addEventListener('abort', () => (this.error = this.said = ''));
		if (!able()) return;
		await this.#run('', async () => {
			this.#look();
			this.#here = !this.#denied && !!(await address());
			this.#now = (await push.getPush({})).push;
		});
	}

	#look() {
		this.#denied = Notification.permission === 'denied';
	}

	/** Says `done` once the action is, unless that answers `false`: it did nothing, and the page says why. */
	async #run(done: string, action: () => Promise<unknown>) {
		this.busy = true;
		this.error = this.said = '';
		try {
			if ((await action()) !== false) this.said = done;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		} finally {
			this.busy = false;
		}
	}

	turnOn = () => {
		// Asked before anything else: a browser shows its question only as the answer to a tap.
		const asked = Notification.requestPermission();
		return this.#run('Notifications are on in this browser.', async () => {
			const allowed = (await asked) === 'granted';
			this.#look();
			if (this.#denied) return false;
			if (!allowed) throw new Error('The browser was not allowed to show notifications. Turn them on again to be asked once more.');
			// No module: Chromium asks for a module's file without the sign-in's cookie. The build makes it one file.
			await navigator.serviceWorker.register('/service-worker.js');
			const { pushManager } = await navigator.serviceWorker.ready;
			// An older address may be signed for another Anvil's key, or no longer work.
			await (await pushManager.getSubscription())?.unsubscribe();
			const made = await pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: this.#now!.key as Uint8Array<ArrayBuffer> });
			const key = (name: PushEncryptionKeyName) => new Uint8Array(made.getKey(name)!);
			try {
				const all = { waits: true, checks: true, goals: true };
				this.#now = (await push.turnOnPush({ endpoint: made.endpoint, p256dh: key('p256dh'), auth: key('auth'), switches: all })).push;
				this.#here = true;
			} catch (e) {
				await made.unsubscribe();
				throw e;
			}
		});
	};

	turnOff = () =>
		this.#run('Notifications are off in this browser.', async () => {
			this.#now = (await push.turnOffPush({})).push;
			await (await address())?.unsubscribe();
			this.#here = false;
		});

	set = (kind: Kind, on: boolean) =>
		this.#run('Saved', async () => {
			const before = this.#now!;
			this.#now = { ...before, switches: { ...before.switches!, [kind]: on } };
			try {
				this.#now = (await push.setPushSwitches({ switches: this.#now.switches })).push;
			} catch (e) {
				this.#now = before;
				throw e;
			}
		});

	test = () =>
		this.#run('Sent. It shows in a moment.', async () => {
			try {
				await push.testPush({});
			} catch (e) {
				// It may have turned them off: an address the browser gave up.
				this.#now = (await push.getPush({})).push;
				throw e;
			}
		});
}
