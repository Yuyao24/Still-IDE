import { test, expect, type Page } from '@playwright/test'
import { content, disk, expectText, held, start, tab, typeAtEnd } from './desktop'

// Saves that take a moment, as they do in the desktop app. Rust is played by a small stand-in (desktop.ts).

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
  // Both open files, except the one being saved: that one is left alone.
  await expect.poll(reads).toBeGreaterThanOrEqual(before + 1)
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

test('a formatter that returns nothing never empties the file', async ({ page }) => {
  await start(page, { formatOnSave: true })
  await page.evaluate(() => { window.replies.format_code = () => ({ text: '', tool: 'prettier', hint: null }) })
  await typeAtEnd(page, 'mine   = 1')
  await page.keyboard.press('Control+s')
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine   = 1')
  await expectText(page, 'alpha = 1\nmine   = 1')
  await expect(page.locator('.toast')).toContainText('prettier returned nothing for a.py')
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
