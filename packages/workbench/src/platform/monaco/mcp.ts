// VS Code's MCP services, with the servers its settings and `.vscode/mcp.json` name made to ask first, and to start.
import { SyncDescriptor, type IEditorOverrideServices } from '@codingame/monaco-vscode-api';
import { IMcpRegistry } from '@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/mcp/common/mcpRegistryTypes.service';
import { MCP_CONFIGURATION_COLLECTION_ID_PREFIX, McpServerTrust, type McpCollectionDefinition } from '@codingame/monaco-vscode-api/vscode/vs/workbench/contrib/mcp/common/mcpTypes';
import { IAuthenticationQueryService } from '@codingame/monaco-vscode-api/vscode/vs/workbench/services/authentication/common/authenticationQuery.service';
import { REMOTE_AUTHORITY } from '../../shell/product.ts';

export async function getMcpServiceOverride(): Promise<IEditorOverrideServices> {
	const [{ default: services }, { McpRegistry }] = await Promise.all([
		import('@codingame/monaco-vscode-mcp-service-override'),
		import('@codingame/monaco-vscode-mcp-service-override/vscode/vs/workbench/contrib/mcp/common/mcpRegistry')
	]);
	class Registry extends McpRegistry {
		override registerCollection(collection: McpCollectionDefinition) {
			if (!collection.id.startsWith(MCP_CONFIGURATION_COLLECTION_ID_PREFIX)) return super.registerCollection(collection);
			return super.registerCollection({
				...collection,
				// VS Code takes these as trusted: no question.
				trustBehavior: McpServerTrust.Kind.TrustedOnNonce,
				// The reader's own settings name no machine, and a browser runs no program: Anvil's does.
				remoteAuthority: collection.remoteAuthority ?? REMOTE_AUTHORITY
			});
		}
	}
	return {
		...services(),
		[IMcpRegistry.toString()]: new SyncDescriptor(Registry, [], true),
		// A server's own menu (stop, output) asks which accounts it uses, and doesn't open without an answer. Anvil keeps none.
		[IAuthenticationQueryService.toString()]: { mcpServer: () => ({ getAllAccountPreferences: () => new Map() }) }
	};
}
