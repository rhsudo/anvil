// Anvil's own: a call to a VS Code service the workbench has no override for throws inside VS Code, often where no one
// sees it. The build makes each announce itself first (packages/web/src/workbench/missing-services.ts, the same event).
import { getService, ILogService } from '@codingame/monaco-vscode-api';

/** Writes each missing service's member, once, to the window log (Developer: Show Window Log) and the console. */
export function logMissingServices(): void {
	const seen = new Set<string>();
	addEventListener('anvil-missing-service', (event) => {
		const member = (event as CustomEvent<string>).detail;
		if (seen.has(member)) return;
		seen.add(member);
		const message = `The workbench has no ${member}: a part of VS Code that Anvil doesn't include was called.`;
		console.error(`Anvil: ${message}`);
		// Resolves once the services have started.
		void getService(ILogService).then((log) => log.error(message));
	});
}
