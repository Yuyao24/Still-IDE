import { test, expect, type Page } from '@playwright/test'
import { content, disk, expectText, held, start, tab, typeAtEnd } from './desktop'

// Opening files that aren't there or take long, and saving ones that can't be changed.

/** A notification with this text. (It's also read out, from an element of its own.) */
const said = (page: Page, text: string) => page.locator('p').filter({ hasText: text })

const toasts = (page: Page) => page.locator('.toast')

/** Opens the history of a file that isn't open, with one kept version, and picks that version. */
async function pickVersion(page: Page) {
  await page.evaluate(() => { window.disk['c.py'] = 'now = 1\n'; window.kept = ['before = 1\n'] })
  await page.getByRole('button', { name: 'Refresh' }).first().click()
  await page.getByRole('treeitem', { name: 'c.py' }).or(page.locator('.tree-row').filter({ hasText: 'c.py' })).first().click({ button: 'right' })
  await page.getByRole('menuitem', { name: /history/i }).click()
  await page.locator('.history-row').first().click()
}
const restore = (page: Page) => page.getByRole('button', { name: 'Restore this version' }).click()

test('an earlier version is restored however long its file takes to open', async ({ page }) => {
  await start(page)
  await pickVersion(page)
  await page.evaluate(() => window.hold('read_file_checked'))
  await restore(page)
  await held(page, 'read_file_checked')
  await page.waitForTimeout(600)
  await expect(said(page, 'Restored the earlier version')).toHaveCount(0)
  await page.evaluate(() => window.release('read_file_checked'))
  await expect(said(page, 'Restored the earlier version')).toBeVisible()
  await expectText(page, 'before = 1\n')
  expect((await disk(page))['c.py']).toBe('now = 1\n')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, 'now = 1\n')
})

test('a version whose file cannot be opened is not called restored', async ({ page }) => {
  await start(page)
  await pickVersion(page)
  await page.evaluate(() => window.fail('read_file_checked', 'Access was denied.'))
  await restore(page)
  await expect(said(page, 'Access was denied.')).toBeVisible()
  await expect(said(page, 'Restored the earlier version')).toHaveCount(0)
  await expect(tab(page, 'c.py')).toHaveCount(0)
})

test('a link to a file that is not there says so and opens nothing', async ({ page }) => {
  await start(page, {}, { 'b.py': 'bravo = 1\n', 'notes.md': '[gone](docs/gone.md) and [here](b.py)\n' }, null)
  await page.keyboard.press('Control+Shift+v')
  await page.locator('.preview a, .doc-preview a').filter({ hasText: 'gone' }).first().click()
  await expect(said(page, 'This link leads to “docs/gone.md”, which isn’t in the project.')).toBeVisible()
  await expect(page.locator('.tab')).toHaveCount(2)
  await page.locator('.preview a, .doc-preview a').filter({ hasText: 'here' }).first().click()
  await expect(tab(page, 'b.py')).toHaveClass(/is-active/)
})

test('auto save says once that a file cannot be saved, and what was typed stays', async ({ page }) => {
  await start(page, { autoSave: 'delay' })
  await page.evaluate(() => window.fail('save_file', 'This file is read-only, so it wasn’t saved.'))
  await typeAtEnd(page, 'x')
  await expect(toasts(page).filter({ hasText: 'This file is read-only' })).toHaveCount(1)
  await typeAtEnd(page, 'y')
  await page.waitForTimeout(2500)
  await expectText(page, 'alpha = 1\nxy')
  expect(await toasts(page).filter({ hasText: 'This file is read-only' }).count()).toBeLessThanOrEqual(1)
})
