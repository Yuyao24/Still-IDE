import { test, expect, type Page } from '@playwright/test'

// The folder trust question in the desktop app, with Rust played by a small stand-in that keeps the
// answers. That nothing runs without one is up to Rust, and tested in src-tauri.

interface Call { command: string; args: Record<string, unknown> }
declare global { interface Window { trustCalls: Call[] } }

const found = [
  { name: 'Python environment', when: 'Runs when the project opens', what: '.venv\\Scripts\\python.exe' },
  { name: 'Code checker', when: 'Runs while you edit', what: 'node_modules\\.bin\\eslint' },
  { name: 'Command in the Git settings', when: 'Runs each time Still checks for changes', what: 'core.fsmonitor' },
]
interface Setup { settings?: object; launch?: { path: string; directory: boolean } | null; answers?: Record<string, 'trusted' | 'restricted'>; found?: typeof found; last?: boolean }

async function start(page: Page, setup: Setup = {}) {
  await page.addInitScript(setup => {
    if (!localStorage.getItem('still.settings')) localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off', languageServers: true, ...setup.settings }))
    window.trustCalls = []
    const answers: Record<string, string> = { ...setup.answers }
    const root = 'D:\\Projects\\Orbit Lab'
    const project = { name: 'Orbit Lab', root }
    let callbacks = 0
    const commands: Record<string, (args: Record<string, string> & { trusted: boolean; parent: boolean }) => unknown> = {
      home_state: () => ({ projectsRoot: 'D:\\Projects', suggestedRoot: 'D:\\Projects', projects: [{ name: 'Orbit Lab', path: root, location: 'library', lastOpened: setup.last ? 5 : null, modified: 5, languages: ['Python'], branch: null, description: null, pinned: false, missing: false }] }),
      launch_target: () => setup.launch ?? null,
      open_project: () => project,
      open_loose_file: () => ({ ...project, file: 'app.py' }),
      trust_check: ({ rootPath }) => ({ state: answers[rootPath] ?? 'new', parent: 'D:\\Projects', found: setup.found ?? [] }),
      trust_answer: ({ rootPath, trusted }) => { answers[rootPath] = trusted ? 'trusted' : 'restricted' },
      trust_list: () => Object.entries(answers).filter(([, answer]) => answer === 'trusted').map(([path]) => ({ path, host: null, since: Date.UTC(2026, 11, 24, 12), inside: path === 'D:\\Projects' })),
      trust_remove: ({ path }) => { delete answers[path] },
      list_directory: () => [{ path: 'app.py', name: 'app.py', directory: false }],
      list_files: () => [{ path: 'app.py', name: 'app.py', directory: false }],
      read_file: () => 'print("hello")\n',
      read_file_checked: () => ({ contents: 'print("hello")\n', sensitive: false }),
      git_status: () => ({ branch: null, changes: [] }),
      detect_runtimes: () => ({ python: 'Python 3.13', pythonVenv: answers[root] === 'trusted', java: null, shell: 'Shell' }),
      git_log: () => [], history_list: () => [], ssh_forward_list: () => [], detect_shells: () => [], check_python: () => [],
      package_state: () => ({ manifests: [], installed: [], environment: null, warning: null }),
      backup_read: () => '[]', backup_write: () => ({}),
      lsp_available: () => null,
    }
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
        transformCallback: () => ++callbacks, unregisterCallback: () => {}, convertFileSrc: (path: string) => path,
        invoke: async (command: string, args: never) => { window.trustCalls.push({ command, args }); return commands[command]?.(args) ?? null },
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    })
  }, setup)
  await page.goto('/')
}

const calls = (page: Page, command: string) => page.evaluate(command => window.trustCalls.filter(call => call.command === command).map(call => call.args), command)
const question = (page: Page) => page.getByRole('dialog', { name: 'Do you trust this folder?' })
const openFromHome = (page: Page) => page.locator('.project-open').first().click()
const restricted = (page: Page) => page.locator('.status').getByRole('button', { name: 'Restricted' })
const root = 'D:\\Projects\\Orbit Lab'

test('a new folder asks before it opens, and Cancel opens nothing', async ({ page }) => {
  await start(page, { found })
  await openFromHome(page)
  await expect(question(page)).toContainText('D:\\Projects\\Orbit Lab')
  for (const item of found) await expect(question(page).getByRole('listitem').filter({ hasText: item.name })).toContainText(item.what)
  await question(page).getByRole('button', { name: 'Cancel' }).click()
  await expect(question(page)).toBeHidden()
  await expect(page.locator('.status')).toHaveCount(0)
  for (const command of ['trust_answer', 'detect_runtimes', 'git_log', 'check_python', 'lsp_start']) expect(await calls(page, command), command).toEqual([])
})

test('a trusted folder opens without a label, and isn’t asked about again', async ({ page }) => {
  await start(page)
  await openFromHome(page)
  await expect(question(page)).not.toContainText('Found in this folder')
  await question(page).getByRole('checkbox').check()
  await question(page).getByRole('button', { name: 'Trust and open' }).click()
  await expect(page.locator('.tab')).toHaveCount(1)
  await expect(restricted(page)).toHaveCount(0)
  expect(await calls(page, 'trust_answer')).toEqual([{ rootPath: root, host: null, trusted: true, parent: true, project: true }])
})

test('a restricted folder says so, runs nothing, and can be trusted from the label', async ({ page }) => {
  await start(page)
  await openFromHome(page)
  // Ticking the box doesn't count when the answer is no.
  await question(page).getByRole('checkbox').check()
  await question(page).getByRole('button', { name: 'Open restricted' }).click()
  await expect(page.locator('.status > :first-child')).toHaveText('Restricted')
  expect(await calls(page, 'trust_answer')).toEqual([{ rootPath: root, host: null, trusted: false, parent: false, project: true }])
  await expect(page.locator('.tab')).toHaveCount(1)
  expect(await calls(page, 'lsp_start')).toEqual([])
  await restricted(page).click()
  const info = page.getByRole('dialog', { name: 'This folder is restricted' })
  await expect(info).toContainText('Editing, search, history')
  await page.keyboard.press('Escape')
  await expect(info).toBeHidden()
  await expect(restricted(page)).toBeFocused()
  // Unsaved text stays when the folder becomes trusted.
  await page.locator('.cm-content').click()
  await page.keyboard.type('x')
  await restricted(page).click()
  await info.getByRole('button', { name: 'Trust this folder' }).click()
  await expect(restricted(page)).toHaveCount(0)
  await expect(page.locator('.cm-content')).toContainText('x')
  await expect(page.locator('.status')).toContainText('.venv')
  await expect.poll(async () => (await calls(page, 'lsp_start')).length).toBeGreaterThan(0)
})

test('Run in a restricted folder asks, and runs once trusted', async ({ page }) => {
  await start(page, { answers: { [root]: 'restricted' } })
  await openFromHome(page)
  await expect(question(page)).toHaveCount(0)
  await page.locator('button.run').click()
  const ask = page.getByRole('dialog', { name: 'Trust this folder to run app.py?' })
  await ask.getByRole('button', { name: 'Cancel' }).click()
  await expect(ask).toBeHidden()
  expect(await calls(page, 'trust_answer')).toEqual([])
  const launches = () => page.evaluate(() => window.trustCalls.filter(call => call.command.startsWith('run_env_resolve')).length)
  expect(await launches()).toBe(0)
  await page.locator('button.run').click()
  await ask.getByRole('button', { name: 'Trust and run' }).click()
  await expect(restricted(page)).toHaveCount(0)
  await expect.poll(launches).toBeGreaterThan(0)
})

test('Open with Still during the introduction asks after it', async ({ page }) => {
  await start(page, { settings: { introSeen: false }, launch: { path: root, directory: true }, found })
  await expect(page.locator('.intro')).toBeVisible()
  await page.waitForTimeout(300)
  for (const command of ['open_project', 'trust_check', 'detect_runtimes']) expect(await calls(page, command), command).toEqual([])
  await page.getByRole('button', { name: 'Get started' }).click()
  await page.getByRole('button', { name: 'Skip setup' }).click()
  await expect(question(page)).toBeVisible()
  expect(await calls(page, 'detect_runtimes')).toEqual([])
  await question(page).getByRole('button', { name: 'Open restricted' }).click()
  await expect(restricted(page)).toBeVisible()
})

test('reopening the last project asks too', async ({ page }) => {
  await start(page, { settings: { openLastProject: true }, last: true })
  await expect(question(page)).toBeVisible()
  expect(await calls(page, 'detect_runtimes')).toEqual([])
})

test('a single file opens without a question, restricted', async ({ page }) => {
  await start(page, { launch: { path: root + '\\app.py', directory: false } })
  await expect(restricted(page)).toBeVisible()
  await expect(question(page)).toHaveCount(0)
})

test('Settings lists trusted folders, and stopping restricts the open project at once', async ({ page }) => {
  await start(page, { answers: { [root]: 'trusted', 'D:\\Projects': 'trusted' } })
  await openFromHome(page)
  await expect(page.locator('.tab')).toHaveCount(1)
  await expect(restricted(page)).toHaveCount(0)
  await page.keyboard.press('Control+,')
  await page.getByRole('button', { name: 'Projects', exact: true }).or(page.getByRole('tab', { name: 'Projects', exact: true })).first().click()
  const group = page.locator('.settings-group').filter({ has: page.getByRole('heading', { name: 'Trusted folders' }) })
  await expect(group.getByRole('listitem')).toHaveCount(2)
  await expect(group).toContainText('Includes every folder inside it')
  await expect(group).toContainText(/Trusted .*2026/)
  await group.getByRole('button', { name: 'Stop trusting ' + root }).click()
  await expect(group.getByRole('listitem')).toHaveCount(1)
  await page.keyboard.press('Escape')
  await expect(restricted(page)).toBeVisible()
})
