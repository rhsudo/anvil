// What the Files page says, and where its rows lead, for both layouts.
import { resolve } from '$app/paths';
import { FileGitState, FileKind, type FileContents, type FolderEntry } from '../../client/anvil/v1/files_pb.ts';

/** A folder of the repository or worktree at `root` (empty: the root itself), or a file of it, at a line. */
export function at(root: string, to: { folder?: string; file?: string; line?: number } = {}) {
	const query = new URLSearchParams({ root });
	if (to.folder) query.set('folder', to.folder);
	if (to.file) query.set('file', to.file);
	if (to.line) query.set('line', String(to.line));
	return `${resolve('/files')}?${query}`;
}

/** Where a link in a Markdown file of the repository leads: another file of it, or a folder when it ends in "/". Nothing
 * for a place in the same text, or an address of its own. */
export function linked(root: string, file: string, href: string) {
	if (!href || href.startsWith('#') || /^[a-z][a-z\d+.-]*:/i.test(href)) return;
	try {
		const here = new URL('http://files.invalid');
		here.pathname = file.split('/').map(encodeURIComponent).join('/');
		const to = new URL(href, here);
		if (to.host !== here.host) return;
		const path = decodeURIComponent(to.pathname.slice(1));
		return at(root, !path || path.endsWith('/') ? { folder: path.slice(0, -1) } : { file: path });
	} catch {
		// Not an address: it stays as written.
	}
}

/** The folder something is in; empty: the root. */
export const parent = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf('/')));
export const nameOf = (path: string) => path.slice(path.lastIndexOf('/') + 1);
export const inside = (folder: string, name: string) => (folder ? `${folder}/${name}` : name);

/** What Git says of an entry; nothing for one as committed. */
export const STATES: Record<FileGitState, string> = {
	[FileGitState.UNSPECIFIED]: '',
	[FileGitState.CLEAN]: '',
	[FileGitState.NEW]: 'New',
	[FileGitState.CHANGED]: 'Changed',
	[FileGitState.IGNORED]: 'Ignored'
};
export const leadsTo = (root: string, folder: string, e: FolderEntry) => at(root, { [e.folder ? 'folder' : 'file']: inside(folder, e.name) });

function size(bytes: bigint) {
	const n = Number(bytes);
	if (n < 1000) return `${n} bytes`;
	return n < 1_000_000 ? `${(n / 1000).toFixed(1)} KB` : `${(n / 1_000_000).toFixed(1)} MB`;
}
/** What a file that isn't shown is. */
export function whatIs(path: string, file: FileContents) {
	const kind = /\.([a-z0-9]+)$/i.exec(path)?.[1].toUpperCase();
	const what = {
		[FileKind.UNSPECIFIED]: 'A file',
		[FileKind.TEXT]: 'Text',
		[FileKind.PICTURE]: `A ${kind} picture`,
		[FileKind.BINARY]: 'Not a text file',
		[FileKind.TOO_LARGE]: 'Too large to show here'
	}[file.kind];
	return `${what}, ${size(file.size)}`;
}
