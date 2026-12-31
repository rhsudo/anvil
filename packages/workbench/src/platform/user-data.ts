// Ported in spirit from Chase's packages/adapters/src/host-directory.ts (MIT, Pascal Seeber; THIRD_PARTY_NOTICES.md):
// VS Code's `vscode-userdata:` (settings, keybindings, snippets, profiles) kept on disk in Anvil's data folder instead
// of the page's IndexedDB, which the app's window does not keep. Chase reached the disk through Tauri commands; Anvil
// through its Workbench API (proto/anvil/v1/workbench.proto), which confines every path to that folder.
import {
	FileChangeType,
	FileSystemProviderCapabilities,
	FileSystemProviderError,
	FileSystemProviderErrorCode,
	FileType,
	type IFileChange,
	type IFileDeleteOptions,
	type IFileOverwriteOptions,
	type IFileSystemProviderWithFileReadWriteCapability,
	type IFileWriteOptions,
	type IStat
} from '@codingame/monaco-vscode-files-service-override';
import { Emitter, Event } from '@codingame/monaco-vscode-api/vscode/vs/base/common/event';
import { Disposable, type IDisposable } from '@codingame/monaco-vscode-api/vscode/vs/base/common/lifecycle';
import type { URI } from '@codingame/monaco-vscode-api/vscode/vs/base/common/uri';
import { SECRETS_FOLDER } from './secrets.ts';

/** Why a user-data call failed, as far as VS Code's file service cares. */
export class UserDataError extends Error {
	constructor(
		message: string,
		readonly kind: 'missing' | 'exists' | 'other'
	) {
		super(message);
	}
}

/** Anvil's user-data calls; each path is relative to the user-data folder. They reject with a `UserDataError`. */
export type UserData = {
	stat(path: string): Promise<{ folder: boolean; size: number; modifiedMs: number }>;
	list(path: string): Promise<{ name: string; folder: boolean }[]>;
	read(path: string): Promise<Uint8Array>;
	write(path: string, content: Uint8Array): Promise<void>;
	makeFolder(path: string): Promise<void>;
	delete(path: string, recursive: boolean): Promise<void>;
	rename(from: string, to: string, overwrite: boolean): Promise<void>;
};

const CODES = {
	missing: FileSystemProviderErrorCode.FileNotFound,
	exists: FileSystemProviderErrorCode.FileExists,
	other: FileSystemProviderErrorCode.Unknown
} as const;

/** VS Code tells "not found" (seed the defaults) and "exists" apart by the provider error's code. */
function fsError(e: unknown): never {
	if (e instanceof UserDataError) throw FileSystemProviderError.create(e.message, CODES[e.kind]);
	throw FileSystemProviderError.create(e instanceof Error ? e.message : String(e), FileSystemProviderErrorCode.Unknown);
}

export class UserDataFileSystemProvider implements IFileSystemProviderWithFileReadWriteCapability {
	readonly capabilities = FileSystemProviderCapabilities.FileReadWrite | FileSystemProviderCapabilities.PathCaseSensitive;
	readonly onDidChangeCapabilities = Event.None;
	private readonly changed = new Emitter<readonly IFileChange[]>();
	/** Only this page writes here, so its own writes are the changes to tell the workbench about (no watcher). */
	readonly onDidChangeFile = this.changed.event;

	constructor(private readonly data: UserData) {}

	private tell(resource: URI, type: FileChangeType): void {
		this.changed.fire([{ resource, type }]);
	}

	async stat(resource: URI): Promise<IStat> {
		const s = await this.data.stat(resource.path).catch(fsError);
		return { type: s.folder ? FileType.Directory : FileType.File, size: s.size, mtime: s.modifiedMs, ctime: s.modifiedMs };
	}

	async readdir(resource: URI): Promise<[string, FileType][]> {
		const entries = await this.data.list(resource.path).catch(fsError);
		return entries.map(({ name, folder }) => [name, folder ? FileType.Directory : FileType.File]);
	}

	readFile(resource: URI): Promise<Uint8Array> {
		return this.data.read(resource.path).catch(fsError);
	}

	async writeFile(resource: URI, content: Uint8Array, opts: IFileWriteOptions): Promise<void> {
		const exists = await this.data.stat(resource.path).then(
			() => true,
			(e: unknown) => (e instanceof UserDataError && e.kind === 'missing' ? false : fsError(e))
		);
		if (exists && !opts.overwrite) fsError(new UserDataError(`${resource.path} exists`, 'exists'));
		if (!exists && !opts.create) fsError(new UserDataError(`${resource.path} is missing`, 'missing'));
		await this.data.write(resource.path, content).catch(fsError);
		this.tell(resource, exists ? FileChangeType.UPDATED : FileChangeType.ADDED);
	}

	async mkdir(resource: URI): Promise<void> {
		await this.data.makeFolder(resource.path).catch(fsError);
		this.tell(resource, FileChangeType.ADDED);
	}

	async delete(resource: URI, opts: IFileDeleteOptions): Promise<void> {
		await this.data.delete(resource.path, opts.recursive).catch(fsError);
		this.tell(resource, FileChangeType.DELETED);
	}

	async rename(from: URI, to: URI, opts: IFileOverwriteOptions): Promise<void> {
		await this.data.rename(from.path, to.path, opts.overwrite).catch(fsError);
		this.changed.fire([
			{ resource: from, type: FileChangeType.DELETED },
			{ resource: to, type: FileChangeType.ADDED }
		]);
	}

	watch(): IDisposable {
		return Disposable.None;
	}
}

/** Puts `vscode-userdata:` on Anvil's disk, `/User` and the secrets' folder made first. Before the workbench's services start. */
export async function registerUserData(data: UserData): Promise<void> {
	const { registerCustomProvider } = await import('@codingame/monaco-vscode-files-service-override');
	const provider = new UserDataFileSystemProvider(data);
	for (const folder of ['/User', SECRETS_FOLDER]) {
		await data.makeFolder(folder).catch((e: unknown) => {
			if (!(e instanceof UserDataError && e.kind === 'exists')) throw e;
		});
	}
	registerCustomProvider('vscode-userdata', provider);
}
