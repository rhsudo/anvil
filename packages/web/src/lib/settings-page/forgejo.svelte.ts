// Settings › Forgejo: the address, what the queue takes from it, and the sign-in. The token has its own button.
import { ConnectError } from '@connectrpc/connect';
import { auth } from '#lib/api.ts';
import { sessions } from '#lib/terminals.svelte.ts';
import type { AuthStatus } from '../../client/anvil/v1/auth_pb.ts';
import { Setting, whole, type Saves } from './setting.svelte.ts';
import { LOSES_ACCESS } from './terminals.svelte.ts';

export class Forgejo {
	readonly address: Setting<string>;
	readonly watched: Setting<string>;
	readonly inactivityDays: Setting<string>;
	readonly settings;

	token = $state('');
	status = $state<AuthStatus | undefined>();
	busy = $state(false);
	#error = $state('');
	readonly line = $derived(
		this.#error ||
			(this.status?.login
				? `Signed in as ${this.status.login} · Forgejo ${this.status.forgejoVersion}`
				: this.status?.problem || (this.status?.hasToken ? '' : 'Not signed in'))
	);
	/** The reader agreed that the address on its way signs them out. */
	#agreed = false;

	constructor(saves: Saves) {
		this.address = new Setting(saves, {
			read: (s) => s.forgejoBaseUrl,
			change: (url) => ({ case: 'forgejoAddress', value: { url, signOut: this.#agreed } }),
			// Another address forgets the token on the server; and a refusal may mean a sign-in this page hasn't seen.
			after: () => {
				this.#agreed = false;
				void this.load();
			}
		});
		this.watched = new Setting(saves, {
			read: (s) => s.watchedRepos.join('\n'),
			change: (list) => ({ case: 'watchedRepos', value: { repos: list.split('\n') } })
		});
		this.inactivityDays = new Setting(saves, {
			read: (s) => String(s.prInactivityDays),
			change: (days) => ({ case: 'prInactivityDays', value: whole(days) })
		});
		this.settings = [this.address, this.watched, this.inactivityDays];
	}

	/** Another address signs the reader out, so it asks first while signed in. */
	saveAddress = () => {
		const { value, stored } = this.address;
		if (this.status?.hasToken && value.trim().replace(/\/+$/, '') !== stored) {
			if (!confirm('Change the Forgejo address? It signs you out of Forgejo.')) return this.address.reset();
			this.#agreed = true;
		}
		this.address.commit();
	};

	load = () => this.#call(() => auth.getAuth({}));

	/** True when the call succeeded. */
	async #call(call: () => Promise<{ status?: AuthStatus }>): Promise<boolean> {
		this.busy = true;
		try {
			this.status = (await call()).status;
			this.#error = '';
			return true;
		} catch (e) {
			this.#error = ConnectError.from(e).rawMessage;
			return false;
		} finally {
			this.busy = false;
		}
	}

	async signIn() {
		// Kept on failure so a typo can be fixed without pasting again.
		if (await this.#call(() => auth.setToken({ token: this.token }))) this.token = '';
	}

	/** Sign out revokes agents' access too, so it asks first while one runs. */
	signOut = async () => {
		const agentRuns = sessions.list.some((s) => s.running && s.kind !== 'shell');
		if (agentRuns && !confirm(`Sign out of Forgejo? ${LOSES_ACCESS}`)) return;
		if (await this.#call(() => auth.clearToken({}))) return;
		// The token may be gone though the revoke failed: show which, beside the error.
		const now = await auth.getAuth({}).catch(() => undefined);
		if (now) this.status = now.status;
	};
}
