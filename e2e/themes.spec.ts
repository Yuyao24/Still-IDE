import { test, expect, type Page } from '@playwright/test'

// Themes in Settings, the custom theme window, Home's version, the unsaved marker and the icon movements.

async function start(page: Page, settings: object = {}) {
  await page.addInitScript(settings => {
    if (sessionStorage.getItem('seeded')) return
    sessionStorage.setItem('seeded', '1')
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off', ...settings }))
  }, settings)
  await page.goto('/')
  await expect(page.locator('main.home h1')).toBeVisible()
}

async function openThemes(page: Page) {
  await page.keyboard.press('Control+,')
  await page.locator('.settings-jumps').getByRole('button', { name: 'Theme', exact: true }).click()
}

const now = (page: Page) => page.locator('.theme-now b')
const swatches = (page: Page) => page.locator('.theme-grid:not(.syntax-grid)')
const background = (page: Page) => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--editor').trim())

test('the switch goes to the theme’s other version, and is greyed out without one', async ({ page }) => {
  await start(page, { theme: 'solarized-light' })
  await openThemes(page)
  await expect(now(page)).toHaveText('Solarized Light')
  await page.locator('.theme-now').getByRole('radio', { name: 'Dark', exact: true }).click()
  await expect(now(page)).toHaveText('Solarized Dark')
  await swatches(page).getByRole('button', { name: 'Monokai' }).click()
  await expect(page.locator('.theme-now').getByRole('radio', { name: 'Light', exact: true })).toBeDisabled()
})

test('only themes of the current kind are listed until all are shown', async ({ page }) => {
  await start(page, { theme: 'still-light' })
  await openThemes(page)
  const nord = swatches(page).getByRole('button', { name: 'Nord', exact: true })
  await expect(swatches(page).getByRole('button', { name: 'Paper', exact: true })).toBeVisible()
  await expect(nord).toHaveCount(0)
  await page.getByRole('button', { name: 'Show all themes' }).click()
  await expect(nord).toBeVisible()
  await page.getByRole('button', { name: 'Show light only' }).click()
  await expect(nord).toHaveCount(0)
})

test('a custom theme changes nothing until it is saved, can be edited, and asks before it goes', async ({ page }) => {
  await start(page, { theme: 'still-dark' })
  await openThemes(page)
  const before = await background(page)
  const window = page.locator('.theme-window')
  const editor = window.getByLabel('Editor background hex value')

  await page.getByRole('button', { name: 'Add custom theme' }).click()
  await editor.fill('#18222b')
  await expect(window).toContainText('1 colour changed')
  await window.getByRole('button', { name: 'Reset Editor background' }).click()
  await expect(window).toContainText('No colours changed yet')
  await editor.fill('#18222b')
  await window.getByLabel('Name', { exact: true }).fill('Harbour')
  expect(await background(page)).toBe(before)
  await window.getByRole('button', { name: 'Save theme' }).click()
  await expect(now(page)).toHaveText('Harbour')
  await expect.poll(() => background(page)).toBe('#18222b')

  const own = page.locator('.theme-own')
  await own.getByRole('button', { name: 'Edit Harbour' }).click()
  await expect(editor).toHaveValue('#18222b')
  await editor.fill('#202020')
  await window.getByRole('button', { name: 'Save theme' }).click()
  await expect(own).toHaveCount(1)
  await expect.poll(() => background(page)).toBe('#202020')

  await own.getByRole('button', { name: 'Delete Harbour' }).click()
  const question = page.getByRole('dialog', { name: 'Delete Harbour?' })
  await question.getByRole('button', { name: 'Cancel' }).click()
  await expect(own).toHaveCount(1)
  await own.getByRole('button', { name: 'Delete Harbour' }).click()
  await question.getByRole('button', { name: 'Delete theme' }).click()
  await expect(own).toHaveCount(0)
  await expect(now(page)).toHaveText('Still Dark')
})

test('the unsaved marker sits in the middle of its tab and pane heading', async ({ page }) => {
  await start(page)
  await page.getByText('Orbit Lab').first().click()
  await page.locator('.cm-content').click()
  await page.keyboard.type('x')
  await page.keyboard.press('Control+\\')
  await expect(page.locator('.pane-head .unsaved-mark')).toHaveCount(2)
  const offsets = await page.locator('.unsaved-mark').evaluateAll(marks => marks.map(mark => {
    const middle = (box: DOMRect) => [box.x + box.width / 2, box.y + box.height / 2]
    const [x, y] = middle(mark.getBoundingClientRect())
    const button = mark.closest('.tab-close')
    const [bx, by] = middle((button ?? mark.parentElement!).getBoundingClientRect())
    // Whole pixels at normal size, so its edges are sharp and it isn't drawn to one side.
    return { across: button ? x - bx : 0, down: y - by, top: mark.getBoundingClientRect().top % 1 }
  }))
  expect(offsets).toEqual([{ across: 0, down: 0, top: 0 }, { across: 0, down: 0, top: 0 }, { across: 0, down: 0, top: 0 }])
})

for (const reduceMotion of [false, true]) {
  test('an icon ' + (reduceMotion ? 'stays still with Reduce motion on' : 'moves once when clicked'), async ({ page }) => {
    await start(page, { reduceMotion })
    await page.getByText('Orbit Lab').first().click()
    const refresh = page.getByRole('button', { name: 'Refresh files' })
    await expect(refresh).toBeVisible()
    const moving = await refresh.evaluate(async (button: HTMLButtonElement) => {
      button.click()
      await new Promise(requestAnimationFrame)
      return button.querySelector('svg')!.getAnimations().map(item => item.effect!.getTiming().iterations)
    })
    expect(moving).toEqual(reduceMotion ? [] : [1])
  })
}

test('Home shows the version in the desktop app', async ({ page }) => {
  await page.addInitScript(() => {
    let callbacks = 0
    const commands: Record<string, () => unknown> = {
      home_state: () => ({ projectsRoot: 'D:\\Projects', suggestedRoot: 'D:\\Projects', projects: [] }),
      app_paths: () => ({ version: '9.8.7' }),
      backup_read: () => '[]',
    }
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
        transformCallback: () => ++callbacks, unregisterCallback: () => {}, convertFileSrc: (path: string) => path,
        invoke: async (command: string) => commands[command]?.() ?? null,
      },
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    })
  })
  await start(page)
  await expect(page.getByText('Still 9.8.7')).toBeInViewport()
})
