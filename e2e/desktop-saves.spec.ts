import { test, expect, type Page } from '@playwright/test'

// Saves that take a moment, as they do in the desktop app. Rust is played by a small stand-in: files are
// kept in memory, and a command can be held (window.hold) and let go (window.release), so a test can act
// while it runs. What the real commands do is tested in src-tauri.

declare global { interface Window { disk: Record<string, string>; hold: (command: string) => void; release: (command: string) => void; held: (command: string) => boolean; calls: Record<string, number>; protect: boolean } }

async function start(page: Page, settings: object = {}, files: Record<string, string> = { 'b.py': 'bravo = 1\n', 'a.py': 'alpha = 1\n' }) {
  const selected = Object.keys(files).at(-1)!
  await page.addInitScript(([settings, files, selected]) => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off', openOnStart: 'last', aiProvider: 'openai', aiAutoApprove: true, ...settings }))
    // Every file is open, as they were last time.
    localStorage.setItem('still.session./test', JSON.stringify({ files: Object.keys(files), selected, lines: {} }))
    window.disk = files
    const gates = new Map<string, { promise: Promise<void>; open: () => void; waiting: boolean }>()
    window.hold = command => { let open = () => {}; const promise = new Promise<void>(resolve => { open = resolve }); gates.set(command, { promise, open, waiting: false }) }
    window.release = command => { gates.get(command)?.open(); gates.delete(command) }
    window.held = command => Boolean(gates.get(command)?.waiting)
    const entries = () => Object.keys(window.disk).map(path => ({ path, name: path, directory: false }))
    const project = { name: 'Test', root: '/test' }
    const write = ({ path, contents, previous }: Record<string, string>) => {
      if (previous !== null && window.disk[path] !== undefined && window.disk[path] !== previous) throw new Error('changed on disk')
      window.disk[path] = contents
    }
    let calls = 0
    const answered = new Set<string>()
    window.calls = {}
    type Args = Record<string, string>
    let approved: Args | null = null
    const commands: Record<string, (args: Args) => unknown> = {
      home_state: () => ({ projectsRoot: '/', suggestedRoot: '/', projects: [] }),
      launch_target: () => ({ path: '/test', directory: true }),
      open_project: () => project,
      trust_check: () => ({ state: 'trusted', parent: null, found: [] }),
      list_directory: entries, list_files: entries,
      read_file: ({ path }) => { if (!(path in window.disk)) throw new Error('missing'); return window.disk[path] },
      read_file_checked: ({ path }) => { if (!(path in window.disk)) throw new Error('missing'); return { contents: window.disk[path], sensitive: false } },
      agent_check: () => ({ sensitive: Boolean(window.protect), matched: '' }),
      agent_read: ({ path }) => window.disk[path],
      save_file: write, agent_write: write,
      agent_prepare: ({ path }) => {
        const before = window.disk[path], after = before.replace('alpha = 1', 'alpha = 2')
        approved = { path, contents: after, previous: before }
        return { id: 'op', status: 'ready', before, after, sensitive: true }
      },
      agent_commit: () => { write(approved!); return { contents: null } },
      format_code: ({ path, source }) => path.endsWith('.md') ? { text: '# formatted as Markdown', tool: 'fake', hint: null } : ({ text: source.replace(/ +=/g, ' ='), tool: 'fake', hint: null }),
      git_status: () => ({ branch: null, changes: [] }),
      detect_runtimes: () => ({ python: null, pythonVenv: false, java: null, shell: 'Shell' }),
      git_log: () => [], history_list: () => [], ssh_forward_list: () => [], detect_shells: () => [],
      package_state: () => ({ manifests: [], installed: [], environment: null, warning: null }),
      backup_read: () => '[]', backup_write: () => ({}),
      // The provider: one edit of a.py, then a closing word.
      ai_key_status: () => true,
      ai_fetch_start: () => ({ status: 200, statusText: 'OK', headers: [['content-type', 'text/event-stream']] }),
      ai_fetch_read: ({ id }) => {
        if (answered.has(id)) return new ArrayBuffer(0)
        answered.add(id)
        const delta = answered.size === 1 ? { tool_calls: [{ index: 0, id: 'c1', function: { name: 'edit_file', arguments: JSON.stringify({ path: 'a.py', old_text: 'alpha = 1', new_text: 'alpha = 2' }) } }] } : { content: 'Done.' }
        return new TextEncoder().encode('data: ' + JSON.stringify({ choices: [{ delta }] }) + '\n\ndata: [DONE]\n\n').buffer
      },
    }
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
        transformCallback: () => ++calls, unregisterCallback: () => {}, convertFileSrc: (path: string) => path,
        invoke: async (command: string, args: Args) => {
          const result = commands[command]?.(args) ?? null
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
  await expect(page.locator('.tab')).toHaveCount(Object.keys(files).length)
  await expect(tab(page, selected)).toHaveClass(/is-active/)
  await expectText(page, files[selected])
}

const tab = (page: Page, path: string) => page.locator('.tab').filter({ hasText: path })
const content = (page: Page) => page.locator('.pane.is-current .cm-content')
const expectText = (page: Page, text: string) => expect.poll(async () => (await page.locator('.pane.is-current .cm-line').allInnerTexts()).map(line => line.replace(/[\n\u200b]/g, '')).join('\n')).toBe(text)
const disk = (page: Page) => page.evaluate(() => window.disk)
const held = (page: Page, command: string) => expect.poll(() => page.evaluate(command => window.held(command), command)).toBe(true)

async function typeAtEnd(page: Page, text: string) {
  await content(page).click()
  await page.keyboard.press('Control+End')
  await page.keyboard.type(text)
}
async function askForEdit(page: Page) {
  await page.keyboard.press('Control+Shift+A')
  await page.locator('.chat-modes button', { hasText: 'Agent' }).click()
  await page.locator('.chat textarea').fill('Please')
  await page.locator('.chat textarea').press('Enter')
}

/** The window gets focus again, and the open files have been read back. */
async function comeBack(page: Page) {
  const reads = () => page.evaluate(() => (window.calls.read_file ?? 0) + (window.calls.read_file_checked ?? 0))
  const before = await reads()
  await page.evaluate(() => { dispatchEvent(new Event('focus')) })
  // Two open files, each read by both refreshes.
  await expect.poll(reads).toBeGreaterThanOrEqual(before + 4)
}

test('switching tabs while a file is being formatted never saves the other file’s text in it', async ({ page }) => {
  await start(page, { formatOnSave: true })
  await typeAtEnd(page, 'mine   = 1')
  await page.evaluate(() => window.hold('format_code'))
  await page.keyboard.press('Control+s')
  await held(page, 'format_code')
  await tab(page, 'b.py').locator('.tab-select').click()
  await expectText(page, 'bravo = 1\n')
  await page.evaluate(() => window.release('format_code'))
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine   = 1')
  expect((await disk(page))['b.py']).toBe('bravo = 1\n')
  await tab(page, 'a.py').locator('.tab-select').click()
  await expectText(page, 'alpha = 1\nmine   = 1')
})

test('format on save still formats the file it saves', async ({ page }) => {
  await start(page, { formatOnSave: true })
  await typeAtEnd(page, 'mine   = 1')
  await page.keyboard.press('Control+s')
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine = 1')
  await expectText(page, 'alpha = 1\nmine = 1')
})

test('an edit by the assistant while a file is being formatted is kept', async ({ page }) => {
  await start(page, { formatOnSave: true })
  await typeAtEnd(page, 'mine   = 1')
  await page.evaluate(() => window.hold('format_code'))
  await page.keyboard.press('Control+s')
  await held(page, 'format_code')
  await askForEdit(page)
  await expectText(page, 'alpha = 2\nmine   = 1')
  await page.evaluate(() => window.release('format_code'))
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 2\nmine   = 1')
})

test('typing while the assistant’s edit is being saved is kept, unsaved', async ({ page }) => {
  await start(page)
  await page.evaluate(() => window.hold('agent_write'))
  await askForEdit(page)
  await held(page, 'agent_write')
  await typeAtEnd(page, 'mine = 1')
  await page.evaluate(() => window.release('agent_write'))
  await expectText(page, 'alpha = 2\nmine = 1')
  expect((await disk(page))['a.py']).toBe('alpha = 2\n')
  await expect(tab(page, 'a.py').locator('.tab-close.dirty')).toHaveCount(1)
})

test('coming back to Still while the assistant’s edit is being saved keeps its undo step', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'x')
  await page.keyboard.press('Control+s')
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nx')
  await page.evaluate(() => window.hold('agent_write'))
  await askForEdit(page)
  await held(page, 'agent_write')
  await comeBack(page)
  await page.evaluate(() => window.release('agent_write'))
  await expectText(page, 'alpha = 2\nx')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, 'alpha = 1\nx')
})

test('coming back to Still while an approved edit of a protected file is being saved keeps its undo step', async ({ page }) => {
  await start(page)
  await page.evaluate(() => { window.protect = true })
  await typeAtEnd(page, 'x')
  await page.keyboard.press('Control+s')
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nx')
  await askForEdit(page)
  await page.evaluate(() => window.hold('agent_commit'))
  await page.getByRole('button', { name: 'Apply' }).click()
  await held(page, 'agent_commit')
  await comeBack(page)
  await page.evaluate(() => window.release('agent_commit'))
  await expectText(page, 'alpha = 2\nx')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, 'alpha = 1\nx')
})

test('switching tabs during save all formats each file as itself', async ({ page }) => {
  await start(page, { formatOnSave: true }, { 'b.py': 'bravo = 1\n', 'a.py': 'alpha = 1\n', 'n.md': '# Notes\n' })
  await tab(page, 'a.py').locator('.tab-select').click()
  await expectText(page, 'alpha = 1\n')
  await typeAtEnd(page, 'mine   = 1')
  await tab(page, 'b.py').locator('.tab-select').click()
  await expectText(page, 'bravo = 1\n')
  await typeAtEnd(page, 'x   = 1')
  await tab(page, 'n.md').locator('.tab-select').click()
  await expectText(page, '# Notes\n')
  await page.evaluate(() => window.hold('save_file'))
  await page.keyboard.press('Control+Shift+s')
  await held(page, 'save_file')
  await tab(page, 'a.py').locator('.tab-select').click()
  await expectText(page, 'alpha = 1\nmine   = 1')
  await page.evaluate(() => window.release('save_file'))
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine = 1')
  expect((await disk(page))['n.md']).toBe('# Notes\n')
})
