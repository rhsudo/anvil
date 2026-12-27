// Made-up data. Nothing here is read from Anvil.
export const DATA = {
  waiting: [
    { id: 'plan', icon: 'target', title: 'Group 2’s plan changes an accepted fact', sub: 'Goal · Search across repositories · 4 min', href: '#/goal/plan', act: 'Read the plan' },
    { id: 'merge', icon: 'pr', title: 'Ready to merge: Keep a draft when the connection drops', sub: 'PR #41 · every gate passes · 22 min', href: '#/pr/41/summary', act: 'Look and merge' },
    { id: 'ask', icon: 'chat', title: 'Which folders should search skip by default?', sub: 'Work session · field-notes · 1 h', href: '#/thread', act: 'Answer' }
  ],
  recent: [
    { icon: 'check', cls: 'ok', title: 'Merged: Sort notes by last edit', sub: 'PR #40 · 2 h', href: '#/review' },
    { icon: 'x', cls: 'bad', title: 'Checks failed on main', sub: 'field-notes · one test · 3 h', href: '#/pr/38/checks' },
    { icon: 'chat', title: 'Orchestration', sub: 'Queue: one running, two waiting · 3 h', href: '#/thread' }
  ],
  issues: [
    { key: 'NOTE-31', title: 'Search across repositories', kind: 'Work', state: 'in progress', tone: 'warn', lane: 'Finding things', milestone: 'Search' },
    { key: 'NOTE-34', title: 'Exported notes lose their images', kind: 'Bug', state: 'ready', tone: 'info', lane: 'Export', milestone: 'First release' },
    { key: 'NOTE-33', title: 'Pin a note to the top of a list', kind: 'Idea', state: 'open', tone: '', lane: 'Lists' },
    { key: 'NOTE-29', title: 'The tag filter forgets its choice after a restart', kind: 'Bug', state: 'open', tone: '', lane: 'Lists' },
    { key: 'NOTE-27', title: 'Import a folder of Markdown files', kind: 'Work', state: 'open', tone: '', lane: 'Import', milestone: 'First release' }
  ],
  groups: [
    { n: 1, title: 'Index every repository’s notes', state: 'in review', tone: 'info', steps: [[1, 'Add the index table and its owner'], [1, 'Index a repository when it is added'], [1, 'Update the index when a note changes']] },
    { n: 2, title: 'Search the index', state: 'waits on you', tone: 'warn', open: true, steps: [[0, 'Rank by title, then by text'], [0, 'Skip archived repositories'], [0, 'Answer in under 200 ms on 10,000 notes']] },
    { n: 3, title: 'The search page', state: 'not started', tone: '', steps: [[0, 'One field, results as you type'], [0, 'Open a result where it matched']] }
  ],
  plan: [
    ['h', 'What changes'],
    ['p', 'The accepted fact says search covers <b>every</b> repository. This plan leaves out archived ones, because their notes would crowd out the live ones.'],
    ['p', '<span class="old">Search covers every repository.</span><br><span class="ok">Search covers every repository that isn’t archived.</span>'],
    ['h', 'Steps'],
    ['p', '<b>2.1</b> &nbsp;Rank matches in a title above matches in the text. Checked by <code>search::title_first</code>.'],
    ['p', '<b>2.2</b> &nbsp;Leave out archived repositories. Checked by <code>search::skips_archived</code>.'],
    ['p', '<b>2.3</b> &nbsp;Answer in under 200 ms with 10,000 notes. Checked by a timed test.'],
    ['h', 'Risks'],
    ['p', 'A note you need may sit in an archived repository. The page says how many repositories were left out.']
  ],
  files41: [
    { path: 'src/sync/draft.ts', add: 21, del: 4, lines: [
      ['@', 'saveDraft()'],
      [' ', 12, "export async function saveDraft(note: Note) {"],
      ['-', 13, '  await api.put(`/notes/${note.id}`, note);'],
      ['-', 14, '  drafts.delete(note.id);'],
      ['+', 13, '  drafts.set(note.id, { note, savedAt: Date.now() });'],
      ['+', 14, '  try {'],
      ['+', 15, '    await api.put(`/notes/${note.id}`, note, { timeout: 10_000 });'],
      ['+', 16, '    drafts.delete(note.id);'],
      ['+', 17, '  } catch (error) {'],
      ['+', 18, '    if (!isOffline(error)) throw error;'],
      ['+', 19, '    retryWhenOnline(note.id);'],
      ['+', 20, '  }'],
      [' ', 21, '}'],
      ['more', 14],
      ['@', 'retryWhenOnline()'],
      [' ', 36, 'const waiting = new Set<string>();'],
      [' ', 37, ''],
      ['+', 38, 'export function retryWhenOnline(id: string) {'],
      ['+', 39, '  if (waiting.has(id)) return;'],
      ['+', 40, '  waiting.add(id);'],
      ['+', 41, "  addEventListener('online', () => void resend(id), { once: true });"],
      ['+', 42, '}']
    ] },
    { path: 'src/sync/draft.test.ts', add: 15, del: 0, lines: [
      ['@', 'drafts'],
      [' ', 8, "describe('drafts', () => {"],
      ['+', 9, "  it('keeps the draft when the connection drops', async () => {"],
      ['+', 10, '    api.put.mockRejectedValueOnce(offline());'],
      ['+', 11, "    await saveDraft(note('a'));"],
      ['+', 12, "    expect(drafts.get('a')?.note.id).toBe('a');"],
      ['+', 13, '  });'],
      ['+', 14, ''],
      ['+', 15, "  it('sends it once the connection is back', async () => {"],
      ['+', 16, '    api.put.mockRejectedValueOnce(offline()).mockResolvedValueOnce(ok());'],
      ['+', 17, "    await saveDraft(note('a'));"],
      ['+', 18, "    window.dispatchEvent(new Event('online'));"],
      ['+', 19, "    await vi.waitFor(() => expect(drafts.has('a')).toBe(false));"],
      ['+', 20, '  });'],
      [' ', 21, '});']
    ] },
    { path: 'src/ui/Editor.svelte', add: 2, del: 5, lines: [
      ['@', 'status line'],
      [' ', 64, '<footer>'],
      ['-', 65, '  {#if saving}'],
      ['-', 66, '    <span>Saving…</span>'],
      ['-', 67, '  {:else if failed}'],
      ['-', 68, '    <span>Not saved</span>'],
      ['-', 69, '  {/if}'],
      ['+', 65, '  <SaveState {saving} waiting={drafts.has(note.id)} />'],
      ['+', 66, '  <span class="count">{words} words</span>'],
      [' ', 67, '</footer>']
    ] }
  ],
  sessions: [
    { id: 'work', name: 'Search across repositories', kind: 'Claude Code', where: 'Work session · field-notes', state: 'Waits for you', tone: 'warn', out:
`<b>●</b> Group 2’s plan is ready. It leaves
  archived repositories out, which changes an
  accepted fact, so you need to decide.

<span class="m">  propose_plan · waiting for the reader</span>

<b>●</b> While that waits I read the ranking code.

  <b>Read</b> src/search/rank.ts <span class="m">(84 lines)</span>
  <b>Read</b> src/search/index.ts <span class="m">(212 lines)</span>
  <b>Search</b> "archived" <span class="m">6 matches in 3 files</span>

<b>●</b> Two ways to leave them out:

  <span class="c">1.</span> Never index an archived repository
  <span class="c">2.</span> Index it, and filter when searching

  The plan uses 2, so restoring a
  repository needs no new index.

<span class="y">✻</span> <span class="m">Waiting for your decision… 4m 12s</span>` },
    { id: 'repo', name: 'field-notes', kind: 'Claude Code', where: 'Repository session', state: 'Ready', tone: 'ok', out:
`<b>●</b> The queue has one goal running and two bugs
  waiting. Nothing is stuck.

  <span class="g">✓</span> #40 merged, main is green
  <span class="g">✓</span> #41 passes every gate
  <span class="y">●</span> #42 checks are running

<span class="m">────────────────────────────────────────</span>
&gt; <span class="cur"></span>
<span class="m">────────────────────────────────────────</span>` },
    { id: 'shell', name: 'Shell', kind: 'zsh', where: '~/code/field-notes', state: 'Ready', tone: 'ok', out:
`<span class="g">➜</span>  <b>field-notes</b> <span class="c">git:(</span><span class="r">main</span><span class="c">)</span> npm test

 <span class="g">✓</span> src/sync/draft.test.ts <span class="m">(6 tests)</span> 41ms
 <span class="g">✓</span> src/search/rank.test.ts <span class="m">(12 tests)</span> 88ms
 <span class="g">✓</span> src/ui/list.test.ts <span class="m">(9 tests)</span> 60ms

 <b>Tests</b>  <span class="g">27 passed</span> <span class="m">(27)</span>
 <b>Time</b>   1.31s

<span class="g">➜</span>  <b>field-notes</b> <span class="c">git:(</span><span class="r">main</span><span class="c">)</span> <span class="cur"></span>` }
  ],
};
