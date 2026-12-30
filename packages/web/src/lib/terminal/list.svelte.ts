// What the list of sessions does, for the console's (TerminalList) and the phone's Sessions tab.
import { terminal } from '../api.ts';
import { dismissEnded } from '../terminals.svelte.ts';
import type { TerminalSession } from '../../client/anvil/v1/terminal_pb.ts';
import { listed } from './actions.ts';
import { Calls } from './calls.svelte.ts';

export class SessionList extends Calls {
	stop = ({ id }: TerminalSession) => this.act(() => listed(() => terminal.stopTerminal({ id })));
	resume = ({ id, state }: TerminalSession) => this.act(() => listed<unknown>(() => (state ? terminal.resumeSession({ id }) : terminal.resumeTerminal({ id }))));
	dismiss = ({ id }: TerminalSession) => this.act(() => listed(() => terminal.dismissTerminal({ id })));
	/** Every session without a purpose; the others keep running. */
	stopAll = () => this.act(() => terminal.stopAllTerminals({}));
	/** Every ended one of `list`. */
	dismissAll = (list: TerminalSession[]) => this.act(() => listed(() => dismissEnded(list)));
	/** The helper is another Anvil's: new sessions wait until it restarts. */
	restartHelper = () => this.act(() => terminal.restartTerminalHelper({}));
}
