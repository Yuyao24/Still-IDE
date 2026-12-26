import { test, expect, type Page } from '@playwright/test'

// Finding a deleted file and putting it back. Rust is played by a small stand-in that keeps files in
// memory; what the real commands do is tested in src-tauri.

interface Saved { path: string; deleted: number | null; versions: { id: string; time: number; size: number }[] }
declare global { interface Window { project: Record<string, string>; restores: Record<string, unknown>[] } }

const at = (days: number, hour: number, minute: number) => { const date = new Date(); date.setDate(date.getDate() - days); date.setHours(hour, minute, 0, 0); return date.getTime() }
const version = (time: number, size: number) => ({ id: String(time), time, size })
const deleted: Saved[] = [
  { path: 'src/orbit.py', deleted: at(0, 0, 1), versions: [version(at(0, 0, 0), 1126), version(at(1, 20, 15), 614)] },
  { path: 'tests/planet_test.py', deleted: at(1, 9, 0), versions: [version(at(1, 8, 0), 700)] },
  { path: 'notes.md', deleted: null, versions: [version(at(2, 8, 0), 300)] },
]

async function start(page: Page, list = deleted) {
  await page.addInitScript((list) => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off', openOnStart: 'last' }))
    localStorage.setItem('still.session./test', JSON.stringify({ files: ['app.py'], selected: 'app.py', lines: {} }))
    window.project = { 'app.py': 'app = 1\n' }
    window.restores = []
    const folder = (at: string) => {
      const found = new Map<string, boolean>()
      for (const path of Object.keys(window.project)) {
        if (at && !path.startsWith(at + '/')) continue
        const [name, ...rest] = path.slice(at ? at.length + 1 : 0).split('/')
        found.set(name, rest.length > 0)
      }
      return [...found].map(([name, directory]) => ({ path: at ? at + '/' + name : name, name, directory }))
    }
    const text = (path: string, id: string) => `# ${path}\nversion = ${list.find(file => file.path === path)!.versions.findIndex(version => version.id === id)}\n`
    const commands: Record<string, (args: Record<string, string>) => unknown> = {
      home_state: () => ({ projectsRoot: '/', suggestedRoot: '/', projects: [] }),
      launch_target: () => ({ path: '/test', directory: true }),
      open_project: () => ({ name: 'Orbit Lab', root: '/test' }),
      trust_check: () => ({ state: 'trusted', parent: null, found: [] }),
      list_directory: ({ path }) => folder(path ?? ''),
      list_files: () => Object.keys(window.project).map(path => ({ path, name: path.split('/').at(-1), directory: false })),
      read_file: ({ path }) => { if (!(path in window.project)) throw new Error('missing'); return window.project[path] },
      read_file_checked: ({ path }) => { if (!(path in window.project)) throw new Error('missing'); return { contents: window.project[path], sensitive: false } },
      file_stamps: ({ paths }) => [...paths].map(path => path in window.project ? { state: 'file', modified: 0, size: window.project[path].length } : { state: 'missing', modified: null, size: 0 }),
      git_status: () => ({ branch: null, changes: [] }),
      detect_runtimes: () => ({ python: null, pythonVenv: false, java: null, shell: 'Shell' }),
      git_log: () => [], history_list: () => [], ssh_forward_list: () => [], detect_shells: () => [],
      package_state: () => ({ manifests: [], installed: [], environment: null, warning: null }),
      backup_read: () => '[]', backup_write: () => ({}),
      history_deleted: () => list,
      history_read: ({ path, id }) => text(path, id),
      history_restore: args => {
        if (args.to in window.project && !args.replace) return false
        window.restores.push(args)
        window.project[args.to] = text(args.path, args.id)
        return true
      },
    }
    let calls = 0
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
        transformCallback: () => ++calls, unregisterCallback: () => {}, convertFileSrc: (path: string) => path,
        invoke: async (command: string, args: Record<string, string>) => commands[command]?.(args) ?? null,
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    })
  }, list)
  await page.goto('/')
  await expect(page.locator('.tab', { hasText: 'app.py' })).toHaveClass(/is-active/)
}

const screen = (page: Page) => page.getByRole('dialog', { name: 'Deleted files' })
async function open(page: Page) {
  await page.keyboard.press('Control+Shift+P')
  await page.keyboard.type('Deleted files')
  await page.keyboard.press('Enter')
  await expect(screen(page)).toBeVisible()
}

test('a deleted file is found, looked at and put back in its folder', async ({ page }) => {
  await start(page)
  await open(page)
  // The latest one is open at its last version.
  await expect(screen(page).locator('.full-main-head')).toContainText('Last version, saved today at')
  await expect(screen(page).locator('.cm-content')).toContainText('version = 0')
  await expect(screen(page).getByRole('button', { name: /notes\.md/ })).toContainText('Orbit Lab · last saved')
  // Typing searches; it never reaches the editor behind the screen.
  await expect(screen(page).getByLabel('Find a deleted file')).toBeFocused()
  await page.keyboard.type('ORB')
  await expect(screen(page).locator('.history-row')).toHaveCount(1)
  await screen(page).getByRole('button', { name: /^Yesterday, / }).click()
  await expect(screen(page).locator('.full-main-head')).toContainText('Saved yesterday at')
  await expect(screen(page).locator('.cm-content')).toContainText('version = 1')
  await screen(page).getByRole('button', { name: 'Restore this version' }).click()
  await expect(screen(page)).toBeHidden()
  await expect(page.locator('.tab', { hasText: 'orbit.py' })).toHaveClass(/is-active/)
  await expect(page.locator('.tree-row', { hasText: 'orbit.py' })).toBeVisible()
  await expect(page.locator('.toast', { hasText: 'orbit.py is back in src.' })).toBeVisible()
})

test('a newer file with the same name is only replaced when asked', async ({ page }) => {
  await start(page)
  await page.evaluate(() => { window.project['src/orbit.py'] = 'newer\n' })
  await open(page)
  const restore = screen(page).getByRole('button', { name: 'Restore this version' })
  const question = page.getByRole('dialog', { name: 'orbit.py is already in src' })
  await restore.click()
  await expect(question).toBeVisible()
  // Escape closes the question, not the screen.
  await page.keyboard.press('Escape')
  await expect(question).toBeHidden()
  await expect(screen(page)).toBeVisible()
  expect(await page.evaluate(() => window.project['src/orbit.py'])).toBe('newer\n')
  // Under another name.
  await restore.click()
  await question.getByRole('button', { name: 'Restore as…' }).click()
  await expect(page.getByRole('dialog', { name: 'Restore as' }).getByRole('textbox')).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(screen(page)).toBeVisible()
  await restore.click()
  await question.getByRole('button', { name: 'Restore as…' }).click()
  await expect(page.getByRole('dialog', { name: 'Restore as' }).getByRole('textbox')).toBeFocused()
  await page.keyboard.type('orbit_old') // the name is selected, without its folder and ending
  await page.keyboard.press('Enter')
  await expect(page.locator('.tab', { hasText: 'orbit_old.py' })).toHaveClass(/is-active/)
  expect(await page.evaluate(() => window.project['src/orbit.py'])).toBe('newer\n')
  // Replaced.
  await open(page)
  await restore.click()
  await question.getByRole('button', { name: 'Replace it' }).click()
  await expect(page.locator('.toast', { hasText: 'orbit.py is back in src.' })).toBeVisible()
  expect(await page.evaluate(() => window.restores.map(({ to, replace }) => [to, replace]))).toEqual([['src/orbit_old.py', false], ['src/orbit.py', true]])
})

test('typing never reaches the editor behind a full screen', async ({ page }) => {
  await start(page)
  await page.locator('.cm-content').click()
  await page.keyboard.press('Control+Shift+P')
  await page.keyboard.type('pull requests')
  await page.keyboard.press('Enter')
  await expect(page.getByRole('dialog', { name: 'Pull requests' })).toBeVisible()
  await page.keyboard.type('orbit')
  await expect(page.locator('.pane .cm-content')).toHaveText('app = 1')
})

test('nothing deleted', async ({ page }) => {
  await start(page, [])
  await open(page)
  await expect(screen(page)).toContainText('No deleted files. When you delete a file you saved in Still, its versions stay here for a week.')
})

test('the project’s right-click menu opens it', async ({ page }) => {
  await start(page)
  await page.locator('.project-row').click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Deleted files…' }).click()
  await expect(screen(page)).toBeVisible()
})
