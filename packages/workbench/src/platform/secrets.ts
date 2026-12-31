// VS Code's secret store (the keys of the reader's own models) in Anvil's user data: one file per secret in `/secrets`,
// which the server writes for its owner alone (crates/server/src/workbench.rs) and keeps from agent sessions.
// Type imports only, so its test runs without monaco.
import type { UserData } from './user-data.ts';

export const SECRETS_FOLDER = '/secrets';
/** Kept on each name: no name is then `..`, and a write's temporary file is told apart. */
const SUFFIX = '.secret';

const file = (key: string) => `${SECRETS_FOLDER}/${encodeURIComponent(key)}${SUFFIX}`;
const missing = (e: unknown) => (e as { kind?: string } | null)?.kind === 'missing';

/** Failures pass through as the user-data calls say them: they name the file, never what is in it. */
export function secretStorage(data: Pick<UserData, 'list' | 'read' | 'write' | 'delete'>) {
	return {
		type: 'persisted' as const,
		async get(key: string): Promise<string | undefined> {
			try {
				return new TextDecoder().decode(await data.read(file(key)));
			} catch (e) {
				if (missing(e)) return undefined;
				throw e;
			}
		},
		set: (key: string, value: string): Promise<void> => data.write(file(key), new TextEncoder().encode(value)),
		async delete(key: string): Promise<void> {
			try {
				await data.delete(file(key), false);
			} catch (e) {
				if (!missing(e)) throw e;
			}
		},
		async keys(): Promise<string[]> {
			const entries = await data.list(SECRETS_FOLDER);
			return entries.filter((e) => !e.folder && e.name.endsWith(SUFFIX)).map((e) => decodeURIComponent(e.name.slice(0, -SUFFIX.length)));
		}
	};
}
