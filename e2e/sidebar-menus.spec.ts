import { test, expect, type Page } from '@playwright/test'

// The sidebar, the right-click menus and the New file window. The first half runs in the browser preview;
// the second plays Rust with a small stand-in, for what only the desktop app offers.

declare global { interface Window { disk: Record<string, string>; log: [string, Record<string, unknown>][]; clip: string } }
const settings = { settingsVersion: 4, introSeen: true, autoSave: 'off', openOnStart: 'last' }
const menu = (page: Page) => page.locator('.menu:not(.is-exiting)')
const pick = (page: Page, name: string) => page.getByRole('menuitem', { name, exact: false }).first().click()
const row = (page: Page, path: string) => page.locator(`.tree-row[title="${path}"]`)
const labels = async (page: Page) => { await expect(menu(page)).toBeVisible(); return menu(page).locator('.menu-label').allInnerTexts() }
const field = (page: Page) => page.getByLabel('Name and folder')
const help = (page: Page) => page.locator('#new-file-help')
const create = (page: Page) => page.getByRole('button', { name: 'Create file' })

test.describe('preview', () => {
  const files = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem('still.preview.files') ?? '{}') as Record<string, string>)
  test.beforeEach(async ({ page }) => {
    await page.addInitScript(settings => { localStorage.setItem('still.settings', JSON.stringify(settings)) }, settings)
    await page.goto('/')
    await page.getByText('Orbit Lab').first().click()
    await expect(page.locator('.tab').first()).toBeVisible()
  })

  test('the sidebar’s icons and X stay where they are in every view, at any width', async ({ page }) => {
    const places = () => page.evaluate(() => [...document.querySelectorAll('.side-tabs svg, .side-close svg')].map(icon => icon.getBoundingClientRect().x))
    const tabs = page.getByRole('tablist', { name: 'Sidebar views' }).getByRole('tab')
    await expect(tabs).toHaveCount(5)
    const round = async () => {
      const first = await places()
      for (let index = 0; index < 5; index++) {
        await tabs.nth(index).click()
        await expect(tabs.nth(index)).toHaveAttribute('aria-selected', 'true')
        expect(await places()).toEqual(first)
      }
      const inside = await page.evaluate(() => document.querySelector('.side-close')!.getBoundingClientRect().right <= document.querySelector('.slot-side .island')!.getBoundingClientRect().right)
      expect(inside).toBe(true)
    }
    await round()
    const edge = (await page.locator('[role=separator][aria-orientation=vertical]').first().boundingBox())!
    await page.mouse.move(edge.x + edge.width / 2, edge.y + 200)
    await page.mouse.down()
    await page.mouse.move(40, edge.y + 200, { steps: 5 })
    await page.mouse.up()
    await expect(page.locator('.bench')).not.toHaveClass(/is-resizing/)
    await page.waitForTimeout(400)
    await round()
  })

  test('an icon shows its name and shortcut on hover', async ({ page }) => {
    const packages = page.getByRole('tab', { name: 'Packages' })
    await packages.hover()
    await expect.poll(() => packages.evaluate(node => { const tip = getComputedStyle(node, '::before'); return tip.content + ' ' + tip.opacity })).toBe('"Packages · Ctrl+Shift+U" 1')
  })

  test('nothing of the sidebar shows while the editor is maximised', async ({ page }) => {
    await page.locator('.tab-max').click()
    const island = page.locator('.slot-side .island')
    await expect(island).toHaveAttribute('inert', '')
    await expect.poll(() => page.locator('.slot-side').evaluate(node => node.getBoundingClientRect().width)).toBe(0)
    await expect(page.getByRole('tab', { name: 'Packages' })).toHaveCount(0)
    // Asking for it brings the window back.
    await page.keyboard.press('Control+b')
    await expect(page.getByRole('tab', { name: 'Packages' })).toBeVisible()
    await expect(island).not.toHaveAttribute('inert', '')
  })

  test('the button starts in the project, a right-click in the clicked folder', async ({ page }) => {
    await page.locator('.side-head button').first().click()
    await expect(field(page)).toHaveValue('Orbit Lab/untitled.py')
    await expect(field(page)).toBeFocused()
    await expect.poll(() => page.evaluate(() => getSelection()!.toString())).toBe('untitled')
    await page.keyboard.press('Escape')
    await expect(field(page)).toHaveCount(0)
    for (const path of ['src', 'src/app.py']) {
      await row(page, path).click({ button: 'right' })
      await pick(page, 'New file…')
      await expect(field(page)).toHaveValue('Orbit Lab/src/untitled.py')
      await page.getByRole('button', { name: 'Cancel' }).click()
    }
  })

  test('type and ending follow each other, new folders are made, and the type is remembered', async ({ page }) => {
    await row(page, 'src').click({ button: 'right' })
    await pick(page, 'New file…')
    await page.getByRole('radio', { name: /^Java\b/ }).click()
    await expect(field(page)).toHaveValue('Orbit Lab/src/untitled.java')
    await page.keyboard.type('models/planets/Planet')
    await expect(help(page)).toHaveText('Creates the folders models and planets too.')
    await page.getByRole('radio', { name: 'Record' }).click()
    await field(page).press('Enter')
    await expect(page.locator('.tab.is-active')).toContainText('Planet.java')
    await expect(row(page, 'src/models/planets/Planet.java')).toBeVisible()
    expect((await files(page))['src/models/planets/Planet.java']).toContain('public record Planet()')
    await page.locator('.side-head button').first().click()
    await expect(field(page)).toHaveValue('Orbit Lab/untitled.java')
    await field(page).fill('Orbit Lab/notes.md')
    await expect(page.getByRole('radio', { name: /Markdown/ })).toHaveAttribute('aria-checked', 'true')
  })

  test('a name that is taken can’t be created', async ({ page }) => {
    await page.locator('.side-head button').first().click()
    await field(page).fill('Orbit Lab/src/app.py')
    await expect(help(page)).toHaveText('There is already an app.py in src. Pick another name.')
    await expect(create(page)).toBeDisabled()
    await field(page).press('Enter')
    await expect(field(page)).toBeVisible()
    await field(page).fill('Orbit Lab/src/app2.py')
    await expect(create(page)).toBeEnabled()
  })

  test('copy, cut, paste and duplicate', async ({ page }) => {
    await row(page, 'README.md').click({ button: 'right' })
    await expect(page.getByRole('menuitem', { name: 'Paste' })).toBeDisabled()
    await pick(page, 'Duplicate')
    await expect(row(page, 'README copy.md')).toBeVisible()
    // With the keys, from the row the menu gives back.
    await row(page, 'README copy.md').focus()
    await page.keyboard.press('Control+x')
    await row(page, 'src').click({ button: 'right' })
    await pick(page, 'Paste')
    await expect(row(page, 'src/README copy.md')).toBeVisible()
    await expect(row(page, 'README copy.md')).toHaveCount(0)
    await row(page, 'README.md').focus()
    await page.keyboard.press('Control+c')
    await row(page, 'tests').focus()
    await page.keyboard.press('Control+v')
    await expect(row(page, 'tests/README.md')).toBeVisible()
    await expect(row(page, 'README.md')).toBeVisible()
  })

  test('search stays in the folder it was asked from', async ({ page }) => {
    await row(page, 'tests').click({ button: 'right' })
    await pick(page, 'Search in this folder…')
    const box = page.getByPlaceholder('Search in tests')
    await expect(box).toBeFocused()
    await box.fill('import')
    const found = page.locator('.side-body')
    await expect(found).toContainText('test_orbit.py')
    await expect(found).not.toContainText('dataclasses')
    // Asked for any other way, it is the whole project again.
    await page.keyboard.press('Control+Shift+f')
    await page.keyboard.press('Control+Shift+f')
    await expect(found).toContainText('dataclasses')
  })

  test('the row a menu belongs to is marked, and has the focus again after', async ({ page }) => {
    await row(page, 'src').click({ button: 'right' })
    await expect(row(page, 'src')).toHaveAttribute('data-menu', '')
    await page.keyboard.press('Escape')
    await expect(row(page, 'src')).not.toHaveAttribute('data-menu', '')
    await expect(row(page, 'src')).toBeFocused()
  })

  test('a long menu fits and scrolls in the smallest window', async ({ page }) => {
    await page.setViewportSize({ width: 760, height: 500 })
    await row(page, 'src/app.py').click({ button: 'right' })
    await expect(menu(page)).toBeVisible()
    const box = (await menu(page).boundingBox())!
    expect(box.y + box.height).toBeLessThanOrEqual(500)
    await pick(page, 'Copy relative path')
    await expect(menu(page)).toHaveCount(0)
  })

  test('the type can be changed with the arrow keys', async ({ page }) => {
    await page.locator('.side-head button').first().click()
    await page.getByRole('radio', { name: /Python/ }).focus()
    await page.keyboard.press('ArrowRight')
    await expect(page.getByRole('radio', { name: /^Java\b/ })).toBeFocused()
    await expect(field(page)).toHaveValue('Orbit Lab/untitled.java')
  })

  test('changes since the last commit open beside each other from a tab', async ({ page }) => {
    await page.locator('.tab', { hasText: 'app.py' }).click({ button: 'right' })
    await pick(page, 'Changes since last commit')
    await expect(page.locator('.tab')).toHaveCount(4)
    // A comparison can't be renamed or compared again.
    await page.locator('.tab.is-active').click({ button: 'right' })
    const offered = await labels(page)
    expect(offered).not.toContain('Rename…')
    expect(offered).not.toContain('Changes since last commit')
  })
})

test.describe('desktop', () => {
  async function start(page: Page, files: Record<string, string> = { '.gitignore': 'dist\n', 'src/a.py': 'alpha = 2\n', 'new.txt': 'n\n' }) {
    await page.addInitScript(([settings, files]) => {
      localStorage.setItem('still.settings', JSON.stringify({ ...settings, aiProvider: 'openai' }))
      localStorage.setItem('still.session./test', JSON.stringify({ files: ['src/a.py'], selected: 'src/a.py', lines: {} }))
      Object.assign(window, { disk: files, log: [], clip: '' })
      type Args = Record<string, string>
      const list = (at: string) => {
        const found = new Map<string, object>()
        for (const path of Object.keys(window.disk)) {
          if (at && !path.startsWith(at + '/')) continue
          const [name, ...rest] = (at ? path.slice(at.length + 1) : path).split('/')
          found.set(name, { path: (at ? at + '/' : '') + name, name, directory: rest.length > 0 })
        }
        if (at === 'outside' && found.size) throw new Error('The path points outside the workspace.')
        if (at && !found.size) throw new Error('It wasn\'t found. It may have been moved, renamed or deleted.')
        return [...found.values()]
      }
      let calls = 0
      const answered = new Set<string>()
      const commands: Record<string, (args: Args) => unknown> = {
        home_state: () => ({ projectsRoot: '/', suggestedRoot: '/', projects: [] }),
        launch_target: () => ({ path: '/test', directory: true }),
        open_project: () => ({ name: 'Test', root: '/test' }),
        trust_check: () => ({ state: 'trusted', parent: null, found: [] }),
        list_directory: ({ path }) => list(path),
        list_files: () => Object.keys(window.disk).map(path => ({ path, name: path.split('/').at(-1), directory: false })),
        find_files: () => ({ files: Object.keys(window.disk), rest: null }),
        read_file: ({ path }) => { if (!(path in window.disk)) throw new Error('missing'); return window.disk[path] },
        read_file_checked: ({ path }) => { if (!(path in window.disk)) throw new Error('missing'); return { contents: window.disk[path], sensitive: false } },
        save_file: ({ path, contents }) => { window.disk[path] = contents },
        create_file: ({ path }) => { window.disk[path] = '' },
        copy_path: async ({ from, to }) => { await new Promise(resolve => setTimeout(resolve, 200)); if (to in window.disk) throw new Error('exists'); window.disk[to] = window.disk[from] },
        rename_path: async ({ from, to }) => { await new Promise(resolve => setTimeout(resolve, 200)); if (to in window.disk) throw new Error('exists'); window.disk[to] = window.disk[from]; delete window.disk[from] },
        delete_path: ({ path }) => { for (const file of Object.keys(window.disk)) if (file === path || file.startsWith(path + '/')) delete window.disk[file] },
        git_status: () => ({ branch: 'main', changes: [{ path: 'src/a.py', index: ' ', worktree: 'M' }, { path: 'new.txt', index: '?', worktree: '?' }] }),
        git_head_text: () => 'alpha = 1\n',
        git_branches: () => ({ current: 'main', local: ['main', ...Array.from({ length: 30 }, (_, index) => 'topic-' + index)], remote: ['origin/main', 'origin/topic-3', 'origin/orbit-3d'] }),
        git_remote_url: () => 'https://github.com/someone/test.git',
        detect_runtimes: () => ({ python: null, pythonVenv: false, java: null, shell: 'Shell' }),
        git_log: () => [], history_list: () => [], ssh_forward_list: () => [], detect_shells: () => [],
        package_state: () => ({ manifests: [], installed: [], environment: null, warning: null }),
        backup_read: () => '[]', backup_write: () => ({}),
        'plugin:clipboard-manager|write_text': ({ text }) => { window.clip = text },
        'plugin:clipboard-manager|read_text': () => window.clip,
        ai_key_status: () => true,
        ai_fetch_start: () => ({ status: 200, statusText: 'OK', headers: [['content-type', 'text/event-stream']] }),
        ai_fetch_read: ({ id }) => {
          if (answered.has(id)) return new ArrayBuffer(0)
          answered.add(id)
          return new TextEncoder().encode('data: ' + JSON.stringify({ type: 'response.output_text.delta', delta: 'It is **bold**.' }) + '\n\ndata: {"type":"response.completed"}\n\n').buffer
        },
      }
      Object.assign(window, {
        isTauri: true,
        __TAURI_INTERNALS__: {
          metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
          transformCallback: () => ++calls, unregisterCallback: () => {}, convertFileSrc: (path: string) => path,
          invoke: async (command: string, args: Args) => { window.log.push([command, args]); return commands[command]?.(args) ?? null },
        },
        __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      })
    }, [settings, files] as const)
    await page.goto('/')
    await expect(page.locator('.tab.is-active')).toContainText('a.py')
    await expect(row(page, 'new.txt')).toBeVisible()
  }
  const called = (page: Page, command: string) => page.evaluate(command => window.log.filter(item => item[0] === command).map(item => item[1]), command)
  const openGit = (page: Page) => page.getByRole('tab', { name: /^Git\b/ }).click()

  test('a file and its tab offer the same history', async ({ page }) => {
    await start(page)
    const shared = ['History of this file…', 'Changes since last commit', 'Duplicate', 'Rename…', 'Copy path', 'Copy relative path', 'Reveal in file manager']
    for (const target of [row(page, 'src/a.py'), page.locator('.tab', { hasText: 'a.py' })]) {
      await target.click({ button: 'right' })
      expect(await labels(page)).toEqual(expect.arrayContaining(shared))
      await page.keyboard.press('Escape')
    }
    await row(page, 'src/a.py').click({ button: 'right' })
    await pick(page, 'History of this file…')
    await expect.poll(async () => (await called(page, 'history_list')).at(-1)).toMatchObject({ path: 'src/a.py' })
    // A new file isn't in the last commit, so there is nothing to compare it with.
    await page.keyboard.press('Escape')
    await row(page, 'new.txt').click({ button: 'right' })
    expect(await labels(page)).not.toContain('Changes since last commit')
  })

  test('a terminal opens in the clicked folder, with its own menu', async ({ page }) => {
    await start(page)
    await row(page, 'src').click({ button: 'right' })
    await pick(page, 'Open in terminal')
    await expect.poll(async () => JSON.stringify(await called(page, 'terminal_start'))).toContain('/test/src')
    await page.evaluate(() => { window.clip = 'pasted' })
    await page.locator('.xterm:visible').click({ button: 'right' })
    expect(await labels(page)).toEqual(['Paste', 'Select all', 'Clear', 'New terminal', 'Close this terminal'])
    await pick(page, 'Paste')
    await expect.poll(async () => JSON.stringify(await called(page, 'terminal_write'))).toContain('pasted')
    await page.locator('.xterm:visible').click({ button: 'right' })
    await pick(page, 'Close this terminal')
    await expect(page.locator('.xterm')).toHaveCount(0)
  })

  test('closing a menu gives the focus back', async ({ page }) => {
    await start(page)
    const back = async (open: () => Promise<void>, holder: string) => {
      await open()
      await expect(menu(page)).toBeVisible()
      await page.keyboard.press('Escape')
      await expect.poll(() => page.evaluate(holder => Boolean(document.activeElement?.matches(holder)), holder)).toBe(true)
    }
    await back(() => page.locator('.tab', { hasText: 'a.py' }).click({ button: 'right' }), '.tab-select')
    await openGit(page)
    await back(() => page.locator('.branch-button').click(), '.branch-button')
    await page.keyboard.press('Control+j')
    await page.locator('.drawer-tabs .drawer-tab', { hasText: 'Terminal' }).click()
    await expect(page.locator('.xterm:visible')).toBeVisible()
    await back(() => page.locator('.xterm:visible').click({ button: 'right' }), '.xterm-helper-textarea')
  })

  test('deleting an open folder doesn’t say it wasn’t found', async ({ page }) => {
    await start(page, { 'src/a.py': 'alpha = 1\n', 'linked/deep/b.py': 'b = 1\n', 'new.txt': 'n\n' })
    await row(page, 'linked').click()
    await row(page, 'linked/deep').click()
    await expect(row(page, 'linked/deep/b.py')).toBeVisible()
    await row(page, 'linked').click({ button: 'right' })
    await page.getByRole('menuitem', { name: 'Move to trash' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Move to trash' }).click()
    await expect(page.getByText('linked was moved to the trash.').first()).toBeVisible()
    await expect(row(page, 'linked')).toHaveCount(0)
    await expect(page.getByText('It wasn\'t found')).toHaveCount(0)
    const listed = (await called(page, 'list_directory')).map(args => args.path)
    expect(listed.slice(listed.lastIndexOf('linked') + 1)).toContain('src')
  })

  test('coming back to the window doesn’t repeat why an open folder can’t be listed', async ({ page }) => {
    await start(page, { 'src/a.py': 'alpha = 1\n', 'outside/b.py': 'b = 1\n', 'new.txt': 'n\n' })
    await row(page, 'outside').click()
    const said = page.locator('.toast', { hasText: 'The path points outside the workspace.' })
    await expect(said).toBeVisible()
    // Moving to the trash can take the focus from the window for a moment, on Windows.
    const refreshed = (await called(page, 'list_files')).length
    await page.evaluate(() => window.dispatchEvent(new Event('focus')))
    await expect.poll(async () => (await called(page, 'list_files')).length).toBeGreaterThan(refreshed)
    await expect(said).toBeVisible()
    await expect(said.locator('.note-times')).toHaveCount(0)
  })

  test('two quick pastes make two copies, and a failed move can be tried again', async ({ page }) => {
    await start(page, { 'a.py': 'one\n', 'src/a.py': 'two\n', 'new.txt': 'n\n' })
    await row(page, 'new.txt').focus()
    await page.keyboard.press('Control+c')
    await page.keyboard.press('Control+v')
    await page.keyboard.press('Control+v')
    await expect.poll(() => page.evaluate(() => Object.keys(window.disk))).toEqual(expect.arrayContaining(['new copy.txt', 'new copy 2.txt']))
    await row(page, 'a.py').focus()
    await page.keyboard.press('Control+x')
    await row(page, 'src').focus()
    await page.keyboard.press('Control+v')
    await expect.poll(() => called(page, 'rename_path')).toHaveLength(1)
    await row(page, 'src').click({ button: 'right' })
    await expect(page.getByRole('menuitem', { name: 'Paste' })).toBeEnabled()
    await page.keyboard.press('Escape')
    // Pasting a cut file twice in a hurry moves it once.
    await row(page, 'new.txt').focus()
    await page.keyboard.press('Control+x')
    await row(page, 'src').focus()
    await page.keyboard.press('Control+v')
    await page.keyboard.press('Control+v')
    await expect(row(page, 'src/new.txt')).toBeVisible()
    expect(await called(page, 'rename_path')).toHaveLength(2)
  })

  test('moving a file with the keys keeps what is typed meanwhile in a file that imports it', async ({ page }) => {
    await start(page, { 'src/a.py': 'import helper\n', 'helper.py': 'x = 1\n', 'new.txt': 'n\n', 'lib/b.py': 'import helper\n' })
    // Reading the project takes a while, as it does in a big one.
    await page.evaluate(() => {
      const tauri = (window as unknown as { __TAURI_INTERNALS__: { invoke: (command: string, args: object) => Promise<unknown> } }).__TAURI_INTERNALS__
      const invoke = tauri.invoke
      tauri.invoke = async (command, args) => { if (command === 'read_file') await new Promise(resolve => setTimeout(resolve, 1200)); return invoke(command, args) }
    })
    await row(page, 'helper.py').focus()
    await page.keyboard.press('Control+x')
    await row(page, 'src').focus()
    await page.keyboard.press('Control+v')
    await page.locator('.pane.is-current .cm-content').click()
    await page.keyboard.press('Control+End')
    await page.keyboard.type('typed = 1')
    const dialog = page.getByRole('dialog', { name: 'Move helper.py' })
    await expect(dialog.getByRole('button', { name: 'Cancel' })).toBeFocused()
    await dialog.getByRole('button', { name: 'Move and update imports' }).click()
    await expect(page.locator('.toast', { hasText: 'couldn’t be changed' })).toBeVisible()
    await expect(page.locator('.pane.is-current .cm-content')).toContainText('typed = 1')
    expect(await page.evaluate(() => window.disk['lib/b.py'])).not.toBe('import helper\n')
  })

  test('what a maximised sidebar opens comes to the front', async ({ page }) => {
    await start(page)
    await row(page, 'new.txt').focus()
    await page.keyboard.press('Control+Shift+m')
    await expect(page.locator('.bench')).toHaveClass(/max-side/)
    await row(page, 'new.txt').click({ button: 'right' })
    await pick(page, 'Open')
    await expect(page.locator('.bench')).not.toHaveClass(/max-side/)
    await expect(page.locator('.tab.is-active')).toContainText('new.txt')
  })

  test('a copy of a file with unsaved changes says so', async ({ page }) => {
    await start(page)
    await page.locator('.pane.is-current .cm-content').click()
    await page.keyboard.type('x')
    await page.locator('.tab.is-active').click({ button: 'right' })
    await pick(page, 'Duplicate')
    await expect(page.getByText('Copied as last saved.')).toBeVisible()
    expect(await page.evaluate(() => window.disk['src/a copy.py'])).toBe('alpha = 2\n')
  })

  test('a changed file’s menu fits its state', async ({ page }) => {
    await start(page)
    await openGit(page)
    const change = (name: string) => page.locator('.panel-row', { hasText: name })
    await change('a.py').click({ button: 'right' })
    expect(await labels(page)).toEqual(['Open changes', 'Open file', 'History of this file…', 'Stage', 'Discard changes…', 'Copy path', 'Copy relative path', 'Reveal in file manager'])
    await page.keyboard.press('Escape')
    await change('new.txt').click({ button: 'right' })
    expect(await labels(page)).toContain('Move to trash…')
    await pick(page, 'Add to .gitignore')
    await expect.poll(() => page.evaluate(() => window.disk['.gitignore'])).toBe('dist\n/new.txt\n')
  })

  test('every branch can be reached, and Enter alone switches nothing', async ({ page }) => {
    await start(page)
    await openGit(page)
    await page.locator('.branch-button').click()
    await expect(page.getByRole('option')).toHaveCount(33) // 31 here, 1 only on GitHub, and Create
    await expect(page.getByRole('group', { name: 'On GitHub' }).getByRole('option')).toHaveText(['origin/orbit-3d'])
    await page.keyboard.press('Enter')
    expect(await called(page, 'git_checkout')).toHaveLength(0)
    await page.keyboard.type('TOPIC-29')
    await expect(page.getByRole('option')).toHaveCount(2)
    await page.keyboard.press('Enter')
    await expect.poll(() => called(page, 'git_checkout')).toMatchObject([{ branch: 'topic-29', create: false }])
    await page.locator('.branch-button').click()
    await page.keyboard.type('my idea')
    await page.keyboard.press('Enter')
    await expect(page.getByLabel('Branch name')).toHaveValue('my-idea')
  })

  test('an answer can be copied, quoted, asked again and kept as a file', async ({ page }) => {
    await start(page)
    await page.keyboard.press('Control+Shift+A')
    const box = page.locator('.chat textarea')
    await box.fill('Is it bold?')
    await box.press('Enter')
    const answer = page.locator('.chat-turn.assistant')
    await expect(answer).toContainText('It is bold.')
    const choose = async (name: string) => { await answer.last().click({ button: 'right' }); await page.getByRole('menuitem', { name, exact: true }).click() }
    await choose('Copy message')
    await expect.poll(() => page.evaluate(() => window.clip)).toBe('It is bold.')
    await choose('Copy as Markdown')
    await expect.poll(() => page.evaluate(() => window.clip)).toBe('It is **bold**.')
    await choose('Quote in reply')
    await expect(box).toHaveValue('> It is bold.\n\n')
    await choose('Open as a new file')
    await expect(field(page)).toHaveValue('Test/untitled.md')
    await create(page).click()
    await expect.poll(() => page.evaluate(() => window.disk['untitled.md'])).toBe('It is **bold**.\n')
    await choose('Ask again')
    await expect(page.locator('.chat-turn.user')).toHaveCount(2)
    await expect(box).toHaveValue('> It is bold.\n\n')
  })
})
