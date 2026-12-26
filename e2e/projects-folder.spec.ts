import { test, expect, type Page } from '@playwright/test'

// The projects folder: asked for in the setup, and later on Home, in New project and in Clone.

declare global { interface Window { root: string | null; made: string[]; picked: string | null; refuse: string | null } }

const suggested = 'C:\\Users\\me\\Projects'
async function open(page: Page, settings: object, root: string | null = null) {
  await page.addInitScript(([settings, root, suggested]) => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, reduceMotion: true, ...settings as object }))
    window.root = root as string | null; window.made = []; window.picked = 'D:\\Code'; window.refuse = null
    const inside: Record<string, number> = { 'D:\\Code': 5, 'D:\\One': 1, 'D:\\Empty': 0 }
    const commands: Record<string, (args: Record<string, string>) => unknown> = {
      home_state: () => ({ projectsRoot: window.root, suggestedRoot: suggested, projects: [] }),
      app_paths: () => ({ home: 'C:\\Users\\me', config: '', directories: [], version: '1.0.0', platform: 'windows' }),
      count_project_folders: ({ path }) => inside[path] ?? null,
      set_projects_root: ({ path }) => { if (window.refuse) throw window.refuse; window.made.push(path); window.root = path; return path },
      'plugin:dialog|open': () => window.picked,
      ssh_forward_list: () => [], detect_shells: () => [],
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
  }, [settings, root, suggested] as const)
  await page.goto('/')
}
const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true })
const made = (page: Page) => page.evaluate(() => window.made)
async function setup(page: Page) {
  await open(page, { introSeen: false })
  await button(page, 'Get started').click()
  await button(page, 'Continue').click()
  await button(page, 'Start fresh Still’s defaults; change anything later in Settings').click()
  await expect(page.getByRole('heading', { name: 'Projects folder' })).toBeVisible()
}

test('the setup suggests a folder, and only Continue makes it', async ({ page }) => {
  await setup(page)
  const box = page.locator('.intro-folder')
  await expect(box).toContainText(suggested)
  await expect(page.getByText('This folder doesn’t exist yet. Still makes it when you continue.')).toBeVisible()
  expect(await made(page)).toEqual([])
  await button(page, 'Change…').click()
  await expect(box).toContainText('D:\\Code')
  await expect(page.getByText('5 folders are already in it. They will show on Home as projects.')).toBeVisible()
  await page.evaluate(() => { window.picked = 'D:\\One' })
  await button(page, 'Change…').click()
  await expect(page.getByText('1 folder is already in it. It will show on Home as a project.')).toBeVisible()
  // Closing the picker keeps what was there.
  await page.evaluate(() => { window.picked = null })
  await button(page, 'Change…').click()
  await expect(box).toContainText('D:\\One')
  expect(await made(page)).toEqual([])
  await button(page, 'Continue').click()
  await expect(page.getByRole('heading', { name: 'Appearance' })).toBeVisible()
  expect(await made(page)).toEqual(['D:\\One'])
  // Home, which was there behind the setup, knows it at once.
  await page.keyboard.press('Escape')
  await expect(button(page, 'D:\\One')).toBeVisible()
})

test('a folder that can’t be used says why and keeps the step open', async ({ page }) => {
  await setup(page)
  await page.evaluate(() => { window.refuse = 'Access is denied.' })
  await button(page, 'Continue').click()
  await expect(page.locator('.intro').getByRole('alert')).toHaveText('Access is denied.')
  await expect(page.getByRole('heading', { name: 'Projects folder' })).toBeVisible()
  await page.evaluate(() => { window.refuse = null })
  await button(page, 'Continue').click()
  await expect(page.getByRole('heading', { name: 'Appearance' })).toBeVisible()
})

test('skipping the step changes nothing, and Home offers it in a small menu', async ({ page }) => {
  await setup(page)
  await button(page, 'Skip this step').click()
  await expect(page.getByRole('heading', { name: 'Appearance' })).toBeVisible()
  await page.keyboard.press('Escape')
  expect(await made(page)).toEqual([])
  const choose = button(page, 'Choose projects folder')
  await choose.click()
  const menu = page.getByRole('menu')
  // The menu starts where the button does.
  const left = async (of: typeof menu) => Math.round((await of.boundingBox())!.x)
  expect(await left(menu)).toBe(await left(choose))
  await expect(menu.getByRole('menuitem')).toHaveText(['Use ~\\Projects', 'Choose another folder…'])
  await menu.getByRole('menuitem').first().click()
  await expect(button(page, '~\\Projects')).toBeVisible()
  await expect(choose).toHaveCount(0)
  expect(await made(page)).toEqual([suggested])
})

test('New project and Clone can set the projects folder when there is none', async ({ page }) => {
  for (const [opens, title] of [['New project', 'New project'], ['Clone', 'Clone repository']]) {
    await open(page, {})
    await button(page, opens).click()
    const dialog = page.getByRole('dialog', { name: title })
    await expect(dialog.getByText('Not set yet')).toBeVisible()
    await button(page, 'Choose…').click()
    await expect(dialog.getByRole('radio', { name: 'Projects folder D:\\Code' })).toBeChecked()
    expect(await made(page)).toEqual(['D:\\Code'])
  }
})

test('a folder changed in Settings shows on Home without leaving the window', async ({ page }) => {
  await open(page, {}, suggested)
  await expect(button(page, '~\\Projects')).toBeVisible()
  await button(page, 'Settings').click()
  await page.locator('.settings-nav').getByText('Projects', { exact: true }).click()
  await button(page, 'Change…').click()
  await expect(page.locator('.path-box')).toContainText('D:\\Code')
  await page.keyboard.press('Escape')
  await expect(button(page, 'D:\\Code')).toBeVisible()
})
