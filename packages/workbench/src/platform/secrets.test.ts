/// <reference types="node" />
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { secretStorage } from './secrets.ts';

/** User data in memory, failing as the page's calls do. */
function memory() {
	const files = new Map<string, Uint8Array>();
	const gone = (path: string) => Object.assign(new Error(`${path} is missing`), { kind: 'missing' });
	return {
		files,
		list: () => Promise.resolve([...files.keys()].map((path) => ({ name: path.split('/').pop()!, folder: false }))),
		read: (path: string) => (files.has(path) ? Promise.resolve(files.get(path)!) : Promise.reject(gone(path))),
		write: (path: string, content: Uint8Array) => Promise.resolve(void files.set(path, content)),
		delete: (path: string) => (files.delete(path) ? Promise.resolve() : Promise.reject(gone(path)))
	};
}

void test('secrets: one file each, read back, listed by name and deleted', async () => {
	const data = memory();
	const secrets = secretStorage(data);
	const key = '{"extensionId":"anvil.copilot-chat","key":"a/b ü"}';
	assert.equal(await secrets.get(key), undefined);
	await secrets.set(key, 'sk-1');
	await secrets.set('other', 'sk-2');
	data.files.set('/secrets/.other.secret.0a1b.tmp', new Uint8Array());
	assert.equal(await secrets.get(key), 'sk-1');
	assert.deepEqual(await secrets.keys(), [key, 'other']);
	await secrets.delete(key);
	await secrets.delete(key);
	assert.equal(await secrets.get(key), undefined);
	assert.equal(await secrets.get('other'), 'sk-2');
});

void test('secrets: a name that tries to leave the folder stays one file in it', async () => {
	const data = memory();
	for (const key of ['..', '../../User/settings.json', '/etc/passwd', '']) await secretStorage(data).set(key, 'x');
	for (const path of data.files.keys()) assert.match(path, /^\/secrets\/[^/]*[^/.][^/]*$/);
	assert.equal(data.files.size, 4);
});

void test("secrets: a failed write's error names the file, not the key's value", async () => {
	const data = { ...memory(), write: (path: string) => Promise.reject(new Error(`${path}: disk full`)) };
	await assert.rejects(secretStorage(data).set('k', 'sk-secret'), (e: Error) => /k\.secret/.test(e.message) && !e.message.includes('sk-secret'));
});
