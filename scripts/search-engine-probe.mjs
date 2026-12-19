#!/usr/bin/env node
// Probe candidate web search engines with plain HTTP GET requests and print how
// each one answers the reader's kinds of queries (Rust/TypeScript docs, compiler
// errors, library usage). It measures whether an engine answers, shows a captcha,
// refuses, rate-limits, returns an empty page or errors. No browser automation,
// no retries, no captcha solving, and no UA/IP rotation. Run it to re-measure the
// counts recorded in docs/search-engines.md.
//
// Usage: node scripts/search-engine-probe.mjs [--save]
//   --save  write the first `empty` response body of each such engine to
//           .scratch/search-probe/<engine>.html so changed markup can be told
//           apart from a truly empty page. Without --save the script writes nothing.
//
// The request recipes for Google, Bing, Brave, Google Scholar, Marginalia,
// RightDao, Stract and Yep are from metasearch2 0.2.4 (CC0-1.0,
// https://github.com/mat-1/metasearch2), src/engines/search/*.rs.
// DuckDuckGo, Mojeek and Startpage are plain requests of our own.

import { randomInt } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const HEADERS = {
  'User-Agent': 'Mozilla/5.0 (X11; Linux x86_64; rv:159.0) Gecko/20100101 Firefox/159.0',
  Accept: 'text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8',
  'Accept-Language': 'en-US,en;q=0.5',
  'Accept-Encoding': 'gzip, deflate, br, zstd',
};

const ENGINE_GAP_MS = 3000;
const REQUEST_TIMEOUT_MS = 15000;

const QUERIES = [
  'rust std vec documentation',
  'typescript handbook generics',
  'rust error E0499 cannot borrow as mutable more than once',
  'typescript error TS2345 argument of type',
  'rust reqwest post json example',
  'typescript zod parse example',
];

const OUTCOMES = ['answered', 'captcha', 'refused', 'rate-limited', 'empty', 'error'];

const CAPTCHA_MARKERS = [
  'captcha',
  'unusual traffic',
  'verify you are human',
  'verification required',
  'anubis',
  'challenge-platform',
  'cf-chl',
  'checking your browser',
  'verifying your request',
  'please wait while we verify',
  'wait a moment',
  'aggressive bot activity',
];

const RATE_LIMIT_MARKERS = ['too many requests', 'rate limit'];

const SAVE_DIR = join(process.cwd(), '.scratch', 'search-probe');

function urlWith(base, params) {
  const url = new URL(base);
  for (const [key, value] of params) url.searchParams.append(key, value);
  return url.toString();
}

function randomArcId() {
  const alphabet = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_';
  let out = '';
  for (let i = 0; i < 23; i++) out += alphabet[randomInt(alphabet.length)];
  return out;
}

// Generated once per run (metasearch2 rotates it once an hour; a run is shorter).
const GOOGLE_ARC_ID = randomArcId();

function googleAsync() {
  return `arc_id:srp_${GOOGLE_ARC_ID}_110,use_ac:true,_fmt:prog`;
}

function hasClassWord(body, word) {
  return new RegExp(`class\\s*=\\s*["'][^"']*\\b${word}\\b[^"']*["']`, 'i').test(body);
}

const ENGINES = [
  {
    name: 'google',
    buildUrl: (query) =>
      urlWith('https://www.google.com/search', [
        ['q', query],
        ['nfpr', '1'],
        ['filter', '0'],
        ['start', '0'],
        ['asearch', 'arc'],
        ['async', googleAsync()],
      ]),
    marker: (body) => /jscontroller\s*=\s*["']SC7lYd["']/i.test(body),
  },
  {
    name: 'bing',
    buildUrl: (query) =>
      urlWith('https://www.bing.com/search', [
        ['q', query],
        ['filters', 'rcrse:"1"'],
      ]),
    marker: (body) => body.includes('b_algo'),
  },
  {
    name: 'brave',
    buildUrl: (query) => urlWith('https://search.brave.com/search', [['q', query]]),
    marker: (body) => /data-pos\s*=/.test(body) && /snippet/.test(body),
  },
  {
    name: 'google-scholar',
    buildUrl: (query) =>
      urlWith('https://scholar.google.com/scholar', [
        ['hl', 'en'],
        ['as_sdt', '0,5'],
        ['q', query],
        ['btnG', ''],
      ]),
    marker: (body) => body.includes('gs_r'),
  },
  {
    name: 'marginalia',
    buildUrl: (query) =>
      urlWith('https://search.marginalia.nu/search', [
        ['query', query],
        ['profile', 'corpo'],
        ['js', 'default'],
        ['adtech', 'default'],
      ]),
    marker: (body) => body.includes('search-result'),
  },
  {
    name: 'rightdao',
    buildUrl: (query) => urlWith('https://rightdao.com/search', [['q', query]]),
    marker: (body) => hasClassWord(body, 'item') && hasClassWord(body, 'title'),
  },
  {
    name: 'stract',
    buildUrl: (query) =>
      urlWith('https://stract.com/search', [
        ['ss', 'false'],
        ['sr', 'N4IgNglg1gpgJiAXAbQLoBoRwgZ0rBFDEAIzAHsBjApNAXyA'],
        ['q', query],
        ['optic', ''],
      ]),
    marker: (body) => body.includes('snippet-text'),
  },
  {
    name: 'yep',
    buildUrl: (query) =>
      urlWith('https://api.yep.com/fs/2/search', [
        ['client', 'web'],
        ['gl', 'all'],
        ['no_correct', 'true'],
        ['q', query],
        ['safeSearch', 'off'],
        ['type', 'web'],
      ]),
    marker: (body) => {
      try {
        const data = JSON.parse(body);
        return (
          Array.isArray(data) &&
          data[0] === 'Ok' &&
          data[1] !== null &&
          typeof data[1] === 'object' &&
          Array.isArray(data[1].results) &&
          data[1].results.length > 0
        );
      } catch {
        return false;
      }
    },
  },
  {
    name: 'duckduckgo',
    buildUrl: (query) => urlWith('https://html.duckduckgo.com/html/', [['q', query]]),
    marker: (body) => body.includes('result__a') || body.includes('result__snippet'),
  },
  {
    name: 'mojeek',
    buildUrl: (query) => urlWith('https://www.mojeek.com/search', [['q', query]]),
    marker: (body) => body.includes('results-standard') || hasClassWord(body, 'ob'),
  },
  {
    name: 'startpage',
    buildUrl: (query) => urlWith('https://www.startpage.com/sp/search', [['query', query]]),
    marker: (body) =>
      body.includes('w-gl__result') ||
      body.includes('result-link') ||
      body.includes('result-title'),
  },
];

function classify(body, status, finalUrl, retryAfter, marker) {
  const lowerBody = body.toLowerCase();
  const lowerUrl = finalUrl.toLowerCase();

  const hasCaptcha = CAPTCHA_MARKERS.some(
    (mark) => lowerBody.includes(mark) || lowerUrl.includes(mark),
  );
  if (hasCaptcha) return 'captcha';

  const hasRateLimitBody = RATE_LIMIT_MARKERS.some((mark) => lowerBody.includes(mark));
  if (status === 429) return 'rate-limited';
  if (status === 503 && (retryAfter !== null || hasRateLimitBody)) return 'rate-limited';

  if (status < 200 || status >= 300) return 'refused';

  if (status === 200) {
    if (marker(body)) return 'answered';
    return 'empty';
  }
  return 'refused';
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function askEngine(engine, saveEmpty) {
  const rows = [];
  let firstEmptyBody = null;

  for (let i = 0; i < QUERIES.length; i++) {
    const query = QUERIES[i];
    if (i > 0) await sleep(ENGINE_GAP_MS);

    const url = engine.buildUrl(query);
    let outcome;
    let detail;
    try {
      const res = await fetch(url, {
        method: 'GET',
        headers: HEADERS,
        redirect: 'follow',
        signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      });
      const body = await res.text();
      const retryAfter = res.headers.get('retry-after');
      outcome = classify(body, res.status, res.url || url, retryAfter, engine.marker);
      detail = `HTTP ${res.status}`;
      if (outcome === 'empty' && firstEmptyBody === null) firstEmptyBody = { body, url };
    } catch (err) {
      outcome = 'error';
      detail = err && err.name ? err.name : String(err);
    }
    rows.push({ query, outcome, detail });
  }

  if (saveEmpty && firstEmptyBody) {
    mkdirSync(SAVE_DIR, { recursive: true });
    writeFileSync(join(SAVE_DIR, `${engine.name}.html`), firstEmptyBody.body);
  }

  const counts = Object.fromEntries(OUTCOMES.map((o) => [o, 0]));
  for (const row of rows) counts[row.outcome]++;

  return { name: engine.name, rows, counts };
}

function printReport(results) {
  console.log(`Search engine probe — ${new Date().toISOString()}`);
  console.log('');
  console.log('Queries:');
  QUERIES.forEach((q, i) => console.log(`  ${i + 1}. ${q}`));
  console.log('');
  console.log('HEADERS:');
  console.log(JSON.stringify(HEADERS, null, 2));
  console.log(`ENGINE_GAP_MS: ${ENGINE_GAP_MS}`);
  console.log(`REQUEST_TIMEOUT_MS: ${REQUEST_TIMEOUT_MS}`);
  console.log('');

  for (const result of results) {
    console.log(result.name);
    for (const row of result.rows) {
      console.log(`  ${row.outcome.padEnd(12)} ${row.detail.padEnd(16)} ${row.query}`);
    }
    const total = OUTCOMES.reduce((sum, o) => sum + result.counts[o], 0);
    const totals = OUTCOMES.map((o) => `${o}=${result.counts[o]}`).join(' ');
    console.log(`  totals: ${totals} (${total})`);
    console.log('');
  }

  console.log('Per-engine outcome counts:');
  const header = ['engine', ...OUTCOMES].join('\t');
  console.log(header);
  for (const result of results) {
    console.log([result.name, ...OUTCOMES.map((o) => result.counts[o])].join('\t'));
  }
}

async function main() {
  const args = process.argv.slice(2);
  let save = false;
  for (const arg of args) {
    if (arg === '--save') save = true;
    else {
      console.error(`Unknown argument: ${arg}`);
      console.error('Usage: node scripts/search-engine-probe.mjs [--save]');
      process.exit(1);
    }
  }

  const results = await Promise.all(ENGINES.map((engine) => askEngine(engine, save)));
  printReport(results);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
