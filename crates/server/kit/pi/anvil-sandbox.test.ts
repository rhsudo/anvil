// The sandbox extension's confinement, through real writes (run by `cd packages/web && npm test`; not installed with the
// extension). The write cases need an OS sandbox: macOS, or Linux with bubblewrap; elsewhere they are skipped and the
// refusal cases still run.
import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawn, execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { SandboxManager } from '@anthropic-ai/sandbox-runtime';
import { confined, deniedCommand, refusedTool, register, start, unreadablePath, unwritablePath, type Sandbox } from './anvil-sandbox.ts';

/** pi's local exec, as far as the test needs it: `bash -c`, output and exit code. */
const local = {
	exec: (command: string, cwd: string, options: { onData: (d: Buffer) => void }) =>
		new Promise<{ exitCode: number | null }>((resolve, reject) => {
			const child = spawn('bash', ['-c', command], { cwd });
			child.stdout.on('data', options.onData);
			child.stderr.on('data', options.onData);
			child.on('error', reject);
			child.on('close', (exitCode) => resolve({ exitCode }));
		})
};

async function run(sandbox: Promise<Sandbox>, command: string): Promise<{ code: number | null; out: string }> {
	let out = '';
	const { exitCode } = await confined(local as never, sandbox).exec(command, tmpdir(), {
		onData: (d: Buffer) => (out += d.toString())
	});
	return { code: exitCode, out };
}

/** Whether bubblewrap runs here: installed, and allowed its namespaces (a container may refuse them). */
const bwrap = (() => {
	try {
		execFileSync('bwrap', ['--ro-bind', '/', '/', '--dev', '/dev', '--unshare-net', 'true'], { stdio: 'ignore' });
		return true;
	} catch {
		return false;
	}
})();
const skip =
	process.platform === 'darwin' || (process.platform === 'linux' && bwrap) ? false : 'no OS sandbox here (macOS, or Linux with a working bwrap)';

const root = mkdtempSync(join(tmpdir(), 'anvil-sandbox-'));
const allowed = join(root, 'allowed');
const outside = join(root, 'outside');
const checkout = join(allowed, 'checkout');
for (const d of [allowed, outside, checkout]) mkdirSync(d, { recursive: true });
const config = (denied: string[]) => ({
	network: { allowedDomains: [], deniedDomains: [], allowUnixSockets: [], allowLocalBinding: true },
	filesystem: { denyRead: [], allowWrite: [allowed], denyWrite: denied }
});
after(async () => {
	await SandboxManager.reset();
	rmSync(root, { recursive: true, force: true });
});

test('a write inside the allowed folder succeeds, one outside it fails with a denial', { skip }, async () => {
	await SandboxManager.reset();
	const sandbox = start(config([]));
	const inside = await run(sandbox, `echo hi > '${join(allowed, 'in.txt')}'`);
	assert.equal(inside.code, 0, inside.out);
	assert.ok(existsSync(join(allowed, 'in.txt')));
	const out = await run(sandbox, `echo hi > '${join(outside, 'out.txt')}'`);
	assert.notEqual(out.code, 0, 'unconfined: the write outside went through');
	assert.match(out.out, /not permitted|denied|read-only/i);
	assert.ok(!existsSync(join(outside, 'out.txt')));
});

test("under a setup config the checkout can't be written, even inside an allowed folder", { skip }, async () => {
	await SandboxManager.reset();
	const sandbox = start(config([checkout]));
	const beside = await run(sandbox, `echo hi > '${join(allowed, 'beside.txt')}'`);
	assert.equal(beside.code, 0, `the sandbox runs commands: ${beside.out}`);
	const r = await run(sandbox, `echo hi > '${join(checkout, 'f.txt')}'`);
	assert.notEqual(r.code, 0, 'unconfined: the checkout was written');
	assert.ok(!existsSync(join(checkout, 'f.txt')));
});

test('no sandbox-runtime, or one that fails to start: every command is refused, nothing runs', async () => {
	const marker = join(outside, 'ran.txt');
	for (const sandbox of [
		start({}, () => Promise.reject(new Error("Cannot find package '@anthropic-ai/sandbox-runtime'"))),
		start({}, async () => ({
			SandboxManager: {
				isSupportedPlatform: () => true,
				initialize: () => Promise.reject(new Error('bwrap failed')),
				wrapWithSandbox: async (c: string) => c
			}
		}))
	]) {
		await assert.rejects(run(sandbox, `touch '${marker}'`), /Refused: .*(sandbox-runtime|bwrap failed)/);
		assert.ok(!existsSync(marker), 'ran unconfined');
	}
});

test('read-only sessions refuse write and edit; other sessions and tools pass', () => {
	for (const purpose of ['review', 'council']) {
		assert.notEqual(refusedTool(purpose, 'write'), null);
		assert.notEqual(refusedTool(purpose, 'edit'), null);
		assert.equal(refusedTool(purpose, 'bash'), null);
		assert.equal(refusedTool(purpose, 'read'), null);
	}
	// A work session plans and builds in its own worktree: it writes.
	assert.equal(refusedTool('work', 'write'), null);
	assert.equal(refusedTool('work', 'edit'), null);
	assert.equal(refusedTool('group', 'write'), null);
	assert.equal(refusedTool(undefined, 'edit'), null);
});

test("the temp folder commands get exists, even where Claude Code never made it", { skip }, async () => {
	const temp = join(allowed, 'never-made');
	process.env.CLAUDE_CODE_TMPDIR = temp;
	try {
		await SandboxManager.reset();
		const r = await run(start(config([])), 'touch "$TMPDIR/x"');
		assert.equal(r.code, 0, r.out);
		assert.ok(existsSync(join(temp, 'x')));
	} finally {
		delete process.env.CLAUDE_CODE_TMPDIR;
	}
});

test("a command gets the session's cache variables", async () => {
	const script = join(root, 'session env.sh');
	writeFileSync(script, 'export CARGO_HOME=/session/cargo\n');
	const wrapped: string[] = [];
	const sandbox: Promise<Sandbox> = Promise.resolve({ wrap: async (c) => (wrapped.push(c), c) });
	process.env.CLAUDE_ENV_FILE = script;
	try {
		const r = await run(sandbox, 'echo "$CARGO_HOME"');
		assert.deepEqual([r.code, r.out], [0, '/session/cargo\n']);
		assert.match(wrapped[0], /CLAUDE_ENV_FILE/, 'the script runs inside the sandbox');
	} finally {
		delete process.env.CLAUDE_ENV_FILE;
	}
});

test("if pi's bash can't be registered, bash is refused, and a council still refuses write and edit", async () => {
	const handlers: ((e: { toolName: string }) => Promise<unknown>)[] = [];
	const pi = { on: (_: string, h: (typeof handlers)[number]) => handlers.push(h), registerTool: () => {} };
	process.env.ANVIL_SANDBOX = JSON.stringify(config([]));
	process.env.ANVIL_PURPOSE = 'council';
	try {
		await register(pi as never, () => Promise.reject(new Error('createBashTool is not exported')));
	} finally {
		delete process.env.ANVIL_SANDBOX;
		delete process.env.ANVIL_PURPOSE;
	}
	const call = async (toolName: string) => (await Promise.all(handlers.map((h) => h({ toolName })))).find(Boolean);
	assert.match(String((await call('bash') as { reason?: string })?.reason), /Refused: .*createBashTool/);
	assert.ok(await call('write'));
	assert.ok(await call('edit'));
	assert.equal(await call('read'), undefined);
});

// Claude Code's own rules for these, from cli_dirs.rs `disk_wide_search_patterns` (a sample).
const DENY = ['find /', 'find / *', 'find * /', 'find * / *', 'ls -R ~', 'du * $HOME *', 'fd * ~/ *'];

test('a search over the whole disk or home folder matches a deny rule, in any part of the command', () => {
	for (const c of ['find / -name x', 'find -L /', 'cd x && find / -name y | head', 'ls -R ~', 'du -sh $HOME -d1', 'fd  -H  ~/  x'])
		assert.notEqual(deniedCommand(c, DENY), null, c);
	for (const c of ['find . -name x', 'find /Users/me/repo -name x', 'ls -R src', 'du -sh target', 'echo find /'])
		assert.equal(deniedCommand(c, DENY), null, c);
});

test('without a sandbox (the AI review), ANVIL_DENY_BASH alone refuses disk-wide searches, and nothing else', async () => {
	const handlers: ((e: { toolName: string; input?: { command: string } }) => Promise<unknown>)[] = [];
	const pi = { on: (_: string, h: (typeof handlers)[number]) => handlers.push(h), registerTool: () => assert.fail('no bash of its own without a sandbox') };
	process.env.ANVIL_DENY_BASH = JSON.stringify(DENY);
	try {
		await register(pi as never);
	} finally {
		delete process.env.ANVIL_DENY_BASH;
	}
	const call = async (command: string) => (await Promise.all(handlers.map((h) => h({ toolName: 'bash', input: { command } })))).find(Boolean);
	assert.match(String(((await call('find / -name secrets')) as { reason?: string })?.reason), /whole disk or home folder/);
	assert.equal(await call('find . -name x'), undefined);
});

test("a denyRead path (the reader's credentials) can't be read by a sandboxed command", { skip }, async () => {
	await SandboxManager.reset();
	const secrets = join(root, 'tea');
	mkdirSync(secrets, { recursive: true });
	writeFileSync(join(secrets, 'config.yml'), 'token: s3cret');
	const sandbox = start({ ...config([]), filesystem: { denyRead: [secrets], allowWrite: [allowed], denyWrite: [] } });
	const got = await run(sandbox, `cat '${join(secrets, 'config.yml')}'`);
	assert.notEqual(got.code, 0, got.out);
	assert.doesNotMatch(got.out, /s3cret/);
});

test("pi's file tools are refused on a denyRead path, by absolute, relative or ~ path; other paths pass", async () => {
	const denied = ['/home/me/.config/tea', '/data/anvil/anvil.db'];
	assert.equal(unreadablePath('/home/me/.config/tea/config.yml', '/x', denied), '/home/me/.config/tea');
	assert.equal(unreadablePath('../anvil/anvil.db', '/data/worktrees', denied), '/data/anvil/anvil.db');
	assert.equal(unreadablePath('/data/anvil/anvil.db-wal', '/x', denied), null, 'a sibling is not inside the file');
	assert.equal(unreadablePath('src/main.rs', '/home/me/repo', denied), null);

	const handlers: ((e: { toolName: string; input?: { path?: string } }) => Promise<unknown>)[] = [];
	const pi = { on: (_: string, h: (typeof handlers)[number]) => handlers.push(h), registerTool: () => {} };
	process.env.ANVIL_SANDBOX = JSON.stringify({ filesystem: { denyRead: [join(root, 'tea')] } });
	try {
		await register(pi as never, () => Promise.reject(new Error('no pi here')));
	} finally {
		delete process.env.ANVIL_SANDBOX;
	}
	const call = async (toolName: string, path: string) => (await Promise.all(handlers.map((h) => h({ toolName, input: { path } })))).find(Boolean);
	assert.match(String(((await call('read', join(root, 'tea', 'config.yml'))) as { reason?: string })?.reason), /credentials/);
	assert.ok(await call('grep', join(root, 'tea')));
	assert.equal(await call('read', join(root, 'allowed', 'x.txt')), undefined);
});

test('a denyWrite path is refused to write and edit', async () => {
	const git = join(root, 'repo/.git');
	mkdirSync(join(git, 'refs/heads'), { recursive: true });
	writeFileSync(join(git, 'config'), '');
	symlinkSync(git, join(root, 'link'));
	const pointer = join(root, 'tree/.git');
	mkdirSync(join(root, 'tree'));
	writeFileSync(pointer, `gitdir: ${git}/worktrees/tree\n`);
	const denied = [git, pointer];
	assert.equal(unwritablePath(join(git, 'refs/heads/main'), '/x', denied), git);
	assert.equal(unwritablePath('../.git/config', join(root, 'repo/src'), denied), git);
	assert.equal(unwritablePath(join(root, 'link/config'), '/x', denied), git, 'through a link');
	assert.equal(unwritablePath(join(root, 'repo/.GIT/config'), '/x', denied), git, 'macOS disks take .GIT for .git');
	assert.equal(unwritablePath('.git', join(root, 'tree'), denied), pointer);
	assert.equal(unwritablePath(join(root, 'repo/.gitignore'), '/x', denied), null);

	const handlers: ((e: { toolName: string; input?: { path?: string } }) => Promise<unknown>)[] = [];
	const pi = { on: (_: string, h: (typeof handlers)[number]) => handlers.push(h), registerTool: () => {} };
	process.env.ANVIL_SANDBOX = JSON.stringify({ filesystem: { denyRead: [], denyWrite: denied } });
	try {
		await register(pi as never, () => Promise.reject(new Error('no pi here')));
	} finally {
		delete process.env.ANVIL_SANDBOX;
	}
	const call = async (toolName: string, path: string) => (await Promise.all(handlers.map((h) => h({ toolName, input: { path } })))).find(Boolean);
	assert.ok(await call('write', join(git, 'refs/heads/main')));
	assert.ok(await call('edit', join(git, 'config')));
	assert.equal(await call('read', join(git, 'config')), undefined, 'reading it is fine');
	assert.equal(await call('write', join(root, 'repo/src/a.ts')), undefined);
});

test('a sandboxed command reads git, writes nothing in .git and cannot move the folder holding it', { skip }, async () => {
	await SandboxManager.reset();
	const repo = join(allowed, 'repo');
	mkdirSync(repo);
	const git = (...args: string[]) => execFileSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', ...args], { cwd: repo, encoding: 'utf8' }).trim();
	git('init', '-q', '-b', 'main');
	writeFileSync(join(repo, 'a.txt'), 'a\n');
	git('add', 'a.txt');
	git('commit', '-q', '-m', 'First');
	const tree = join(allowed, 'tree');
	git('worktree', 'add', '-q', '-b', 'work', tree);
	const head = git('rev-parse', 'work');
	const sandbox = start(config([join(repo, '.git'), join(tree, '.git')]));
	const inTree = (command: string) => run(sandbox, `cd '${tree}' && ${command}`);

	const reads = await inTree('echo b > a.txt && git status --short && git diff --stat && git log --oneline && git checkout-index -f -- a.txt && cat a.txt');
	assert.equal(reads.code, 0, reads.out);
	assert.ok(reads.out.endsWith('a\n'), reads.out);
	for (const command of [
		'git add -A',
		'git -c user.name=T -c user.email=t@example.com commit -q --allow-empty -m Second',
		'git update-ref refs/heads/new HEAD',
		'echo x | git hash-object -w --stdin',
		`echo x >> '${join(repo, '.git/config')}'`,
		`echo x > '${join(repo, '.git/worktrees/later')}'`,
		'echo x > .git',
		...(process.platform === 'darwin' ? ['echo x > .GIT', `echo x >> '${join(repo, '.GIT/config')}'`] : []),
		`mv '${tree}' '${tree}2'`,
		`mv '${repo}' '${repo}2'`
	]) {
		const { code } = await inTree(command);
		assert.notEqual(code, 0, command);
	}
	assert.equal(git('rev-parse', 'work'), head);
	assert.equal(git('branch', '--list', 'new'), '');
});

test('a denied path is refused through a symlink, a file URL or a grep of its parent', async () => {
	const secrets = join(root, "the reader's file");
	const file = join(secrets, 'history');
	mkdirSync(secrets, { recursive: true });
	writeFileSync(file, 'x');
	symlinkSync(file, join(allowed, 'link'));
	symlinkSync(secrets, join(allowed, 'folder'));
	const handlers: ((e: { toolName: string; input?: { path?: string } }) => Promise<unknown>)[] = [];
	const pi = { on: (_: string, h: (typeof handlers)[number]) => handlers.push(h), registerTool: () => {} };
	process.env.ANVIL_SANDBOX = JSON.stringify({ filesystem: { denyRead: [secrets, join(root, 'missing'), join(root, 'config.*')] } });
	try {
		await register(pi as never, () => Promise.reject(new Error('no pi here')));
	} finally {
		delete process.env.ANVIL_SANDBOX;
	}
	const refused = async (toolName: string, path: string) =>
		(await Promise.all(handlers.map((h) => h({ toolName, input: { path } })))).some(Boolean);
	assert.ok(await refused('read', join(allowed, 'link')), 'a link to the file');
	assert.ok(await refused('read', join(allowed, 'folder', 'history')), 'through a link to its folder');
	assert.ok(await refused('write', join(allowed, 'folder', 'new')), 'a new file through a link to its folder');
	assert.ok(await refused('read', pathToFileURL(file).href), 'a file URL');
	// pi looks these up as the plain spelling when nothing has the name as written.
	symlinkSync(file, join(allowed, 'a link'));
	symlinkSync(file, join(allowed, 'at 9\u202FAM.txt'));
	symlinkSync(file, join(allowed, 'it\u2019s'));
	assert.ok(await refused('read', file.replaceAll(' ', '\u00A0')), 'no-break spaces');
	assert.ok(await refused('read', pathToFileURL(file.replaceAll(' ', '\u00A0')).href), 'no-break spaces in a file URL');
	assert.ok(await refused('read', join(allowed, 'a\u3000link')), 'a wide space in a link');
	assert.ok(await refused('read', join(allowed, 'at 9 AM.txt')), 'a plain space before AM');
	assert.ok(await refused('read', join(allowed, "it's")), 'a plain apostrophe');
	assert.ok(await refused('read', join(root, 'config.later')), 'a pattern');
	assert.ok(!(await refused('read', join(root, 'config'))), 'beside a pattern');
	assert.ok(await refused('read', 'file://%zz'), 'a file URL that names no path');
	assert.ok(await refused('grep', root), 'a grep of its parent');
	assert.ok(await refused('find', root), 'a find over its parent: it walks into it');
	assert.ok(!(await refused('ls', root)), 'a listing of its parent');
	assert.ok(!(await refused('grep', allowed)), 'a grep beside it');
	assert.ok(!(await refused('read', join(allowed, 'none', 'x'))), "a file that isn't there");
});
