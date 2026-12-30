// Settings › Browser access: the password, whether a browser may sign in, Tailscale, and this Anvil's name. Saved by each
// button. The app's window sets a password outright; a browser gives the current one (the server decides which it is).
import { ConnectError } from '@connectrpc/connect';
import { access } from '#lib/api.ts';
import { accessCall, browserAccess, loadAccess, watchAccess } from '#lib/access.svelte.ts';
import { inTauri } from '#lib/ipc.ts';
import { toSignIn } from '#lib/signIn.ts';
import { AccessState, TailscaleStep, type TailscaleOffer } from '../../client/anvil/v1/access_pb.ts';

const STEPS: Partial<Record<TailscaleStep, string>> = {
	[TailscaleStep.ADDING]: 'Adding Anvil to Tailscale…',
	[TailscaleStep.CONNECTING]: 'Connecting for the first time. Tailscale gets a certificate, which can take 2 minutes…',
	[TailscaleStep.REMOVING]: "Removing Anvil's addresses from Tailscale…"
};

export class BrowserAccess {
	readonly inApp = inTauri();
	readonly now = $derived(browserAccess.now);
	readonly tailscale = $derived(this.now?.state === AccessState.TAILSCALE);
	readonly on = $derived(this.tailscale || this.now?.state === AccessState.THIS_MAC);
	readonly step = $derived(STEPS[this.now?.step ?? TailscaleStep.UNSPECIFIED]);
	/** What Anvil would add to Tailscale, waiting for the reader's OK. */
	offer = $state<TailscaleOffer>();
	#offerFailed = $state('');
	readonly problem = $derived(this.#offerFailed || this.now?.problem);

	password = $state('');
	current = $state('');
	/** Made here, so shown: until the reader leaves this section. A typed one never is. */
	#generated = $state('');
	readonly shown = $derived(!this.password || this.password === this.#generated ? this.#generated : '');
	name = $state('');
	busy = $state(false);
	error = $state('');
	said = $state('');

	/** Current while the section is open. Leaving it forgets what was typed, a password above all. */
	async watch(signal: AbortSignal) {
		signal.addEventListener('abort', () => {
			this.password = this.current = this.#generated = this.#offerFailed = this.error = this.said = '';
			this.offer = undefined;
		});
		await this.#run('', async () => {
			await loadAccess();
			this.name = this.now?.name ?? '';
		});
		await watchAccess(signal);
	}

	/** Five groups of five, over 120 bits. No letters that look alike (i l o 0 1): the reader may type it on a phone. */
	generate = () => {
		const letters = 'abcdefghjkmnpqrstuvwxyz23456789';
		const picked = Array.from(crypto.getRandomValues(new Uint8Array(25)), (byte) => letters[byte % letters.length]).join('');
		this.password = this.#generated = picked.replace(/.{5}(?=.)/g, '$&-');
	};

	async #run(done: string, action: () => Promise<unknown>) {
		this.busy = true;
		this.error = this.said = '';
		try {
			await action();
			this.said = done;
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		} finally {
			this.busy = false;
		}
	}
	async #savePassword() {
		await accessCall(access.setPassword({ password: this.password, current: this.current }));
		this.password = this.current = '';
	}
	setPassword = () =>
		this.#run('The password is set. Every browser is signed out.', async () => {
			await this.#savePassword();
			// This one too.
			if (!this.inApp) toSignIn();
		});
	turnOn = () =>
		this.#run('', async () => {
			if (this.password) await this.#savePassword();
			await accessCall(access.setAccess({ state: AccessState.THIS_MAC }));
		});
	/** Looks only: nothing is added before the reader agrees to what this shows. */
	lookAtTailscale = () =>
		this.#run('', async () => {
			this.#offerFailed = '';
			this.offer = undefined;
			if (!this.now?.passwordSet) await this.#savePassword();
			try {
				this.offer = (await access.offerTailscale({})).offer;
			} catch (e) {
				this.#offerFailed = ConnectError.from(e).rawMessage;
			}
		});
	agree = () =>
		this.#run('', async () => {
			const agreed = this.offer;
			this.offer = undefined;
			await accessCall(access.turnOnTailscale({ agreed }));
		});
	/** Stops a set-up, or drops a failed one: Anvil removes what it added, and access stays as it was. */
	dropTailscale = () =>
		this.#run('', async () => {
			this.#offerFailed = '';
			await accessCall(access.setAccess({ state: this.now?.state }));
		});
	turnOff = async () => {
		if (!confirm(this.inApp ? 'Turn browser access off? Every browser is signed out.' : 'Turn browser access off? Every browser is signed out, this one too. Only the Anvil app or “sudo anvil access on” turns it on again.')) return;
		await this.#run('', async () => {
			await accessCall(access.setAccess({ state: AccessState.OFF }));
			if (!this.inApp) toSignIn();
		});
	};
	signOut = () => this.#run('', async () => (await access.signOut({}), toSignIn()));
	signOutEverywhere = () =>
		this.#run('Every browser is signed out.', async () => {
			await accessCall(access.signOutEverywhere({}));
			if (!this.inApp) toSignIn();
		});
	saveName = () =>
		this.#run('Name saved.', async () => {
			await accessCall(access.setName({ name: this.name }));
			this.name = this.now?.name ?? '';
		});
}
