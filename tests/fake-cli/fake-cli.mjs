#!/usr/bin/env node
// A stand-in agent CLI for the terminal tests (never the real one): prints its arguments, then reads lines in raw
// mode like a TUI. `bell` rings the bell, `alt` switches to the alternate screen, anything else is answered. It
// reports each resize. `propose <title>` calls Anvil's `propose_issue` the way a New issue session's CLI does (its MCP
// entry in Anvil's CLI directory, the token and session from its environment) and prints the answer. In a goal setup
// session, `interview`, `facts` and `plan <file>` call `propose_interview`, `propose_facts` and `propose_plan` (the
// plan read from <file> in its folder). In a group session, `status`, `step <id>`, `deviation <text>`, `finish <notes>`
// and `verdicts <report>` call group_status, complete_step, record_deviation, finish_group and record_verdicts; `gate`
// calls final_gate.
// `itsaplan <json>` calls propose_itsaplan with those arguments, in any session; `tool <name> <json>` calls any tool; `make
// <file>` writes a file and
// `commit <message>` commits everything, as the agent's work. `exitplan <plan>` leaves plan mode as Claude Code does:
// it runs the PreToolUse hook Anvil installed for ExitPlanMode and prints its decision. `exit` exits. Started as a
// review session (its brief opens with the reviewer skill), it records the fake pi's sample review at once, with
// APPROVE for each of the group's facts, as a reviewer that read the diff would. Started as a plan council (its skill
// first in the brief), it reports one challenge per `CHALLENGE: <text>` line of the plan, none without one.
import { execFileSync, spawn } from 'node:child_process';
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';

// As Claude Code does in its config directory: the conversation in `projects/<cwd>/<session>.jsonl`, with a top-level
// ISO timestamp on every entry (as Claude Code and pi write them) and the session id from `--session-id` or `--resume`.
const args = process.argv.slice(2);
const sessionId = (() => {
	for (const flag of ['--session-id', '--resume']) {
		const at = args.indexOf(flag);
		if (at >= 0 && args[at + 1]) return args[at + 1];
	}
	return '';
})();
function transcript(role, text, atMs = Date.now()) {
	if (!process.env.CLAUDE_CONFIG_DIR || !sessionId) return;
	const dir = `${process.env.CLAUDE_CONFIG_DIR}/projects/fake`;
	mkdirSync(dir, { recursive: true });
	const entry = {
		type: role,
		timestamp: new Date(atMs).toISOString(),
		message: { role, content: [{ type: 'text', text }] }
	};
	appendFileSync(`${dir}/${sessionId}.jsonl`, JSON.stringify(entry) + '\n');
}
const brief = args.includes('--') ? args[args.length - 1] : '';
const review =
	brief.startsWith('Use the reviewer skill') ||
	args.includes('--resume') ||
	(process.env.FAKE_CLI_REVIEW_HOLD === '1' && !args.includes('--'));
const silentReview = process.env.FAKE_CLI_SILENT_REVIEW === '1' && review;
// A held review prints its argv up to its brief (which would scroll the flags off the screen) but never records one, so
// a stop-and-resume can observe the new argv.
const heldReview = process.env.FAKE_CLI_REVIEW_HOLD === '1' && review;
// A silent review prints nothing at all, so its terminal output activity does not look like model streaming.
const shownArgs = heldReview && args.includes('--') ? args.slice(0, args.indexOf('--')) : args;
if (!silentReview) process.stdout.write(`argv:${shownArgs.join('|')}\r\nready\r\n`);
if (args.includes('--')) {
	// A review's stale initial prompt (`FAKE_CLI_STALE_MS`) lets a stall test skip real stall minutes.
	const stale = brief.startsWith('Use the reviewer skill') ? Number(process.env.FAKE_CLI_STALE_MS || 0) : 0;
	transcript('user', brief, Date.now() - (stale > 0 ? stale : 0));
}

// As Claude Code and pi do: start the MCP server Anvil configured (its relay to Anvil's socket) and speak MCP on its
// stdio, with `${VAR}` in its `env` expanded from this process's environment.
async function call(name, args) {
	// An ordinary session's server comes in `--mcp-config <file>`; a purpose session's is in its config directory. As
	// Claude Code does, every `--mcp-config` (a file, or the JSON itself: a plan session's research servers) adds to it.
	const dir = process.env.CLAUDE_CONFIG_DIR ?? process.env.PI_CODING_AGENT_DIR;
	const configs = process.argv.flatMap((a, i) => (process.argv[i - 1] === '--mcp-config' ? [a] : []));
	if (dir) configs.push(process.env.CLAUDE_CONFIG_DIR ? `${dir}/.claude.json` : `${dir}/mcp.json`);
	if (!process.env.ANVIL_MCP_TOKEN) return 'no anvil mcp';
	const anvil = configs
		.map((c) => (c.startsWith('{') ? JSON.parse(c) : existsSync(c) ? JSON.parse(readFileSync(c, 'utf8')) : {}))
		.map((c) => c.mcpServers?.anvil)
		.find(Boolean);
	if (!anvil) return 'no anvil mcp';
	const { command, args: argv = [], env = {} } = anvil;
	const expanded = Object.fromEntries(
		Object.entries(env).map(([k, v]) => [k, v.replace(/\$\{(\w+)\}/g, (_, n) => process.env[n] ?? '')])
	);
	const relay = spawn(command, argv, { env: { ...process.env, ...expanded } });
	relay.stdin.write(
		JSON.stringify({
			jsonrpc: '2.0',
			id: 1,
			method: 'tools/call',
			params: {
				name,
				arguments: args,
				_meta: { 'io.modelcontextprotocol/protocolVersion': '2026-07-28', 'io.modelcontextprotocol/clientCapabilities': {} }
			}
		}) + '\n'
	);
	let out = '';
	let err = '';
	relay.stderr.on('data', (d) => (err += d));
	return await new Promise((resolve) => {
		relay.stdout.on('data', (d) => {
			out += d;
			const end = out.indexOf('\n');
			if (end < 0) return;
			relay.stdin.end();
			const r = JSON.parse(out.slice(0, end));
			resolve(r.result?.content?.[0]?.text ?? r.error?.message ?? '');
		});
		relay.on('close', (code) => resolve(err.trim() || `relay exited ${code}`));
	});
}

const propose = (title) =>
	call('propose_issue', { title, body: 'Reviews of big PRs are slow on the Changes tab.\n\nDone when a 2,000 line diff scrolls smoothly.' });
const interview = () =>
	call('propose_interview', {
		// Four questions: past three, the last says why the code can't answer it.
		questions: [
			{ id: 'scope', prompt: 'Which diffs?', options: [{ id: 'big', label: 'Big ones only' }, { id: 'all', label: 'All of them' }], recommended: ['big'] },
			...['Which tab?', 'How fast?'].map((prompt, i) => ({ id: `q${i + 2}`, prompt, options: [{ id: 'yes', label: 'Yes' }], recommended: ['yes'] })),
			{ id: 'q4', prompt: 'Which teams?', options: [{ id: 'all', label: 'All' }], recommended: ['all'], reason: 'Only the reader knows who reviews big diffs.' }
		]
	});
const facts = () =>
	call('propose_facts', {
		facts: [
			{ id: '1', text: 'A 2,000 line diff scrolls smoothly.', automated: true, test: 'e2e/diff.spec.ts › a 2,000 line diff scrolls smoothly' },
			{ id: '2', text: 'The reader sees a progress bar while it loads.', automated: false, test: 'checked by hand' }
		]
	});
if (brief.startsWith('Use the reviewer skill') && !silentReview && !heldReview) {
	const reply = readFileSync(new URL('../fake-pi/review-reply.txt', import.meta.url), 'utf8');
	const output = JSON.parse(reply.split('<anvil-review:{NONCE}>')[1].split('</anvil-review:{NONCE}>')[0].replaceAll('{CWD}', process.cwd()));
	const facts = (brief.split("## The group's facts\n\n")[1] ?? '')
		.split('\n\n')[0]
		.split('\n')
		.filter((l) => l.startsWith('- ') && l.includes(': '))
		.map((l) => ({ id: l.slice(2, l.indexOf(': ')), verdict: 'APPROVE', evidence: 'Its test.' }));
	void call('record_review', { output, facts }).then((a) => process.stdout.write(`review: ${a.replaceAll('\n', '\r\n')}\r\n`));
}
if (brief.startsWith('Use the council skill')) {
	const challenges = [...brief.matchAll(/^CHALLENGE: (.+)$/gm)].map((m) => m[1]);
	void call('record_council', { challenges }).then((a) => process.stdout.write(`council: ${a.replaceAll('\n', '\r\n')}\r\n`));
}
process.stdin.setRawMode(true);
process.stdout.on('resize', () => process.stdout.write(`size:${process.stdout.columns}x${process.stdout.rows}\r\n`));
let line = '';
process.stdin.on('data', (chunk) => {
	for (const ch of chunk.toString()) {
		if (ch === '\x03') process.exit(0);
		// Ctrl+L repaints, as Claude Code's does (Anvil sends it when a view attaches): it is never part of the line.
		if (ch === '\x0c') continue;
		// ESC CR is a new line in the prompt, as in Claude Code and pi (Shift+Enter in Anvil's terminal): not a submit.
		if (ch === '\r' && line.endsWith('\x1b')) {
			line = `${line.slice(0, -1)}\n`;
			process.stdout.write('⏎');
			continue;
		}
		if (ch !== '\r') {
			line += ch;
			if (ch !== '\x1b') process.stdout.write(ch);
			continue;
		}
		process.stdout.write('\r\n');
		if (line === 'bell') process.stdout.write('\x07rang\r\n');
		else if (line === 'exit') process.exit(0);
		// As Claude Code copies: it asks its terminal to.
		else if (line.startsWith('copy ')) process.stdout.write(`\x1b]52;c;${Buffer.from(line.slice(5)).toString('base64')}\x07copied\r\n`);
		else if (line === 'alt') {
			process.stdout.write('\x1b[?1049h\x1b[HALT SCREEN\r\n');
			// As Claude Code does: hung up on, it leaves the alternate screen, which clears what it showed.
			process.once('SIGHUP', () => process.stdout.write('\x1b[?1049l\x1b[H\x1b[2J', () => process.exit(0)));
		}
		else if (line.startsWith('exitplan ')) {
			// Claude Code's hook: the command from its settings, the tool call on stdin, the decision on stdout.
			const pre = JSON.parse(readFileSync(`${process.env.CLAUDE_CONFIG_DIR}/settings.json`, 'utf8')).hooks.PreToolUse;
			const { command } = pre.find((h) => h.matcher === 'ExitPlanMode').hooks[0];
			const hook = spawn('sh', ['-c', command]);
			hook.stdin.end(JSON.stringify({ tool_name: 'ExitPlanMode', tool_input: { plan: line.slice(9) } }));
			let out = '';
			hook.stdout.on('data', (d) => (out += d));
			hook.on('close', () => {
				const h = JSON.parse(out || '{}').hookSpecificOutput ?? {};
				process.stdout.write(`plan: ${h.permissionDecision ?? 'no gate'} ${(h.permissionDecisionReason ?? '').replaceAll('\n', ' ')}\r\n`);
			});
			process.stdout.write('plan waiting\r\n');
		} else if (line === 'posttool') {
			// Claude Code after a tool: the PostToolUse hook from its settings (`--settings` for an ordinary session,
			// its config directory for a purpose one), whose context goes to the model; here, to the screen.
			const given = process.argv.indexOf('--settings');
			const file = given >= 0 ? process.argv[given + 1] : `${process.env.CLAUDE_CONFIG_DIR}/settings.json`;
			const { command } = JSON.parse(readFileSync(file, 'utf8')).hooks.PostToolUse[0].hooks[0];
			const hook = spawn('sh', ['-c', command]);
			hook.stdin.end(JSON.stringify({ hook_event_name: 'PostToolUse', tool_name: 'Bash' }));
			let out = '';
			hook.stdout.on('data', (d) => (out += d));
			hook.on('close', () => {
				const context = JSON.parse(out || '{}').hookSpecificOutput?.additionalContext;
				process.stdout.write(`context: ${context ? context.replaceAll('\n', ' ') : 'none'}\r\n`);
			});
		} else if (line.startsWith('make ')) {
			writeFileSync(line.slice(5), 'made\n');
			process.stdout.write('made\r\n');
		} else if (line.startsWith('commit ')) {
			execFileSync('git', ['add', '-A']);
			execFileSync('git', ['commit', '-qm', line.slice(7)]);
			process.stdout.write('committed\r\n');
		} else if (line === 'status' || line === 'gate' || line.startsWith('step ') || line.startsWith('deviation ') || line.startsWith('finish ') || line.startsWith('verdicts ')) {
			const [name, args] =
				line === 'status'
					? ['group_status', {}]
					: line === 'gate'
						? ['final_gate', {}]
					: line.startsWith('step ')
						? ['complete_step', { id: line.slice(5) }]
						: line.startsWith('deviation ')
							? ['record_deviation', { text: line.slice(10) }]
							: line.startsWith('verdicts ')
								? ['record_verdicts', { report: line.slice(9) }]
								: ['finish_group', { notes: line.slice(7) }];
			void call(name, args).then(
				(a) => process.stdout.write(`answer: ${a.replaceAll('\n', '\r\n')}\r\n`),
				(e) => process.stdout.write(`answer error: ${e}\r\n`)
			);
		} else if (line.startsWith('tool ')) {
			// `tool <name> <json>`: any of Anvil's tools, with those arguments.
			const rest = line.slice(5);
			const space = rest.indexOf(' ');
			void call(rest.slice(0, space), JSON.parse(rest.slice(space + 1))).then(
				(a) => process.stdout.write(`answer: ${a.replaceAll('\n', '\r\n')}\r\n`),
				(e) => process.stdout.write(`answer error: ${e}\r\n`)
			);
		} else if (line.startsWith('itsaplan ')) {
			process.stdout.write('asked, waiting\r\n');
			void call('propose_itsaplan', JSON.parse(line.slice(9))).then(
				(a) => process.stdout.write(`answer: ${a.replaceAll('\n', '\r\n')}\r\n`),
				(e) => process.stdout.write(`answer error: ${e}\r\n`)
			);
		} else if (line.startsWith('propose ') || line === 'interview' || line === 'facts' || line.startsWith('plan ')) {
			let asked;
			if (line.startsWith('propose ')) {
				transcript('assistant', `I propose: ${line.slice(8)}`);
				asked = propose(line.slice(8));
			} else if (line === 'interview') asked = interview();
			else if (line === 'facts') asked = facts();
			else asked = call('propose_plan', { markdown: readFileSync(line.slice(5), 'utf8') });
			process.stdout.write('proposed, waiting\r\n');
			void asked.then(
				(a) => process.stdout.write(`answer: ${a.replaceAll('\n', '\r\n')}\r\n`),
				(e) => process.stdout.write(`answer error: ${e}\r\n`)
			);
		}
		else {
			transcript('user', line);
			if (!silentReview) process.stdout.write(`you said: ${line.replaceAll('\n', '⏎')}\r\n`);
		}
		line = '';
	}
});
