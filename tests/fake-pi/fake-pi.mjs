#!/usr/bin/env node
// A stand-in for `pi --mode rpc` in tests: answers the commands Anvil sends and replays a recorded transcript
// (crates/core/tests/data/pi/) as each reply. Never the real pi. As pi does, it keeps the conversation in a session
// file (`--session-dir`/`--session-id`), returns it from `get_messages`, and queues a message sent while it answers
// (`streamingBehavior` "steer" or "followUp"), taking it in before the run settles. Environment:
//   FAKE_PI_LOG         append {pid, argv, cwd, deny (ANVIL_DENY_BASH)} here on start
//   FAKE_PI_TRANSCRIPT  the transcript to replay (default: plain.jsonl)
//   FAKE_PI_DELAY_MS    pause between replayed events (a slow reply, for Stop); a prompt's `slow-reply:<ms>` too
//   FAKE_PI_START_FAIL  print this on stderr and exit 1 before answering
//   FAKE_PI_REJECT      refuse every prompt with this error
//   FAKE_PI_SILENT      read commands, answer none (a pi that hangs)
//   FAKE_PI_REPLIES     the answers to a guide, briefing, AI review or picture prompt (one with an `<anvil-guide:id>`,
//                       `<anvil-briefing:id>`, `<anvil-review:id>` or `<anvil-picture:id>` marker; default: the sample
//                       guide-reply.txt, briefing-reply.txt, review-reply.txt, picture-reply.txt or, for a picture's
//                       critic, picture-review-reply.txt here), `{NONCE}` replaced by the id and `{CWD}` by
//                       the folder pi runs in: separated by a line `=====`, the first, or one per prompt in
//                       order across runs when FAKE_PI_REPLIES_N names a file to count in (the last repeats)
//   FAKE_PI_PROMPTS     append {pid, prompt} here for each prompt
// A guide, briefing, review or picture prompt with `long-reply:<chars>` first streams that much thinking: numbered pieces
// of 10 characters, a thousand at a time.
// A message containing "exit 1" makes it print to stderr and exit 1 mid-reply; one containing "slowly" replays slowly;
// one containing "replay-tool" replays the recorded tool.jsonl (thinking, a tool call, a Markdown answer), a Pair
// child's too. A Pair child's scripted calls show as tool calls, as pi shows its extension's tools.
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { connect } from 'node:net';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const argv = process.argv.slice(2);
const arg = (name) => {
	const i = argv.indexOf(name);
	return i < 0 ? undefined : argv[i + 1];
};
if (process.env.FAKE_PI_LOG) appendFileSync(process.env.FAKE_PI_LOG, JSON.stringify({ pid: process.pid, argv, cwd: process.cwd(), deny: process.env.ANVIL_DENY_BASH ?? '', pair: Boolean(process.env.ANVIL_PAIR_TOKEN), mcp: Boolean(process.env.ANVIL_MCP_TOKEN), session: process.env.ANVIL_SESSION ?? '' }) + '\n');
if (argv.includes('--version')) {
	console.log('1.7.0');
	process.exit(0);
}
if (process.env.FAKE_PI_START_FAIL) {
	process.stderr.write(process.env.FAKE_PI_START_FAIL + '\n');
	process.exit(1);
}

const transcript = process.env.FAKE_PI_TRANSCRIPT ?? join(here, '../../crates/core/tests/data/pi/plain.jsonl');
const send = (record) => process.stdout.write(JSON.stringify(record) + '\n');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** A recorded reply: what pi emits after it takes in the user's message, up to the end of the run. */
function recorded(file) {
	const records = readFileSync(file, 'utf8')
		.trim()
		.split('\n')
		.map((l) => JSON.parse(l))
		.filter((r) => r.type !== 'response');
	const userEnd = records.findIndex((r) => r.type === 'message_end' && r.message.role === 'user');
	const end = records.findIndex((r) => r.type === 'agent_end');
	return records.slice(userEnd + 1, end);
}
const reply = recorded(transcript);

// The saved session: one message per line.
const sessionDir = arg('--session-dir');
const sessionId = arg('--session-id');
// `--session <file>` reopens a saved session by its path, as pi does.
const session = arg('--session') ?? (sessionDir && sessionId ? join(sessionDir, `${sessionId}.jsonl`) : undefined);
const messages = session && existsSync(session) ? readFileSync(session, 'utf8').trim().split('\n').filter(Boolean).map((l) => JSON.parse(l)) : [];
function keep(message) {
	messages.push(message);
	if (!session) return;
	mkdirSync(dirname(session), { recursive: true });
	appendFileSync(session, JSON.stringify(message) + '\n');
}

let running = false;
const queue = { steering: [], followUp: [] };

const MARKER = /<anvil-(guide|briefing|review|picture|overview):([0-9a-z]+)>/;

/** The next scripted answer, with the prompt's marker id filled in. */
function scripted(prompt) {
	const [, tag, nonce] = MARKER.exec(prompt);
	// A picture's critic is sent {"illustration", "source"}; its writer {"brief", "source"}.
	const sample = tag === 'picture' && prompt.startsWith('{"illustration"') ? 'picture-review' : tag;
	const file = process.env.FAKE_PI_REPLIES ?? join(here, `${sample}-reply.txt`);
	const replies = readFileSync(file, 'utf8').split('\n=====\n');
	const counter = process.env.FAKE_PI_REPLIES_N;
	const n = counter && existsSync(counter) ? Number(readFileSync(counter, 'utf8')) : 0;
	if (counter) writeFileSync(counter, String(n + 1));
	// An overview's reply names the report's first issue key.
	const ref = /\b[A-Z][A-Z0-9]*-\d+\b/.exec(prompt.split('The report:')[1] ?? '')?.[0] ?? '';
	return replies[Math.min(n, replies.length - 1)]
		.replaceAll('{NONCE}', nonce)
		.replaceAll('{CWD}', process.cwd())
		.replaceAll('{REF}', ref);
}

/** A reply as pi streams it: one text block, then the message. */
function textReply(text) {
	const message = { role: 'assistant', content: [{ type: 'text', text }], stopReason: 'stop' };
	return [
		{ type: 'message_start', message: { role: 'assistant', content: [] } },
		{ type: 'message_update', assistantMessageEvent: { type: 'text_delta', contentIndex: 0, delta: text }, message },
		{ type: 'message_update', assistantMessageEvent: { type: 'text_end', contentIndex: 0, content: text }, message },
		{ type: 'message_end', message }
	];
}

/** A Pair child's scripted answer and tool calls, indexed like `scripted` by FAKE_PI_REPLIES_N. */
function pairScript() {
	const counter = process.env.FAKE_PI_REPLIES_N;
	const n = counter && existsSync(counter) ? Number(readFileSync(counter, 'utf8')) : 0;
	if (counter) writeFileSync(counter, String(n + 1));
	const replies = process.env.FAKE_PI_REPLIES
		? readFileSync(process.env.FAKE_PI_REPLIES, 'utf8').split('\n=====\n')
		: ['Pair answer.'];
	const answer = replies[Math.min(n, replies.length - 1)].replaceAll('{CWD}', process.cwd());
	let calls = [];
	if (process.env.FAKE_PI_PAIR_CALLS) {
		const chunks = readFileSync(process.env.FAKE_PI_PAIR_CALLS, 'utf8').split('\n=====\n');
		const raw = chunks[Math.min(n, chunks.length - 1)].trim();
		if (raw) {
			const parsed = JSON.parse(raw);
			calls = Array.isArray(parsed) ? parsed : [parsed];
		}
	}
	return { answer, calls };
}

/** One Pair tool call over Anvil's socket, as anvil-pair.ts sends it; the token stays in the hello only. */
function pairAsk(tool, args) {
	return new Promise((resolve) => {
		const token = process.env.ANVIL_PAIR_TOKEN;
		const session = process.env.ANVIL_SESSION;
		const socket = process.env.ANVIL_PAIR_SOCKET;
		if (!token || !session || !socket) {
			resolve({ error: 'Pair environment is incomplete' });
			return;
		}
		const s = connect(socket, () => s.write(JSON.stringify({ kind: 'pair', token, session, input: { tool, args } }) + '\n'));
		let text = '';
		s.setEncoding('utf8');
		s.on('data', (chunk) => {
			text += chunk;
			const end = text.indexOf('\n');
			if (end < 0) return;
			s.end();
			try {
				resolve(JSON.parse(text.slice(0, end)));
			} catch (e) {
				resolve({ error: String(e) });
			}
		});
		s.on('error', (e) => resolve({ error: String(e) }));
		s.on('close', () => resolve({ error: 'Anvil closed the connection' }));
	});
}

async function takeIn(text, delay) {
	const message = { role: 'user', content: [{ type: 'text', text }] };
	send({ type: 'message_start', message });
	send({ type: 'message_end', message });
	keep(message);
	if (process.env.FAKE_PI_PROMPTS) appendFileSync(process.env.FAKE_PI_PROMPTS, JSON.stringify({ pid: process.pid, prompt: text }) + '\n');
	// Before the scripted answers, so a guide or review whose PR says "exit 1" fails too.
	if (text.includes('exit 1')) {
		await sleep(50);
		process.stderr.write('model endpoint refused the request\n');
		process.exit(1);
	}
	// A long run as a real one goes: five tool steps, a 40 KB result, then a long Markdown answer after much thinking.
	if (text.includes('replay-long')) {
		const upd = (assistantMessageEvent) => send({ type: 'message_update', assistantMessageEvent });
		const say = async (kind, t) => { for (let i = 0; i < t.length; i += 20) { upd({ type: `${kind}_delta`, contentIndex: 0, delta: t.slice(i, i + 20) }); await sleep(8); } };
		const think = (n) => 'Weighing what the page says about it. '.repeat(Math.ceil(n / 38)).slice(0, n);
		for (const [i, size] of [2188, 8101, 7873, 3144, 40045].entries()) {
			const toolCall = { type: 'toolCall', id: `c${i}`, name: i % 2 ? 'web_fetch' : 'web_search', arguments: { url: `https://example.org/${i}` } };
			const thinking = think(400);
			await say('thinking', thinking);
			upd({ type: 'toolcall_end', contentIndex: 1, toolCall });
			const m = { role: 'assistant', content: [{ type: 'thinking', thinking }, toolCall], stopReason: 'toolUse' };
			send({ type: 'message_end', message: m }); keep(m);
			const result = 'page text '.repeat(size / 10);
			send({ type: 'tool_execution_end', toolCallId: toolCall.id, toolName: toolCall.name, result: { content: [{ type: 'text', text: result }] }, isError: false });
			const r = { role: 'toolResult', toolCallId: toolCall.id, content: [{ type: 'text', text: result }] };
			send({ type: 'message_end', message: r }); keep(r);
			await sleep(150);
		}
		const thinking = think(1749);
		await say('thinking', thinking);
		const answer = '**First.** Opening words.\n\n' + Array.from({ length: 9 }, (_, i) => `**Point ${i}** ([page ${i}](https://example.org/${i}), fetched): ${'some words about it and more of them; '.repeat(5)}`).join('\n\n') + '\n\nThe very **last** words.';
		await say('text', answer);
		await sleep(2000);
		upd({ type: 'text_end', contentIndex: 1, content: answer });
		const m = { role: 'assistant', content: [{ type: 'thinking', thinking }, { type: 'text', text: answer }], stopReason: 'stop' };
		send({ type: 'message_end', message: m }); keep(m);
		return;
	}
	if (process.env.ANVIL_PAIR_TOKEN && !text.includes('replay-tool')) {
		const { answer, calls } = pairScript();
		for (const [i, call] of calls.entries()) {
			const id = `pair-call-${i}`;
			const toolCall = { type: 'toolCall', id, name: call.tool, arguments: call.args ?? {} };
			send({ type: 'message_update', assistantMessageEvent: { type: 'toolcall_end', contentIndex: 0, toolCall } });
			const reply = await pairAsk(call.tool, call.args ?? {});
			const result = typeof reply.text === 'string' ? reply.text : String(reply.error ?? '');
			send({ type: 'tool_execution_end', toolCallId: id, toolName: call.tool, result: { content: [{ type: 'text', text: result }] }, isError: false });
			if (process.env.FAKE_PI_PAIR_LOG)
				appendFileSync(process.env.FAKE_PI_PAIR_LOG, JSON.stringify({ pid: process.pid, tool: call.tool, args: call.args ?? {}, result }) + '\n');
			if (delay) await sleep(delay);
		}
		const records = textReply(answer);
		for (const r of records) {
			if (delay) await sleep(delay);
			send(r);
		}
		keep(records[records.length - 1].message);
		return;
	}
	if (MARKER.test(text)) {
		const pieces = Number(/long-reply:(\d+)/.exec(text)?.[1] ?? 0) / 10;
		for (let i = 0; i < pieces; i++) {
			send({ type: 'message_update', assistantMessageEvent: { type: 'thinking_delta', contentIndex: 0, delta: `${String(i).padStart(9, '0')} ` } });
			if (i % 1000 === 999) await sleep(100);
		}
		const records = textReply(scripted(text));
		for (const r of records) {
			if (delay) await sleep(delay);
			send(r);
		}
		keep(records[records.length - 1].message);
		return;
	}
	for (const r of text.includes('replay-tool') ? recorded(join(here, '../../crates/core/tests/data/pi/tool.jsonl')) : reply) {
		if (delay) await sleep(delay);
		send(r);
		// pi saves each message as it ends.
		if (r.type === 'message_end') keep(r.message);
	}
}

async function run(text) {
	running = true;
	// Anvil runs pi with a cleared environment, so a server-level test slows a reply from inside the prompt instead
	// (`slow-reply:<ms>`, e.g. in an issue title the report carries).
	const asked = /slow-reply:(\d+)/.exec(text)?.[1];
	const delay = Number(process.env.FAKE_PI_DELAY_MS ?? asked ?? (text.includes('slowly') ? 50 : 0));
	send({ type: 'agent_start' });
	await takeIn(text, delay);
	// Steering is taken in before the run ends, follow-ups after it would have: both within this run here.
	while (queue.steering.length || queue.followUp.length) {
		const next = queue.steering.shift() ?? queue.followUp.shift();
		send({ type: 'queue_update', steering: [...queue.steering], followUp: [...queue.followUp] });
		await takeIn(next, delay);
	}
	running = false;
	send({ type: 'agent_end', messages, willRetry: false });
	send({ type: 'agent_settled', aborted: false });
}

let buffer = '';
process.stdin.on('data', (chunk) => {
	buffer += chunk;
	let nl;
	while ((nl = buffer.indexOf('\n')) >= 0) {
		const line = buffer.slice(0, nl);
		buffer = buffer.slice(nl + 1);
		if (!line.trim()) continue;
		const c = JSON.parse(line);
		if (process.env.FAKE_PI_SILENT) continue;
		const ok = (data) => send({ id: c.id, type: 'response', command: c.type, success: true, data });
		if (c.type === 'get_messages') ok({ messages: [{ role: 'system', content: '' }, ...messages] });
		else if (c.type === 'get_state') ok({ sessionId: sessionId ?? 'ephemeral', isStreaming: running });
		else if (c.type === 'prompt') {
			if (process.env.FAKE_PI_REJECT) send({ id: c.id, type: 'response', command: 'prompt', success: false, error: process.env.FAKE_PI_REJECT });
			else if (running) {
				if (!c.streamingBehavior) send({ id: c.id, type: 'response', command: 'prompt', success: false, error: 'Agent is streaming' });
				else {
					(c.streamingBehavior === 'followUp' ? queue.followUp : queue.steering).push(c.message);
					send({ type: 'queue_update', steering: [...queue.steering], followUp: [...queue.followUp] });
					ok({ disposition: 'queued' });
				}
			} else {
				ok({ disposition: 'started' });
				// Images (a picture's contact sheets) are only counted: the log says how many came with the prompt.
				if (process.env.FAKE_PI_PROMPTS && c.images?.length) appendFileSync(process.env.FAKE_PI_PROMPTS, JSON.stringify({ pid: process.pid, images: c.images.length }) + '\n');
				void run(c.message);
			}
		} else ok({});
	}
});
process.stdin.on('end', () => process.exit(0));
