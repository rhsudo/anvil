import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isLockFile } from './lockFiles.ts';

void test('lock files are known by name, in any folder; their manifests are not', () => {
	for (const p of ['Cargo.lock', 'ui/package-lock.json', 'yarn.lock', 'pnpm-lock.yaml', 'bun.lockb', 'go.sum', 'a/flake.lock', 'gradle.lockfile'])
		assert.ok(isLockFile(p), p);
	for (const p of ['Cargo.toml', 'package.json', 'src/lock.ts', 'go.mod', 'docs/locking.md']) assert.ok(!isLockFile(p), p);
});
