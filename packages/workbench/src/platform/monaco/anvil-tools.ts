// Anvil's issues, goals and code for the chat: an MCP server VS Code starts on Anvil's machine, with the editor's token.
import { getService } from '@codingame/monaco-vscode-api';
import { constObservable } from '@codingame/monaco-vscode-api/vscode/vs/base/common/observableInternal/observables/constObservable';
import { ConfigurationTarget } from '@codingame/monaco-vscode-api/vscode/vs/platform/configuration/common/configuration';
import { StorageScope } from '@codingame/monaco-vscode-api/vscode/vs/platform/storage/common/storage';
import { IMcpRegistry } from '@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/mcp/common/mcpRegistryTypes.service';
import { McpCollectionSortOrder, McpServerTransportType, McpServerTrust, type McpServerTransportStdio } from '@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/mcp/common/mcpTypes';
import { REMOTE_AUTHORITY } from '../../shell/product.ts';

export type AnvilTools = { command: string; args: string[]; token: string };

export async function registerAnvilTools({ command, args, token }: AnvilTools): Promise<void> {
	const launch: McpServerTransportStdio = { type: McpServerTransportType.Stdio, command, args, env: {}, envFile: undefined, cwd: undefined, sandbox: undefined };
	(await getService(IMcpRegistry)).registerCollection({
		id: 'anvil',
		label: 'Anvil',
		remoteAuthority: REMOTE_AUTHORITY,
		serverDefinitions: constObservable([{ id: 'anvil', label: 'Anvil', launch, cacheNonce: '1' }]),
		trustBehavior: McpServerTrust.Kind.Trusted,
		scope: StorageScope.WORKSPACE,
		configTarget: ConfigurationTarget.USER,
		order: McpCollectionSortOrder.User,
		// VS Code tells every extension the definitions above, so the token joins only as the server starts.
		resolveServerLanch: () => Promise.resolve({ ...launch, env: { ANVIL_MCP_TOKEN: token } })
	});
}
