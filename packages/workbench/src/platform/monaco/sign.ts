// Ported from Chase's packages/workbench/src/platform/monaco/sign.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md).
import { ISignService, SyncDescriptor, type IEditorOverrideServices } from '@codingame/monaco-vscode-api';
import type { IMessage } from '@codingame/monaco-vscode-api/vscode/vs/platform/sign/common/sign';

/** Signs with the connection token; the official VS Code server refuses web clients that echo the challenge. */
class ConnectionTokenSignService implements ISignService {
	readonly _serviceBrand: undefined;
	private nextId = 1;

	constructor(private readonly connectionToken: string | undefined) {}

	createNewMessage(value: string): Promise<IMessage> {
		return Promise.resolve({ id: String(this.nextId++), data: value });
	}

	validate(): Promise<boolean> {
		return Promise.resolve(true);
	}

	sign(value: string): Promise<string> {
		return Promise.resolve(this.connectionToken ?? value);
	}
}

export function getSignServiceOverride(connectionToken: string | undefined): IEditorOverrideServices {
	return {
		[ISignService.toString()]: new SyncDescriptor(ConnectionTokenSignService, [connectionToken], true)
	};
}
