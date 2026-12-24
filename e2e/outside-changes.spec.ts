import { test, expect, type Page } from '@playwright/test'
import { content, disk, expectText, start, tab, typeAtEnd } from './desktop'

// Files that change or go away on disk while they're open (F-003, F-044).

/** Another program writes a file (or deletes it), without Still being told. */
const outside = (page: Page, path: string, text: string | null) => page.evaluate(([path, text]) => {
  window.modified += 1000
  if (text === null) delete window.disk[path!]
  else window.disk[path!] = text
}, [path, text] as const)
const comeBack = (page: Page) => page.evaluate(() => { dispatchEvent(new Event('focus')) })
const bar = (page: Page) => page.locator('.outside-bar')
const button = (page: Page, name: string) => bar(page).getByRole('button', { name })
const dirty = (page: Page, path: string) => tab(page, path).locator('.tab-close.dirty')
const kept = (page: Page) => page.evaluate(() => window.kept)

/** a.py has "mine" typed and unsaved, and another program's text on disk. */
async function conflicted(page: Page, settings: object = {}) {
  await start(page, settings)
  await typeAtEnd(page, 'mine')
  await outside(page, 'a.py', 'theirs = 1\n')
  await comeBack(page)
  await expect(bar(page)).toContainText('a.py changed outside Still while you had unsaved edits.')
}

test('with nothing unsaved the tab just updates', async ({ page }) => {
  await start(page)
  await outside(page, 'a.py', 'theirs = 1\n')
  await comeBack(page)
  await expectText(page, 'theirs = 1\n')
  await expect(bar(page)).toHaveCount(0)
  await expect(dirty(page, 'a.py')).toHaveCount(0)
})

test('a change is noticed while Still stays in front, and typing goes on', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mi')
  await outside(page, 'a.py', 'theirs = 1\n')
  await expect(bar(page)).toBeVisible({ timeout: 8000 })
  await page.keyboard.type('ne')
  await expectText(page, 'alpha = 1\nmine')
})

test('keep mine: the other version goes to history and the next save replaces it', async ({ page }) => {
  await conflicted(page)
  await button(page, 'Keep mine').click()
  await expect(bar(page)).toHaveCount(0)
  await expectText(page, 'alpha = 1\nmine')
  await expect(dirty(page, 'a.py')).toHaveCount(1)
  expect((await disk(page))['a.py']).toBe('theirs = 1\n')
  expect(await kept(page)).toContain('theirs = 1\n')
  await content(page).click()
  await page.keyboard.press('Control+s')
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine')
})

test('use version on disk: mine goes to history, and undo brings it back', async ({ page }) => {
  await conflicted(page)
  await button(page, 'Use version on disk').click()
  await expectText(page, 'theirs = 1\n')
  await expect(bar(page)).toHaveCount(0)
  await expect(dirty(page, 'a.py')).toHaveCount(0)
  expect(await kept(page)).toContain('alpha = 1\nmine')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, 'alpha = 1\nmine')
})

test('saving before choosing asks first; replacing keeps a copy', async ({ page }) => {
  await conflicted(page)
  await content(page).click()
  await page.keyboard.press('Control+s')
  const ask = page.getByRole('dialog', { name: 'a.py changed outside Still' })
  await expect(ask).toContainText('Still keeps a copy of it in the file’s history.')
  await ask.getByRole('button', { name: 'Cancel' }).click()
  await expect(ask).toHaveCount(0)
  expect((await disk(page))['a.py']).toBe('theirs = 1\n')
  await content(page).click()
  await page.keyboard.press('Control+s')
  await ask.getByRole('button', { name: 'Replace it' }).click()
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine')
  expect(await kept(page)).toContain('theirs = 1\n')
  await expect(bar(page)).toHaveCount(0)
  await expect(dirty(page, 'a.py')).toHaveCount(0)
})

test('a change found only when saving asks too', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mine')
  await outside(page, 'a.py', 'theirs = 1\n')
  await page.keyboard.press('Control+s')
  await expect(page.getByRole('dialog', { name: 'a.py changed outside Still' })).toBeVisible()
  expect((await disk(page))['a.py']).toBe('theirs = 1\n')
})

test('compare shows both, follows them, and closes once one is chosen', async ({ page }) => {
  await conflicted(page)
  await button(page, 'Compare').click()
  await expect(tab(page, 'a.py · compare')).toHaveClass(/is-active/)
  await expect(page.locator('.outside-columns')).toContainText('On disk saved at')
  await expect(page.locator('.pane.is-current')).toContainText('theirs = 1')
  await expect(page.locator('.pane.is-current')).toContainText('mine')
  await outside(page, 'a.py', 'newer = 1\n')
  await comeBack(page)
  await expect(page.locator('.pane.is-current')).toContainText('newer = 1')
  await button(page, 'Use version on disk').click()
  await expect(page.locator('.tab')).toHaveCount(2)
  await expect(tab(page, 'a.py')).toHaveClass(/is-active/)
  await expectText(page, 'newer = 1\n')
})

test('keep both: mine is saved under a new name and the file shows the disk’s version', async ({ page }) => {
  await conflicted(page)
  await button(page, 'Compare').click()
  await button(page, 'Keep both…').click()
  const dialog = page.getByRole('dialog', { name: 'Save as' })
  const name = dialog.getByRole('textbox')
  await expect(name).toHaveValue('a-mine.py')
  await name.fill('b.py')
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog.getByRole('alert')).toBeVisible()
  expect((await disk(page))['b.py']).toBe('bravo = 1\n')
  await name.fill('sub/a-mine.py')
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(tab(page, 'a-mine.py')).toHaveClass(/is-active/)
  expect(await disk(page)).toMatchObject({ 'sub/a-mine.py': 'alpha = 1\nmine', 'a.py': 'theirs = 1\n' })
  await page.locator('.tab').getByText('a.py', { exact: true }).click()
  await expectText(page, 'theirs = 1\n')
  await expect(page.locator('.tab-close.dirty')).toHaveCount(0)
})

test('auto save waits for the choice, then goes on', async ({ page }) => {
  await start(page, { autoSave: 'delay' })
  await page.evaluate(() => window.hold('save_file'))
  await outside(page, 'a.py', 'theirs = 1\n')
  await page.evaluate(() => window.release('save_file'))
  await typeAtEnd(page, 'mine')
  await expect(bar(page)).toBeVisible()
  await page.keyboard.type(' too')
  await page.waitForTimeout(1800)
  expect((await disk(page))['a.py']).toBe('theirs = 1\n')
  await expect(page.locator('.modal-backdrop')).toHaveCount(0)
  await button(page, 'Keep mine').click()
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine too')
})

test('a deleted file keeps its text, and saving it again brings it back', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mine')
  await outside(page, 'a.py', null)
  await comeBack(page)
  await expect(bar(page)).toContainText('a.py was deleted outside Still. Your text is still here, but only in this tab.')
  await expect(tab(page, 'a.py')).toHaveClass(/is-gone/)
  await button(page, 'Save it again').click()
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine')
  await expect(bar(page)).toHaveCount(0)
  await expect(tab(page, 'a.py')).not.toHaveClass(/is-gone/)
})

test('a deleted file can be saved under another name', async ({ page }) => {
  await start(page)
  await outside(page, 'a.py', null)
  await comeBack(page)
  await button(page, 'Save as…').click()
  await page.getByRole('dialog', { name: 'Save as' }).getByRole('button', { name: 'Save', exact: true }).click()
  await expect(tab(page, 'a-mine.py')).toHaveClass(/is-active/)
  await expect(page.locator('.tab.is-gone')).toHaveCount(0)
  expect(await disk(page)).toEqual({ 'b.py': 'bravo = 1\n', 'a-mine.py': 'alpha = 1\n' })
})

test('a program that saves by replacing the file is not taken for a deletion', async ({ page }) => {
  await start(page)
  await outside(page, 'a.py', null)
  await comeBack(page)
  await page.waitForTimeout(80)
  await outside(page, 'a.py', 'theirs = 1\n')
  await expectText(page, 'theirs = 1\n')
  await expect(bar(page)).toHaveCount(0)
})

test('Still’s own save while a check is running is not taken for an outside change', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mine')
  await page.evaluate(() => window.hold('read_file_checked'))
  await comeBack(page)
  await expect.poll(() => page.evaluate(() => window.held('read_file_checked'))).toBe(true)
  await page.keyboard.press('Control+s')
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\nmine')
  await page.keyboard.type(' more')
  await page.evaluate(() => window.release('read_file_checked'))
  await page.waitForTimeout(700)
  await expect(bar(page)).toHaveCount(0)
  await expectText(page, 'alpha = 1\nmine more')
})

test('unsaved text brought back after a restart waits for a choice if the file changed since', async ({ page }) => {
  await page.addInitScript(() => sessionStorage.setItem('backup', JSON.stringify([{ path: 'a.py', contents: 'draft\n', base: 'another', time: 1, everSensitive: false }])))
  await start(page, {}, { 'b.py': 'bravo = 1\n', 'a.py': 'alpha = 1\n' }, 'draft\n')
  await expect(bar(page)).toContainText('a.py changed outside Still')
  await button(page, 'Use version on disk').click()
  await expectText(page, 'alpha = 1\n')
})
