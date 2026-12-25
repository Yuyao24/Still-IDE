import { test, expect, type Page } from '@playwright/test'

// One Escape always closes the overview, and its Files card says what it shows.

const overview = (page: Page) => page.locator('.overview')
const quickOpen = (page: Page) => page.getByRole('dialog', { name: 'Command palette' })

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off' }))
    // Listens before the overview does. Once armed, it hides or shows the terminal as Escape goes down, so the overview is drawn
    // again while that key press is still on its way to it.
    window.addEventListener('keydown', event => {
      if (event.key !== 'Escape' || !document.documentElement.hasAttribute('data-redraw')) return
      document.documentElement.removeAttribute('data-redraw')
      document.querySelector('.ov-card[aria-label^="Terminal"]')?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }))
    }, true)
  })
  await page.goto('/')
  await page.getByText('Orbit Lab').first().click()
  await expect(page.locator('.pane.is-current .cm-content')).toBeFocused()
})

test('Escape closes the overview even when it is drawn again during the key press', async ({ page }) => {
  await page.keyboard.press('Control+Alt+o')
  await expect(page.locator('.ov-card.is-current')).toBeFocused()
  const terminal = page.locator('.ov-card[aria-label^="Terminal"]')
  await expect(terminal).not.toHaveClass(/is-hidden/)
  await page.evaluate(() => document.documentElement.setAttribute('data-redraw', ''))
  await page.keyboard.press('Escape')
  await expect(overview(page)).toHaveCount(0)
  // The terminal changed, so the overview really was drawn again.
  await page.keyboard.press('Control+Alt+o')
  await expect(terminal).toHaveClass(/is-hidden/)
})

test('opening the overview from Quick open closes Quick open, and Escape closes the overview', async ({ page }) => {
  await page.keyboard.press('Control+p')
  await expect(quickOpen(page)).toBeVisible()
  await page.keyboard.press('Control+Alt+o')
  await expect(quickOpen(page)).toHaveCount(0)
  await expect(page.locator('.ov-card.is-current')).toBeFocused()
  await page.keyboard.press('Escape')
  await expect(overview(page)).toHaveCount(0)
  await expect(page.locator('.pane.is-current .cm-content')).toBeFocused()
})

test('Quick open above the overview closes together with it', async ({ page }) => {
  await page.keyboard.press('Control+Alt+o')
  await expect(page.locator('.ov-card.is-current')).toBeFocused()
  await page.keyboard.press('Control+p')
  await expect(quickOpen(page).getByRole('combobox')).toBeFocused()
  await page.keyboard.press('Control+Alt+o')
  await expect(quickOpen(page)).toHaveCount(0)
  await expect(overview(page)).toHaveCount(0)
  await expect(page.locator('.pane.is-current .cm-content')).toBeFocused()
})

test('Files is only called fullscreen while it fills the window', async ({ page }) => {
  const files = page.locator('.ov-card[aria-label^="Files"]')
  await page.keyboard.press('Control+Alt+o')
  await expect(files).toBeVisible()
  await expect(files).not.toContainText('fullscreen')
  await files.press('f')
  await expect(page.locator('.bench')).toHaveClass(/max-side/)
  await page.keyboard.press('Control+Alt+o')
  await expect(files).toContainText('fullscreen')
})
