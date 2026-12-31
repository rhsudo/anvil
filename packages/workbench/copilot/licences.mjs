// The licences of the packages in Copilot's build (scripts/build-copilot.sh): every one that isn't only for development,
// every one a bundle took code from (dist/meta/*.json, esbuild's own list), and those the archive copies whole (the
// arguments after the source). Fails when one is missing or not
// permissive; writes their texts to ThirdPartyNotices.txt, and prints the list for THIRD_PARTY_NOTICES.md.
import { existsSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const PERMISSIVE = new Set(['MIT', 'MIT-0', 'ISC', '0BSD', 'BSD-2-Clause', 'BSD-3-Clause', 'Apache-2.0', 'BlueOak-1.0.0', 'Python-2.0', 'Unlicense', 'CC0-1.0']);
/** An SPDX expression: any side of an OR, every side of an AND. */
const permissive = (licence) =>
	licence.replace(/[()]/g, '').split(' OR ').some((any) => any.split(' AND ').every((one) => PERMISSIVE.has(one.trim())));

const [src, ...copied] = process.argv.slice(2);
const json = (path) => JSON.parse(readFileSync(join(src, path), 'utf8'));
const { packages } = json('package-lock.json');
const bundled = new Set([...copied, ...Object.keys(packages).filter((path) => path && !packages[path].dev && existsSync(join(src, path, 'package.json')))]);
for (const file of readdirSync(join(src, 'dist/meta'))) {
	for (const input of Object.keys(json(join('dist/meta', file)).inputs)) {
		const path = /^(.*node_modules\/(?:@[^/]+\/)?[^/]+)\//.exec(input)?.[1];
		if (path) bundled.add(path);
	}
}
rmSync(join(src, 'dist/meta'), { recursive: true });

const refused = [];
const list = new Map();
for (const path of [...bundled].sort()) {
	const own = json(join(path, 'package.json'));
	const said = packages[path]?.license ?? own.license ?? own.licenses?.map((l) => l.type).join(' OR ');
	const licence = typeof said === 'string' ? said : said?.type;
	const name = `${own.name}@${own.version}`;
	if (!licence) refused.push(`${name}: no licence named`);
	else if (!permissive(licence)) refused.push(`${name}: ${licence}`);
	const texts = readdirSync(join(src, path), { withFileTypes: true })
		.filter((f) => f.isFile() && /^(licen[cs]e|notice|copying|thirdparty)/i.test(f.name) && !/\.(js|ts)$/.test(f.name))
		.map((f) => f.name);
	list.set(name, { licence, text: texts.map((f) => readFileSync(join(src, path, f), 'utf8').trim()).join('\n\n') });
}
if (refused.length) {
	console.error(`Copilot's build stops: packages without a permissive licence:\n${refused.join('\n')}`);
	process.exit(1);
}
writeFileSync(
	join(src, 'ThirdPartyNotices.txt'),
	[...list].map(([name, { licence, text }]) => `${name} (${licence})\n\n${text}\n`).join(`\n${'-'.repeat(80)}\n\n`)
);
for (const [name, { licence }] of list) console.log(`licence ${name} ${licence}`);
