import { ConnectError } from '@connectrpc/connect';

/** A view's calls to Anvil: whether one runs, and why the last one failed. */
export class Calls {
	error = $state('');
	busy = $state(false);

	act = async (call: () => Promise<unknown>) => {
		this.error = '';
		this.busy = true;
		try {
			await call();
		} catch (e) {
			this.error = ConnectError.from(e).rawMessage;
		} finally {
			this.busy = false;
		}
	};
}
