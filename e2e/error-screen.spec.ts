import { test, expect, type Page } from '@playwright/test'

// What Still shows instead of a blank window. Rust is played by a small stand-in that survives a reload
// (it lives in sessionStorage); what the real commands do is tested in src-tauri.

type Stand = { settings: Record<string, unknown>; calls: { command: string; args: Record<string, unknown> }[]; broken: string[]; backup: string; opened: string[]; notice: string | null }
declare global { interface Window { stand: Stand; keep: () => void } }

async function start(page: Page, settings: object, more: Partial<Stand> = {}) {
  await page.addInitScript(([settings, more]) => {
    const saved = sessionStorage.getItem('stand')
    const stand: Stand = saved ? JSON.parse(saved) : { settings: { settingsVersion: 4, introSeen: true, ...settings }, calls: [], broken: [], backup: '[]', opened: [], notice: null, ...more }
    window.stand = stand
    window.keep = () => sessionStorage.setItem('stand', JSON.stringify(stand))
    window.keep()
    type Args = Record<string, unknown>
    const commands: Record<string, (args: Args) => unknown> = {
      settings_get: () => stand.settings,
      settings_set: ({ settings }) => { stand.settings = settings as Args },
      settings_notice: () => { const { notice } = stand; stand.notice = null; return notice },
      home_state: () => ({ projectsRoot: '/', suggestedRoot: '/', projects: [] }),
      launch_target: () => stand.opened.length ? null : { path: '/test', directory: true },
      open_project: ({ path }) => { stand.opened.push(path as string); return { name: 'Test', root: path } },
      app_paths: () => ({ version: '9.9.9', platform: 'windows', directories: [], config: '', home: '' }),
      list_directory: () => [{ path: 'a.py', name: 'a.py', directory: false }], list_files: () => [{ path: 'a.py', name: 'a.py', directory: false }],
      read_file: () => 'alpha = 1\n', read_file_checked: () => ({ contents: 'alpha = 1\n', sensitive: false }),
      git_status: () => stand.broken.includes('git') ? { branch: null, changes: null } : { branch: null, changes: [] },
      package_state: () => stand.broken.includes('packages') ? { manifests: 5, installed: 5, environment: null, warning: null } : { manifests: [], installed: [], environment: null, warning: null },
      detect_runtimes: () => ({ python: null, pythonVenv: false, java: null, shell: 'Shell' }),
      git_log: () => [], history_list: () => [], ssh_forward_list: () => [], detect_shells: () => [],
      backup_read: () => stand.backup, backup_write: ({ entries }) => { stand.backup = entries as string; return { dropped: [], unverified: [] } },
    }
    let calls = 0
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
        transformCallback: () => ++calls, unregisterCallback: () => {}, convertFileSrc: (path: string) => path,
        invoke: async (command: string, args: Args) => { stand.calls.push({ command, args }); const result = commands[command]?.(args) ?? null; window.keep(); return result },
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    })
    localStorage.setItem('still.session./test', JSON.stringify({ files: ['a.py'], selected: 'a.py', lines: {} }))
  }, [settings, more] as const)
  await page.goto('/')
}
const stand = (page: Page) => page.evaluate(() => window.stand)
const heading = (page: Page, name: string) => page.getByRole('heading', { level: 1, name })
const editor = (page: Page) => page.locator('.pane.is-current .cm-content')

for (const tabSize of [-4, 0, 'abc']) test('a stored tab size of ' + tabSize + ' asks instead of leaving a blank window (F-049)', async ({ page }) => {
  await start(page, { tabSize, userName: 'Ada' })
  await expect(heading(page, 'A setting stopped Still from opening')).toBeVisible()
  // Nothing opened, and nothing written over the value, before the answer.
  await page.waitForTimeout(400)
  let now = await stand(page)
  expect(now.opened).toEqual([])
  expect(now.settings.tabSize).toBe(tabSize)
  await page.getByRole('button', { name: 'Open the settings file' }).click()
  await page.getByRole('button', { name: 'Use Auto and reload' }).click()
  await expect(editor(page)).toContainText('alpha = 1')
  now = await stand(page)
  expect(now.settings).toMatchObject({ tabSize: 'auto', userName: 'Ada' })
  expect(now.calls.map(call => call.command)).toEqual(expect.arrayContaining(['settings_open_file', 'settings_reload']))
})

test('every setting goes back to its default only after a question', async ({ page }) => {
  await start(page, { tabSize: -4, userName: 'Ada', wordWrap: false })
  const button = page.getByRole('button', { name: 'Put every setting back to its default' })
  page.once('dialog', dialog => dialog.dismiss())
  await button.click()
  expect((await stand(page)).settings.userName).toBe('Ada')
  page.once('dialog', dialog => dialog.accept())
  await button.click()
  await expect(editor(page)).toContainText('alpha = 1')
  expect((await stand(page)).settings).toMatchObject({ tabSize: 'auto', userName: '', wordWrap: true, introSeen: true })
})

test('a window that fails keeps the newest edits and comes back to the project', async ({ page }) => {
  await start(page, {})
  await expect(editor(page)).toContainText('alpha = 1')
  await editor(page).click()
  await page.keyboard.press('Control+End')
  await page.evaluate(() => { window.stand.broken.push('git') })
  await page.keyboard.type('beta = 2')
  // Refreshing Git gets an answer the window can't show.
  await page.keyboard.press('Control+Shift+G')
  await expect(heading(page, 'Still ran into a problem')).toBeVisible()
  await expect(page.locator('.error-inner pre')).toContainText(/Error: [\s\S]*at .*Ide · App[\s\S]*Still 9\.9\.9 · Windows/)
  expect(JSON.parse((await stand(page)).backup)[0].contents).toContain('beta = 2')
  await page.evaluate(() => { window.stand.broken = []; window.keep() })
  await page.getByRole('button', { name: 'Reload Still' }).click()
  await expect(editor(page)).toContainText('beta = 2')
  expect((await stand(page)).opened).toEqual(['/test', '/test'])
})

test('Home can be opened instead', async ({ page }) => {
  await start(page, { openLastProject: true })
  await expect(editor(page)).toContainText('alpha = 1')
  await page.evaluate(() => { window.stand.broken.push('git') })
  await page.keyboard.press('Control+Shift+G')
  await page.getByRole('button', { name: 'Open Home instead' }).click()
  await expect(page.locator('main.home h1')).toBeVisible()
})

test('a panel that fails leaves the rest working', async ({ page }) => {
  await start(page, {}, { broken: ['packages'] })
  await expect(editor(page)).toContainText('alpha = 1')
  await page.getByRole('tab', { name: 'Packages' }).click()
  await expect(page.getByRole('heading', { name: 'The Packages panel stopped working' })).toBeVisible()
  await editor(page).click()
  await page.keyboard.press('Control+End')
  await page.keyboard.type('gamma = 3')
  await expect(editor(page)).toContainText('gamma = 3')
  await page.evaluate(() => { window.stand.broken = [] })
  await page.getByRole('tab', { name: 'Files', exact: true }).click()
  await page.getByRole('tab', { name: 'Packages' }).click()
  await page.getByRole('button', { name: 'Try again' }).click()
  await expect(page.locator('.panel-error')).toHaveCount(0)
})

test('a damaged settings file is said once, until it is read', async ({ page }) => {
  await start(page, {}, { notice: 'Still’s settings file was damaged.' })
  await expect(page.locator('.config-notice')).toContainText('was damaged')
  await page.locator('.config-notice').getByRole('button', { name: 'OK' }).click()
  await expect(page.locator('.config-notice')).toHaveCount(0)
})
