// Anvil's own: the workbench has no debugger yet (ANVIL-341). monaco-vscode-api's stand-in throws as soon as an extension
// asks for one, and the throw reaches no one; this one says so instead.
import { IDebugService, INotificationService } from '@codingame/monaco-vscode-api';
import { registerServiceInitializePreParticipant } from '@codingame/monaco-vscode-api/lifecycle';
import { Disposable } from '@codingame/monaco-vscode-api/vscode/vs/base/common/lifecycle';

/** Makes "Debug" say it isn't available. Before the services start, so no extension reaches the stand-in first. */
export function explainMissingDebugger(): void {
	registerServiceInitializePreParticipant((accessor) => {
		const notifications = accessor.get(INotificationService);
		// The stand-in's members are getters on its prototype that throw: defined on the instance, these win.
		Object.defineProperties(accessor.get(IDebugService), {
			// Debug extensions register with it as they start, and it is asked for the launch before `startDebugging`.
			getConfigurationManager: { value: () => ({ getLaunch: () => undefined, registerDebugConfigurationProvider: () => Disposable.None }) },
			startDebugging: {
				value: () => {
					notifications.info("Debugging isn't available in the workbench yet.");
					return Promise.resolve(false);
				}
			}
		});
		return Promise.resolve();
	});
}
