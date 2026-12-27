// The shell and the first screens. The page loads pages.js, which imports this file first: the names below are used only
// once a screen is drawn.
import * as ui from '../src/mobile/classes.ts';
import { DATA } from './data.js';
import { V, ask, decisions, fields, goalTabs, pick, val } from './pages.js';

export const $ = (s, el = document) => el.querySelector(s);
export const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
export const I = {
  inbox: '<path d="M4 5h16v14H4zM4 14h4l1.5 2.5h5L16 14h4"/>', work: '<circle cx="12" cy="12" r="8"/><circle cx="12" cy="12" r="3"/>', pr: '<circle cx="6" cy="6" r="2"/><circle cx="6" cy="18" r="2"/><circle cx="18" cy="18" r="2"/><path d="M6 8v8M18 16V9a3 3 0 0 0-3-3h-3"/>',
  term: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="m7 9 3 3-3 3M13 15h4"/>', menu: '<path d="M4 7h16M4 12h16M4 17h16"/>', back: '<path d="m15 5-7 7 7 7"/>', next: '<path d="m9 5 7 7-7 7"/>', plus: '<path d="M12 5v14M5 12h14"/>',
  chat: '<path d="M4 5h16v11H9l-5 4z"/>', check: '<path d="m5 12 5 5 9-10"/>', x: '<path d="m6 6 12 12M18 6 6 18"/>', up: '<path d="M12 19V5M6 11l6-6 6 6"/>', dots: '<path d="M5 12h.01M12 12h.01M19 12h.01" stroke-width="3"/>', search: '<circle cx="11" cy="11" r="6"/><path d="m20 20-4.5-4.5"/>',
  list: '<path d="M8 6h12M8 12h12M8 18h12M4 6h.01M4 12h.01M4 18h.01"/>', folder: '<path d="M3 6h6l2 2h10v11H3z"/>', file: '<path d="M6 3h8l4 4v14H6zM14 3v4h4"/>', gear: '<circle cx="12" cy="12" r="3"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1"/>', chart: '<path d="M5 20V10M12 20V4M19 20v-7"/>', o: '<circle cx="12" cy="12" r="7"/>', wrap: '<path d="M4 6h16M4 12h13a3 3 0 0 1 0 6h-4M4 18h5M15 16l-2 2 2 2"/>'
};
I.target = I.work;
export const icon = (n, cls = '') => `<svg class="${cls}" viewBox="0 0 24 24" aria-hidden="true">${I[n]}</svg>`;

const fresh = () => ({ done: new Set(), planNotes: {}, replies: [], extra: {}, wrap: true, fs: 12.5, ctrl: false, planned: false, q: '', prs: {}, set: {}, chat: {}, files: {}, running: {}, corrections: [] });
export let S = fresh();
export const wait = () => DATA.waiting.filter((w) => !S.done.has(w.id));

export const bar = (title, { sub = '', back = '', right = '' } = {}) =>
  `<header class="${ui.bar}"><div class="${ui.barRow(!!back)}">${back ? `<a class="${ui.iconBtn}" href="${back}" aria-label="Back">${icon('back')}</a>` : ''}<div class="${ui.barText}"><b class="${ui.barTitle(!!back)}">${title}</b>${sub ? `<span class="${ui.barSub}" data-sub>${sub}</span>` : ''}</div>${right}</div></header>`;
export const ib = (act, name, label, more = '') => `<button class="${ui.iconBtn}" data-act="${act}" aria-label="${label}" ${more}>${icon(name)}</button>`;
export const row = (r) => `<a class="${ui.row()}" href="${r.href}">${r.icon ? `<span class="${r.cls || 'dim'}">${icon(r.icon)}</span>` : ''}<div class="${ui.rowText}"><b class="${ui.rowTitle}">${r.title}</b><span class="${ui.rowSub}">${r.sub}</span></div>${r.right || ''}</a>`;
export const seg = (items, on) => `<nav class="${ui.sections}" aria-label="Sections">${items.map(([id, label, href, n]) => `<a class="${ui.section}" href="${href}" ${id === on ? 'aria-current="page"' : ''} data-keep>${label}${n != null ? `<small class="${ui.sectionCount}">${n}</small>` : ''}</a>`).join('')}</nav>`;
export const tag = (t, words) => `<span class="${ui.tag(t === 'bad' ? 'danger' : t || 'muted')}">${words}</span>`;

export const screens = {
  inbox() {
    const w = wait();
    return bar('Inbox', { right: ib('search', 'search', 'Search') + ib('new', 'plus', 'New issue') }) + `<div class="scroll">
      <div class="${ui.caption}"><h2 class="${ui.heading}">Waiting for you</h2><span class="small dim">${w.length}</span></div>
      ${w.length ? `<div class="pad stack" style="padding-top:4px">${w.map((x) => `<div class="${ui.card(true)}"><a href="${x.href}" style="display:flex;gap:12px"><span class="dim">${icon(x.icon)}</span><div class="b"><b style="font-weight:600;line-height:1.35;display:block">${x.title}</b><span class="small dim">${x.sub}</span></div></a><a class="${ui.btn()}" style="margin-top:12px" href="${x.href}">${x.act}</a></div>`).join('')}</div>` : '<p class="empty">Nothing needs you.</p>'}
      <div class="${ui.caption}"><h2 class="${ui.heading}">Recent</h2></div>${DATA.recent.map(row).join('')}</div>`;
  },
  thread() {
    const answered = S.done.has('ask');
    return bar('Folders search should skip', { sub: 'field-notes · work session', back: '#/inbox' }) + `<div class="scroll" data-end>
      <article class="msg"><header><b>Work session</b><span class="dim">1 h</span></header><p>Which folders should search skip by default? A repository with its packages installed has about 40,000 files in <code>node_modules</code>.</p></article>
      ${S.replies.map((r) => `<article class="msg"><header><b>You</b><span class="dim">now</span></header><p>${esc(r)}</p></article>`).join('')}
      ${answered ? '' : `<div class="pad stack"><h2 class="${ui.heading}">Pick one, or write below</h2><button class="${ui.btn()}" data-act="answer" data-v="Skip what Git ignores">Skip what Git ignores</button><button class="${ui.btn()}" data-act="answer" data-v="Skip only node_modules">Skip only node_modules</button></div>`}</div>
      ${composer('reply', 'Write a reply')}`;
  },
  work(which = 'issues') {
    const top = bar('Work', { right: ib('search', 'search', 'Search') + ib('new', 'plus', 'New issue') }) + seg([['issues', 'Issues', '#/work/issues', 5], ['goals', 'Goals', '#/work/goals', 1], ['queue', 'Queue', '#/work/queue', 3]], which);
    if (which === 'goals') return top + `<div class="scroll">${row({ icon: 'target', title: 'Search across repositories', sub: 'Group 2 of 3 · started 3 h ago', href: '#/goal', right: S.planned ? tag('ok', 'building') : tag('warn', 'waits on you') })}</div>`;
    if (which === 'queue') return top + `<div class="scroll"><details class="fold"><summary>${icon('next')}<span class="b">Since you left</span><span class="small dim">2 things</span></summary><ul class="steps"><li><span class="ok">${icon('check')}</span>#40 merged: Sort notes by last edit</li><li><span class="ok">${icon('check')}</span>Group 1’s plan was approved for you</li></ul></details>${fields([['toggle', 'orch', 'Orchestrate', 'Your point of contact keeps the queue filled and answers its questions.', true]])}<div class="${ui.caption}"><h2 class="${ui.heading}">Running</h2></div>${row({ icon: 'target', title: 'Search across repositories', sub: 'NOTE-31 · Claude Code · group 2 of 3', href: '#/goal' })}
      <div class="${ui.caption}"><h2 class="${ui.heading}">Next</h2></div>${row({ title: 'Exported notes lose their images', sub: 'NOTE-34 · one-shot', href: '#/issue/NOTE-34', right: ib('queue', 'dots', 'Move or remove') })}${row({ title: 'The tag filter forgets its choice after a restart', sub: 'NOTE-29 · one-shot', href: '#/issue/NOTE-29', right: ib('queue', 'dots', 'Move or remove') })}</div><div class="foot ${ui.foot}"><button class="${ui.btn()}" style="width:100%" data-act="toast" data-v="Stops after this goal">Stop after this goal</button></div>`;
    return top + `<div class="scroll"><label class="search ${ui.search}">${icon('search')}<input class="${ui.searchInput}" placeholder="Find an issue" aria-label="Find an issue" id="q" value="${esc(S.q)}" autocomplete="off"></label><div class="pair">${pick('group', 'Group by', ['Lane', 'Milestone', 'State'])}${pick('type', 'Type', ['Every type', 'Bug', 'Work', 'Idea'])}</div><div id="issues">${issueRows()}</div></div>`;
  },
  issue(key) {
    const i = DATA.issues.find((x) => x.key === key) || DATA.issues[0];
    return bar(i.key, { sub: `${i.kind} · ${i.lane}`, back: '#/work/issues', right: ib('issuemenu', 'dots', 'More actions') }) + `<div class="scroll"><div class="pad"><h1>${i.title}</h1><p style="margin:12px 0 18px">${tag(i.tone, i.state)}</p>
      <div class="prose"><p>${i.kind === 'Bug' ? 'It used to work and now it doesn’t. The steps below show it every time.' : 'What it should do, in a few lines. A long description keeps going here, at a comfortable reading size.'}</p><h3>Done when</h3><ul><li>The result shows on the list at once.</li><li>It is still there after a restart.</li></ul></div></div>
      <div class="${ui.caption}"><h2 class="${ui.heading}">Details</h2></div>${fields([['pick', `${i.key}.type`, 'Type', ['Bug', 'Work', 'Idea'], i.kind], ['pick', `${i.key}.lane`, 'Lane', ['Finding things', 'Export', 'Lists', 'Import'], i.lane], ['pick', `${i.key}.prio`, 'Priority', ['None', 'Low', 'Medium', 'High', 'Urgent'], 'High'], ['pick', `${i.key}.ms`, 'Milestone', ['None', 'First release', 'Search'], i.milestone || 'None'], ['toggle', `${i.key}.ready`, 'Ready for work', 'It can be queued.', i.state === 'ready']])}
      <div class="${ui.caption}"><h2 class="${ui.heading}">History</h2></div><article class="msg"><header><b>You</b><span class="dim">yesterday</span></header><p>Marked high priority.</p></article></div>
      <div class="foot ${ui.foot}">${i.key === 'NOTE-31' ? `<a class="${ui.btn('primary')}" href="#/goal">Open its goal</a>` : i.kind === 'Bug' ? `<button class="${ui.btn('primary')}" style="width:100%" data-act="toast" data-v="Added to the queue">Add to the queue</button>` : `<button class="${ui.btn('primary')}" style="width:100%" data-act="toast" data-v="A work session is starting">Set up a goal</button>`}</div>`;
  },
  goal(sub) {
    if (sub === 'plan') return plan();
    if (sub === 'decisions') return decisions();
    return bar('Goal', { sub: 'NOTE-31 · field-notes', back: '#/work/goals', right: ib('goalmenu', 'dots', 'More actions') }) + goalTabs('progress') + `<div class="scroll"><div class="pad"><h1>Search across repositories</h1>
      <div class="track" role="img" aria-label="Group 1 built, group 2 current, group 3 not started"><i class="d"></i><i class="n"></i><i></i></div><p class="small dim">Group 2 of 3 · 3 h so far</p></div>
      <div class="pad stack" style="padding-top:0">
      ${S.planned ? `<div class="${ui.card()}"><b>Group 2 is being built</b><p class="small dim" style="margin:4px 0 12px">You approved its plan. Nothing needs you.</p><a class="${ui.btn()}" href="#/session/work">${icon('term')}Watch its session</a></div>`
        : `<div class="${ui.card(true)}"><b>Group 2’s plan needs you</b><p class="small dim" style="margin:4px 0 12px">It changes a fact you accepted: search would leave out archived repositories.</p><a class="${ui.btn('primary')}" href="#/goal/plan">Read the plan</a></div>`}
      <h2 class="${ui.heading}" style="margin-top:10px">Groups</h2>
      ${DATA.groups.map((g) => `<details ${g.open ? 'open' : ''}><summary>${icon('next')}<span class="mono dim">${g.n}</span><span class="b">${g.title}</span>${g.n === 2 && S.planned ? tag('ok', 'building') : tag(g.tone, g.state)}</summary><ul class="steps">${g.steps.map(([d, t]) => `<li><span class="${d ? 'ok' : 'dim'}">${icon(d ? 'check' : 'o')}</span>${t}</li>`).join('')}${g.n === 1 ? `<li><a class="${ui.btn()}" style="flex:1" href="#/pr/42/summary">Open pull request #42</a></li>` : ''}</ul></details>`).join('')}
      <h2 class="${ui.heading}" style="margin-top:10px">Details</h2><dl class="kv ${ui.card()}" style="font-size:14px"><dt>Issue</dt><dd><a href="#/issue/NOTE-31"><u>NOTE-31</u></a></dd><dt>Agent</dt><dd>Claude Code</dd><dt>Session</dt><dd><a href="#/session/work"><u>Watch it work</u></a></dd><dt>Facts</dt><dd>7 accepted</dd></dl></div></div>`;
  },
  session(id) {
    const s = DATA.sessions.find((x) => x.id === id) || DATA.sessions[0];
    const shell = s.id === 'shell';
    return bar(s.name, { sub: `${s.kind} · ${s.where}`, back: '#/sessions', right: ib('text', 'dots', 'Text size and session options') }) + `<div class="termw"><div class="scroll" data-end id="term"><div class="term" style="font-size:${S.fs}px">${s.out}${S.extra[s.id] || ''}</div></div><button class="jump" data-act="latest" hidden>Latest ↓</button></div>
      <div class="keys" role="toolbar" aria-label="Keys a phone lacks">${[['esc', 'esc'], ['^C', 'control C'], ['ctrl', 'ctrl'], ['tab', 'tab'], ['⇧tab', 'shift tab'], ['↑', 'up'], ['↓', 'down'], ['←', 'left'], ['→', 'right'], ['⏎', 'enter']].map(([k, n]) => `<button data-act="key" data-v="${k}" aria-label="${n}" ${k === 'ctrl' ? `aria-pressed="${S.ctrl}"` : ''}>${k}</button>`).join('')}</div>
      ${composer('say', shell ? 'Type a command' : 'Message the agent', shell ? 'autocapitalize="off" autocorrect="off" spellcheck="false" style="font-family:var(--code)"' : '')}`;
  },
};

export const composer = (id, hint, more = '', inline = false) => `<form class="${ui.composer(inline)}" data-form="${id}"><textarea class="${ui.composerInput}" rows="1" placeholder="${hint}" aria-label="${hint}" ${more}></textarea><button class="${ui.composerSend}" aria-label="Send">${icon('up')}</button></form>`;
const issueRows = () => {
  const by = val('group', 'Lane'), type = val('type', 'Every type');
  const hit = DATA.issues.filter((i) => (i.key + i.title).toLowerCase().includes(S.q.toLowerCase()) && (type === 'Every type' || i.kind === type));
  const of = (i) => (by === 'Lane' ? i.lane : by === 'State' ? i.state : i.milestone || 'No milestone');
  return [...new Set(hit.map(of))].map((g) => `<div class="${ui.caption}"><h2 class="${ui.heading}">${g}</h2><button class="${ui.iconBtn}" style="margin:-12px -10px" data-act="lane" data-v="${g}" aria-label="${g}: more actions">${icon('dots')}</button></div>${hit.filter((i) => of(i) === g).map((i) => row({ title: i.title, sub: `<span class="mono">${i.key}</span> · ${i.kind}`, href: `#/issue/${i.key}`, right: i.state === 'open' ? '' : tag(i.tone, i.state) })).join('')}`).join('') || '<p class="empty">No issue matches.</p>';
};

function plan() {
  const n = Object.keys(S.planNotes).length;
  return bar('Group 2’s plan', { sub: 'Search across repositories', back: '#/goal' }) + `<div class="scroll" style="padding-bottom:20px"><p class="pad small dim" style="padding-bottom:0">Tap any part to comment on it.</p>${DATA.plan.map(([k, t], i) => k === 'h' ? `<h3 class="blk h">${t}</h3>` : `<button class="blk ${S.planNotes[i] ? 'has' : ''}" data-act="plannote" data-i="${i}">${t}${S.planNotes[i] ? `<span class="note">You: ${esc(S.planNotes[i])}</span>` : ''}</button>`).join('')}</div>
    <div class="foot ${ui.foot}">${S.planned ? '<p class="ok" style="text-align:center;font-weight:600">You approved this plan</p>' : `<div class="${ui.btns}"><button class="${ui.btn(n ? 'primary' : 'default')}" data-act="revise">Ask for changes${n ? ` (${n})` : ''}</button><button class="${ui.btn(n ? 'default' : 'primary')}" data-act="approveplan">Approve</button></div>`}</div>`;
}

/* Navigation */
const depth = (h) => ({ inbox: 0, work: 0, review: 0, sessions: 0, more: 0, overview: 1, settings: h.split('/').length - 1 }[h.split('/')[1]] ?? h.split('/').length + (/\/(file|commit)\b/.test(h) ? h.split('/file').length : 0));
const TABS = [['inbox', 'Inbox', 'inbox', '#/inbox', ['thread']], ['work', 'Work', 'work', '#/work/issues', ['issue', 'goal']], ['review', 'Review', 'pr', '#/review', ['pr']], ['sessions', 'Sessions', 'term', '#/sessions', ['session', 'ask']], ['more', 'More', 'menu', '#/more', ['files', 'edit', 'overview', 'local', 'repo', 'settings']]];
$('#tabs').className = ui.tabs;
$('#toast').className = ui.toast;
let was = '';
export function render(keep = false) {
  const h = location.hash || '#/inbox', [, name, ...args] = h.split('/').map(decodeURIComponent);
  const fn = Object.hasOwn(screens, name) ? screens[name] : screens.inbox;
  const old = $('#screen .scroll'), top = keep && old ? [old.scrollTop, old.scrollLeft] : null;
  const dir = keep || !was || was === h ? '' : depth(h) > depth(was) ? 'fwd' : depth(h) < depth(was) ? 'back' : '';
  $('#screen').innerHTML = `<div class="page ${dir}">${fn(...args)}</div>`;
  const tabbed = ['inbox', 'work', 'review', 'sessions', 'more', 'overview', 'local', 'settings', 'files'].includes(name || 'inbox') && !(name === 'settings' && args[0]);
  $('#tabs').hidden = !tabbed;
  $('#tabs').innerHTML = TABS.map(([id, label, ic, href, kids]) => `<a class="${ui.tab}" href="${href}" ${id === (name || 'inbox') || kids.includes(name) ? 'aria-current="page"' : ''}>${icon(ic)}${label}${id === 'inbox' && wait().length ? `<em class="${ui.tabCount} not-italic" aria-label="${wait().length} waiting">${wait().length}</em>` : ''}</a>`).join('');
  const sc = $('#screen .scroll');
  if (top && sc) [sc.scrollTop, sc.scrollLeft] = top;
  else if (sc?.dataset.end != null) sc.scrollTop = sc.scrollHeight;
  $('[aria-label="Sections"] [aria-current]')?.scrollIntoView({ inline: 'center', block: 'nearest' });
  const term = $('#term');
  term?.addEventListener('scroll', () => ($('.jump').hidden = term.scrollHeight - term.scrollTop - term.clientHeight < 60));
  was = h;
}
export const go = (h) => (location.hash === h ? render() : (location.hash = h));

/* Sheets and toasts */
let opener;
export function sheet(title, body, flush = false) {
  const again = !$('#sheet').hidden;
  if (!again) opener = document.activeElement;
  $('#sheet').innerHTML = `<button class="scrim" data-act="close" aria-label="Close" tabindex="-1" ${again ? 'style="animation:none"' : ''}></button><section class="relative flex ${ui.sheet}" role="dialog" aria-modal="true" aria-label="${title}" ${again ? 'style="transition:none"' : ''}><header class="${ui.sheetHead}"><b class="${ui.sheetTitle}">${title}</b>${ib('close', 'x', 'Close')}</header><div class="${ui.sheetBody(flush)}">${body}</div></section>`;
  $('#sheet').hidden = false;
  if (!again) $('#sheet header button').focus({ preventScroll: true });
}
export function close() { if ($('#sheet').hidden) return; $('#sheet').hidden = true; $('#sheet').innerHTML = ''; keyboard(false); S.picked = null; document.querySelectorAll('.ln.sel').forEach((x) => x.classList.remove('sel')); if (opener?.isConnected) opener.focus({ preventScroll: true }); }
let tt;
export function toast(t) { $('#toast').textContent = t; $('#toast').classList.add('on'); clearTimeout(tt); tt = setTimeout(() => $('#toast').classList.remove('on'), 2200); }
export const menu = (items) => items.map(([t, v, cls = '']) => `<button class="${ui.row(true)} ${cls}" data-act="did" data-v="${v}"><div class="${ui.rowText}"><b class="${ui.rowTitle}">${t}</b></div></button>`).join('');

export const acts = {
  close, latest() { const t = $('#term'); t.scrollTop = t.scrollHeight; },
  toast: (d) => toast(d.v), did(d) { close(); toast(d.v); },
  search: () => sheet('Search', `<label class="search ${ui.search}" style="margin:0 0 12px">${icon('search')}<input class="${ui.searchInput}" placeholder="Issues, goals, pull requests, files" aria-label="Search everything"></label><p class="small dim">One search for everything. Results would show here as you type.</p>`),
  queue: () => sheet('Move or remove', menu([['Move to the front', 'Moved to the front'], ['Move down', 'Moved down'], ['Remove from the queue', 'Removed from the queue', 'bad']]), true),
  issuemenu: () => sheet('Issue', menu([['Comment', 'Comment'], ['Change lane or priority', 'Lane and priority'], ['Mark ready', 'Marked ready'], ['Close issue', 'Issue closed', 'bad']]), true),
  goalmenu: () => sheet('Goal', menu([['Pause after this group', 'It will pause after this group'], ['End this goal', 'It would ask you to confirm', 'bad']]), true),
  newsession: () => sheet('New session', menu([['Claude Code', 'Starting Claude Code'], ['pi', 'Starting pi'], ['Shell', 'Starting a shell']]), true),
  answer(d) { S.replies.push(d.v); S.done.add('ask'); render(); toast('Sent to the work session'); },
  plannote(d) { sheet('Comment on this part', `<div class="stack"><div class="quote" style="font-family:'Inter Variable';font-size:14px;line-height:1.5">${DATA.plan[d.i][1]}</div><textarea class="${ui.textarea}" id="ptext" placeholder="What should change?" aria-label="Comment">${esc(S.planNotes[d.i] || '')}</textarea><button class="${ui.btn('primary')}" data-act="savenote" data-i="${d.i}">Save comment</button></div>`); },
  savenote(d) { const v = $('#ptext').value.trim(); if (v) S.planNotes[d.i] = v; else delete S.planNotes[d.i]; close(); render(true); },
  approveplan() {
    const n = Object.keys(S.planNotes).length;
    sheet('Approve this plan?', `<div class="stack"><p>The fact changes to “Search covers every repository that isn’t archived”, and group 2 starts building.</p>${n ? `<p class="warn">Your ${n} comment${n > 1 ? 's go' : ' goes'} along as advice. To have ${n > 1 ? 'them' : 'it'} acted on first, ask for changes instead.</p>` : ''}<button class="${ui.btn('primary')}" data-act="doapprove">Approve and start</button></div>`);
  },
  doapprove() { S.planned = true; S.done.add('plan'); close(); go('#/goal'); toast('Approved. Group 2 is starting.'); },
  revise() { const n = Object.keys(S.planNotes).length; if (!n) return toast('Tap the part you want changed first'); S.done.add('plan'); close(); go('#/inbox'); toast(`Sent back with ${n} comment${n > 1 ? 's' : ''}`); },
  key(d) {
    if (d.v === 'ctrl') { S.ctrl = !S.ctrl; return render(true); }
    const name = S.ctrl ? 'ctrl ' + d.v : d.v; S.ctrl = false; print(`<span class="m">[${name}]</span>`); },
  text: () => sheet('Session', `<div class="stack"><div style="display:flex;align-items:center;justify-content:space-between"><span>Text size</span><div class="${ui.btns}" style="width:132px"><button class="${ui.btn()}" data-act="size" data-v="-1" aria-label="Smaller">A−</button><button class="${ui.btn()}" data-act="size" data-v="1" aria-label="Larger">A+</button></div></div><button class="${ui.btn()}" data-act="did" data-v="It would ask you to confirm"><span class="bad">Stop this session</span></button></div>`),
  size(d) { S.fs = Math.min(18, Math.max(9.5, S.fs + +d.v)); $('.termw .term').style.fontSize = S.fs + 'px'; }
};
function print(html) { const id = location.hash.split('/')[2] || 'work'; S.extra[id] = (S.extra[id] || '') + '\n' + html; render(); }

/* A stand-in keyboard, so the desktop shows how much room is left. A real phone brings its own. */
$('#keyboard').innerHTML = ['qwertyuiop', 'asdfghjkl', '⇧zxcvbnm⌫'].map((r) => `<div>${[...r].map((c) => `<span class="${'⇧⌫'.includes(c) ? 'w' : ''}">${c}</span>`).join('')}</div>`).join('') + '<div><span class="w" style="flex:0 1 80px">123</span><span class="w" style="background:#6b6b6e">space</span><span class="w" style="flex:0 1 80px">🎤</span></div>';
const framed = () => innerWidth > 560;
function keyboard(on) { $('#phone').classList.toggle('kbon', on && framed()); const s = $('#screen .scroll'); if (on && s?.dataset.end != null) s.scrollTop = s.scrollHeight; }
document.addEventListener('focusin', (e) => { if (e.target.matches('.phone textarea, .phone input:not([type=checkbox])')) keyboard(true); else if (!e.target.closest('#sheet section,[data-form],.keys')) keyboard(false); });
document.addEventListener('focusout', () => setTimeout(() => { if (!document.activeElement?.matches('textarea,input:not([type=checkbox])')) keyboard(false); }, 120));
// Buttons beside a text field don't take its focus, so the keyboard stays up, as in a native app.
document.addEventListener('mousedown', (e) => { if (e.target.closest('[data-form] button,.keys button,[data-act^="more-"]')) e.preventDefault(); });

document.addEventListener('click', (e) => {
  const size = e.target.closest('[data-size]');
  if (size) { const [w, h] = size.dataset.size.split('x'); $('#phone').style.cssText = `--w:${w}px;--h:${h}px`; document.querySelectorAll('[data-size]').forEach((b) => b.setAttribute('aria-pressed', b === size)); return; }
  if (e.target.closest('#reset')) { S = fresh(); close(); go('#/inbox'); return render(); }
  const el = e.target.closest('[data-act]');
  if (el) { e.preventDefault(); acts[el.dataset.act]?.(el.dataset, el); }
});
document.addEventListener('submit', (e) => {
  e.preventDefault(); const t = $('textarea', e.target), v = t.value.trim(); if (!v) return;
  if (e.target.dataset.form === 'ask') return ask(v);
  if (e.target.dataset.form === 'prtalk') { V().talk.push(v); render(true); return toast('Comment posted'); }
  if (e.target.dataset.form === 'reply') { S.replies.push(v); S.done.add('ask'); render(); toast('Sent to the work session'); }
  else { const shell = location.hash.endsWith('shell'); print(shell ? `$ ${esc(v)}\n<span class="m">(a mockup: nothing runs)</span>` : `<b>&gt; ${esc(v)}</b>\n<span class="m">(a mockup: no agent is listening)</span>`); }
  $('[data-form] textarea')?.focus();
});
document.addEventListener('input', (e) => {
  if (e.target.id === 'q') { S.q = e.target.value; $('#issues').innerHTML = issueRows(); }
  if (e.target.id === 'edit') { S.files[e.target.dataset.path] = e.target.value; $('[data-sub]').textContent = 'Not saved'; }
  if (e.target.matches('[data-form] textarea')) { e.target.style.height = '44px'; e.target.style.height = Math.min(140, e.target.scrollHeight + 2) + 'px'; }
});
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') close(); });
addEventListener('hashchange', () => { close(); render(); });
