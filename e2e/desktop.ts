import { expect, type Page } from '@playwright/test'

// Still as the desktop app runs it, in a browser. Rust is played by a small stand-in: files are kept in
// memory, and a command can be held (window.hold) and let go (window.release), so a test can act while
// it runs. What the real commands do is tested in src-tauri.

declare global { interface Window { disk: Record<string, string>; hold: (command: string) => void; release: (command: string) => void; fail: (command: string, error: string | null) => void; branch: string | null; diverged: boolean; notText: string; blocked: number; held: (command: string) => boolean; calls: Record<string, number>; protect: boolean; modified: number; kept: string[]; backup: string; replies: Record<string, (args: Record<string, string>) => unknown>; emit: (event: string, payload: unknown) => void; answers: unknown[]; wanted: { name: string; args: object }[]; job: string; shells: string[]; programs: Record<string, { state: string; name?: string }>; say: (shell: number, text: string) => void; drawn: number; order: string[] } }

export async function start(page: Page, settings: object = {}, files: Record<string, string> = { 'b.py': 'bravo = 1\n', 'a.py': 'alpha = 1\n' }, shown?: string | null, restored?: string) {
  const selected = Object.keys(files).at(-1)!
  // `shown`: the text expected at first, null for a file too long to show whole.
  // `restored`: a file that isn't there any more, whose text the backup brings back.
  await page.addInitScript(([settings, files, selected]) => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off', openOnStart: 'last', aiProvider: 'openai', aiAutoApprove: true, ...settings }))
    // Every file is open, as they were last time.
    localStorage.setItem('still.session./test', JSON.stringify({ files: Object.keys(files), selected, lines: {} }))
    window.disk = files
    window.modified = Date.now()
    window.kept = []
    window.backup = sessionStorage.getItem('backup') ?? '[]'
    const gates = new Map<string, { promise: Promise<void>; open: () => void; waiting: boolean }>()
    window.hold = command => { let open = () => {}; const promise = new Promise<void>(resolve => { open = resolve }); gates.set(command, { promise, open, waiting: false }) }
    window.release = command => { gates.get(command)?.open(); gates.delete(command) }
    window.held = command => Boolean(gates.get(command)?.waiting)
    const failing = new Map<string, string>()
    window.fail = (command, error) => { if (error === null) failing.delete(command); else failing.set(command, error) }
    window.branch = null
    // What a test wants a command to answer, instead of what's below.
    window.replies ??= {}
    // A path whose file isn't text any more.
    window.notText = ''
    const entries = () => Object.keys(window.disk).map(path => ({ path, name: path, directory: false }))
    const project = { name: 'Test', root: '/test' }
    const write = ({ path, contents, previous }: Record<string, string>) => {
      if (previous && window.disk[path] === undefined) throw new Error('The file was deleted on disk, so it wasn’t saved.')
      if (path === window.notText || (previous !== null && window.disk[path] !== undefined && window.disk[path] !== previous)) throw new Error('The file changed on disk since you opened it, so it wasn’t saved.')
      window.disk[path] = contents
    }
    let calls = 0
    // The output of a terminal.
    const outputs = new Map<string, { id: number; sent: number }>()
    const send = (shell: string, message: unknown) => { const output = outputs.get(shell); if (output) callbacks.get(output.id)?.({ message, index: output.sent++ }) }
    window.job = ''; window.shells = []; window.programs = {}; window.drawn = 0; window.order = []
    window.say = (shell, text) => send(window.shells[shell], new TextEncoder().encode(text).buffer)
    const answered = new Set<string>()
    const asked = new Map<string, string>()
    window.calls = {}
    // An event from Rust, and what was answered to login questions.
    const callbacks = new Map<number, (message: unknown) => void>()
    const listeners: { event: string; handler: number }[] = []
    window.emit = (event, payload) => { for (const item of listeners) if (item.event === event) callbacks.get(item.handler)?.({ event, id: item.handler, payload }) }
    window.answers = []
    // What the assistant wants to do first, all in one step.
    window.wanted = [{ name: 'edit_file', args: { path: 'a.py', old_text: 'alpha = 1', new_text: 'alpha = 2' } }]
    type Args = Record<string, string>
    let approved: Args | null = null
    const commands: Record<string, (args: Args) => unknown> = {
      'plugin:event|listen': ({ event, handler }) => { listeners.push({ event, handler: Number(handler) }); return Number(handler) },
      'plugin:event|unlisten': ({ eventId }) => { const at = listeners.findIndex(item => item.handler === Number(eventId)); if (at >= 0) listeners.splice(at, 1) },
      'plugin:window|close': () => { window.emit('tauri://close-requested', null) },
      ssh_prompt_answer: args => { window.answers.push(args) },
      home_state: () => ({ projectsRoot: '/', suggestedRoot: '/', projects: [] }),
      launch_target: () => ({ path: '/test', directory: true }),
      open_project: () => project,
      trust_check: () => ({ state: 'trusted', parent: null, found: [] }),
      list_directory: entries, list_files: entries, find_files: () => ({ files: Object.keys(window.disk), rest: null }),
      read_file: ({ path }) => { if (!(path in window.disk)) throw new Error('missing'); return window.disk[path] },
      read_file_checked: ({ path }) => { if (!(path in window.disk) || path === window.notText) throw new Error('missing'); return { contents: window.disk[path], sensitive: false } },
      agent_check: () => ({ sensitive: Boolean(window.protect), matched: '' }),
      agent_read: ({ path }) => window.disk[path],
      save_file: args => { if (!(args.path in window.disk)) throw new Error('The file was deleted on disk, so it wasn’t saved.'); write(args) },
      rename_path: ({ from, to }) => { window.disk[to] = window.disk[from]; delete window.disk[from] },
      // Switching to another branch: only a.py is different there, by not being there at all.
      git_checkout: ({ branch }) => { window.branch = branch; delete window.disk['a.py'] },
      // The pull request doesn't have a.py. `window.diverged`: its branch here and the pull request both moved on.
      git_checkout_pr: ({ keep }) => {
        if (window.diverged && !keep) return { branch: 'pr-7', switched: false, own: 2, kept: null, problem: null }
        window.branch = 'pr-7'
        delete window.disk['a.py']
        return { branch: 'pr-7', switched: true, own: window.diverged ? 2 : 0, kept: keep === 'latest' ? 'pr-7-earlier' : null, problem: null }
      },
      git_branches: () => ({ current: window.branch, local: ['main', 'other'], remote: [] }),
      agent_write: write,
      create_file: ({ path }) => { if (path in window.disk) throw new Error('File exists'); window.disk[path] = '' },
      file_stamps: ({ paths }) => [...paths].map(path => path in window.disk ? { state: 'file', modified: window.modified, size: window.disk[path].length } : { state: 'missing', modified: null, size: 0 }),
      history_save: ({ contents }) => { if (window.kept[0] !== contents) window.kept.unshift(contents); return true },
      history_list: () => window.kept.map((text, id) => ({ id: String(id), time: 0, size: text.length })),
      history_read: ({ id }) => window.kept[Number(id)],
      agent_prepare: ({ path }) => {
        const before = window.disk[path], after = before.replace('alpha = 1', 'alpha = 2')
        approved = { path, contents: after, previous: before }
        return { id: 'op', status: 'ready', before, after, sensitive: true }
      },
      agent_commit: () => { write(approved!); return { contents: null } },
      format_code: ({ path, source }) => path.endsWith('.md') ? { text: '# formatted as Markdown', tool: 'fake', hint: null } : ({ text: source.replace(/ +=/g, ' ='), tool: 'fake', hint: null }),
      git_ignored: () => [],
      git_remote_url: () => 'https://github.com/someone/test.git',
      git_status: () => ({ branch: window.branch, changes: [] }),
      detect_runtimes: () => ({ python: null, pythonVenv: false, java: null, shell: 'Shell' }),
      git_log: () => [], ssh_forward_list: () => [], detect_shells: () => [],
      package_state: () => ({ manifests: [], installed: [], environment: null, warning: null }),
      backup_read: () => window.backup, backup_write: ({ entries }) => { window.backup = entries; return { dropped: [], unverified: [] } },
      run_code: ({ id }) => { window.job = id }, git_action: ({ id }) => { window.job = id },
      terminal_start: args => { outputs.set(args.id, { id: (args.output as unknown as { id: number }).id, sent: 0 }); window.shells.push(args.id); send(args.id, new TextEncoder().encode('$ ').buffer) },
      terminal_write: ({ id, data }) => { if (data === '\x04') send(id, { code: 0 }); else send(id, new TextEncoder().encode(data).buffer) },
      terminal_drew: ({ size }) => { window.drawn += Number(size) },
      terminal_running: () => window.programs,
      terminal_stop: ({ id }) => { window.shells = window.shells.filter(item => item !== id) },
      // The provider: `wanted` (one edit of a.py), then a closing word.
      ai_key_status: () => true,
      ai_fetch_start: ({ id, url }) => { asked.set(id, url); return { status: 200, statusText: 'OK', headers: [['content-type', 'text/event-stream']] } },
      ai_fetch_read: ({ id }) => {
        if (answered.has(id)) return new ArrayBuffer(0)
        answered.add(id)
        const url = asked.get(id)!
        if (url.startsWith('https://api.github.com/')) return new TextEncoder().encode(JSON.stringify(url.includes('/pulls?') ? [{ number: 7, title: 'A pull request', body: '', html_url: '', user: { login: 'someone' }, head: { ref: 'pr' }, base: { ref: 'main' }, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z' }] : [])).buffer
        const events = answered.size === 1
          ? window.wanted.map(({ name, args }, index) => ({ type: 'response.output_item.done', item: { type: 'function_call', call_id: 'c' + (index + 1), name, arguments: JSON.stringify(args) } }))
          : [{ type: 'response.output_text.delta', delta: 'Done.' }]
        return new TextEncoder().encode([...events, { type: 'response.completed' }].map(event => 'data: ' + JSON.stringify(event) + '\n\n').join('')).buffer
      },
    }
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
        transformCallback: (callback: (message: unknown) => void) => { callbacks.set(++calls, callback); return calls }, unregisterCallback: () => {}, convertFileSrc: (path: string) => path,
        invoke: async (command: string, args: Args) => {
          window.order.push(command)
          if (failing.has(command)) throw new Error(failing.get(command))
          const result = await (window.replies[command] ?? commands[command])?.(args) ?? null
          const gate = gates.get(command)
          if (gate) { gate.waiting = true; await gate.promise }
          window.calls[command] = (window.calls[command] ?? 0) + 1
          return result
        },
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    })
  }, [settings, files, selected] as const)
  await page.goto('/')
  await expect(page.locator('.tab')).toHaveCount(Object.keys(files).length + (restored ? 1 : 0))
  await expect(tab(page, selected)).toHaveClass(/is-active/)
  if (shown !== null) await expectText(page, shown ?? files[selected])
}

export const tab = (page: Page, path: string) => page.locator('.tab').filter({ hasText: path })
export const content = (page: Page) => page.locator('.pane.is-current .cm-content')
export const expectText = (page: Page, text: string) => expect.poll(async () => (await page.locator('.pane.is-current .cm-line').allInnerTexts()).map(line => line.replace(/[\n\u200b]/g, '')).join('\n')).toBe(text)
export const disk = (page: Page) => page.evaluate(() => window.disk)
export const held = (page: Page, command: string) => expect.poll(() => page.evaluate(command => window.held(command), command)).toBe(true)

export async function typeAtEnd(page: Page, text: string) {
  await content(page).click()
  await page.keyboard.press('Control+End')
  await page.keyboard.type(text)
}
