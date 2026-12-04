#!/usr/bin/env node
// A stand-in agent CLI for the terminal tests (never the real one): prints its arguments, then reads lines in raw
// mode like a TUI. `bell` rings the bell, `alt` switches to the alternate screen, anything else is answered. It
// reports each resize.
process.stdout.write(`argv:${process.argv.slice(2).join('|')}\r\nready\r\n`);
process.stdin.setRawMode(true);
process.stdout.on('resize', () => process.stdout.write(`size:${process.stdout.columns}x${process.stdout.rows}\r\n`));
let line = '';
process.stdin.on('data', (chunk) => {
	for (const ch of chunk.toString()) {
		if (ch === '\x03') process.exit(0);
		if (ch !== '\r') {
			line += ch;
			process.stdout.write(ch);
			continue;
		}
		process.stdout.write('\r\n');
		if (line === 'bell') process.stdout.write('\x07rang\r\n');
		else if (line === 'alt') process.stdout.write('\x1b[?1049h\x1b[HALT SCREEN\r\n');
		else process.stdout.write(`you said: ${line}\r\n`);
		line = '';
	}
});
