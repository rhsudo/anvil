import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { scratch } from './scratch.ts';

/** A bare repository, as `dir`'s remote `origin`, whose hook refuses every push in the words last given to `refuse`; none:
 * it takes them. */
export function origin(dir: string) {
	const bare = scratch('origin-');
	const git = (cwd: string, ...args: string[]) => execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();
	git(bare, 'init', '-q', '--bare');
	git(dir, 'remote', 'add', 'origin', bare);
	const hook = join(bare, 'hooks/pre-receive');
	return {
		head: (branch: string) => git(bare, 'for-each-ref', '--format=%(objectname)', `refs/heads/${branch}`),
		refuse(why: string) {
			if (!why) return rmSync(hook);
			mkdirSync(join(bare, 'hooks'), { recursive: true });
			writeFileSync(hook, `#!/bin/sh\necho '${why}' >&2\nexit 1\n`);
			chmodSync(hook, 0o755);
		}
	};
}
