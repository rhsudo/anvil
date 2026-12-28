// The changed files as a tree, for both layouts: folders › files › the symbols each file changed, and which rows are closed.
import { fileViewed } from '#lib/review.svelte.ts';
import type { TreeIcon } from '#lib/tree-icons.ts';
import type { PrFile, SymbolRow } from '../../client/anvil/v1/pr_pb.ts';

export interface Folder {
	/** `src/lib`: a chain of folders with one child each shows as one row. */
	name: string;
	path: string;
	folders: Folder[];
	files: PrFile[];
}

/** The files as folders, in the order they come (a diff's files are path-sorted, so a folder's are together). */
export function folderTree(files: PrFile[]): Folder {
	const root: Folder = { name: '', path: '', folders: [], files: [] };
	for (const file of files) {
		const parts = file.path.split('/');
		let at = root;
		for (const part of parts.slice(0, -1)) {
			const path = at.path ? `${at.path}/${part}` : part;
			let next = at.folders.find((f) => f.path === path);
			if (!next) at.folders.push((next = { name: part, path, folders: [], files: [] }));
			at = next;
		}
		at.files.push(file);
	}
	const flatten = (f: Folder): Folder => {
		let folder = { ...f, folders: f.folders.map(flatten) };
		while (folder.path && !folder.files.length && folder.folders.length === 1) {
			const only = folder.folders[0];
			folder = { ...only, name: `${folder.name}/${only.name}` };
		}
		return folder;
	};
	return flatten(root);
}

/** In the order the tree shows them. */
export const filesUnder = (f: Folder): PrFile[] => [...f.folders.flatMap(filesUnder), ...f.files];

/** The donor's DIFF_STAT_COLORS; a row with no change of its own to review (a container, a body) is muted. */
const TINT: Record<string, string> = {
	added: 'text-[color:var(--color-success)]',
	removed: 'text-[color:var(--color-danger)]',
	modified: 'text-[color:var(--color-warning)]'
};
export const symbolIcon = (s: SymbolRow): TreeIcon =>
	s.kind === 'top' ? (s.name === 'Imports' ? 'imports' : 'top') : s.kind === 'body' ? 'top' : (s.kind as TreeIcon);
export const symbolTint = (s: SymbolRow) => (s.item ? (TINT[s.change] ?? 'text-muted-foreground') : 'text-muted-foreground');
export const viewedCount = (f: Folder) => filesUnder(f).filter((file) => fileViewed(file.path, file.viewed)).length;

export class Tree {
	/** Closed rows: a folder's path, a file's `file:path`, a symbol's `path#id`. */
	#closed = $state<Record<string, boolean>>({});
	/** Symbols start collapsed, so a long PR's files fit; Expand all symbols opens every file's, a chevron one file's. */
	symbolsClosed = $state(true);

	readonly isClosed = (key: string) => this.#closed[key] ?? (key.startsWith('file:') && this.symbolsClosed);
	readonly toggle = (key: string) => (this.#closed[key] = !this.isClosed(key));
	readonly toggleSymbols = () => {
		this.symbolsClosed = !this.symbolsClosed;
		for (const key of Object.keys(this.#closed)) if (key.startsWith('file:')) delete this.#closed[key];
	};

	/** A file's symbol rows, less those under a closed one; each with whether it has rows under it. */
	visible(path: string, symbols: SymbolRow[]) {
		const rows: { s: SymbolRow; parent: boolean }[] = [];
		let hiddenBelow = Infinity;
		symbols.forEach((s, i) => {
			if (s.depth > hiddenBelow) return;
			hiddenBelow = Infinity;
			rows.push({ s, parent: (symbols[i + 1]?.depth ?? -1) > s.depth });
			if (this.#closed[`${path}#${s.id}`]) hiddenBelow = s.depth;
		});
		return rows;
	}
}
