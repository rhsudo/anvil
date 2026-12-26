#!/usr/bin/env node
// Stands in for the `tailscale` program: no test, demo or agent runs the real one. It keeps everything beside itself,
// so a test copies it into a folder of its own:
//   calls.log    every call's arguments, one JSON list a line
//   status.json  what `status --json` answers
//   serve.json   the serve configuration, which `serve` reads and changes as the real one does (none: null)
//   fail.json    [part of the arguments, what to say]: a call holding that part fails, and changes nothing
//   hold         while it is there, a call to an address waits, as the first one does for its certificate
import { appendFileSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { get } from 'node:http';
import { dirname, join } from 'node:path';

const args = process.argv.slice(2);
const beside = (name) => join(dirname(process.argv[1]), name);
const read = (name) => (existsSync(beside(name)) ? JSON.parse(readFileSync(beside(name), 'utf8')) : null);
const fail = (said) => {
	console.error(said);
	process.exit(1);
};

appendFileSync(beside('calls.log'), JSON.stringify(args) + '\n');
const [part, said] = read('fail.json') ?? [];
if (part && args.join(' ').includes(part)) fail(said);

const config = read('serve.json');
const name = (read('status.json')?.Self?.DNSName ?? '').replace(/\.$/, '');
const port = args.find((a) => a.startsWith('--https='))?.slice('--https='.length);
const key = `${name}:${port}`;

if (args[0] === 'status') console.log(JSON.stringify(read('status.json')));
else if (args[0] === 'serve' && args[1] === 'status') console.log(JSON.stringify(config));
else if (args[0] === 'serve' && args.at(-1) === 'off') {
	const path = args.find((a) => a.startsWith('--set-path='))?.slice('--set-path='.length);
	const pages = config?.Web?.[key]?.Handlers;
	if (!pages?.[path]) fail('error: handler does not exist');
	delete pages[path];
	if (Object.keys(pages).length === 0) {
		delete config.Web[key];
		delete config.TCP[port];
	}
	writeFileSync(beside('serve.json'), JSON.stringify(config));
} else if (args[0] === 'serve' && args[1] === '--bg') {
	const next = config ?? {};
	(next.TCP ??= {})[port] = { HTTPS: true };
	((next.Web ??= {})[key] ??= { Handlers: {} }).Handlers['/'] = { Proxy: args.at(-1) };
	writeFileSync(beside('serve.json'), JSON.stringify(next));
} else if (args[0] === 'call') {
	// Not Tailscale's: the first HTTPS call to a made-up name, passed on as Tailscale passes a browser's.
	while (existsSync(beside('hold'))) await new Promise((r) => setTimeout(r, 20));
	const url = new URL(args[1]);
	const target = config?.Web?.[`${url.hostname}:${url.port || 443}`]?.Handlers?.['/']?.Proxy;
	if (!target) fail(`nothing is at ${url}`);
	const answer = await new Promise((done, failed) => get(target, { headers: { host: url.host, 'x-forwarded-proto': 'https' } }, done).on('error', failed));
	if (!('x-anvil-sign-in' in answer.headers)) fail(`${url} answers ${answer.statusCode}, not Anvil`);
	answer.resume();
} else fail(`fake tailscale: unknown command ${args.join(' ')}`);
