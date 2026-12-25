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
  // Undo doesn't put back the older text, which auto save would then write over the new one.
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, 'theirs = 1\n')
  await expect(dirty(page, 'a.py')).toHaveCount(0)
})

test('undo after an outside change still takes back the person’s own typing', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mine')
  await page.keyboard.press('Control+s')
  await expect(dirty(page, 'a.py')).toHaveCount(0)
  await outside(page, 'a.py', 'theirs = 1\nalpha = 1\nmine')
  await comeBack(page)
  await expectText(page, 'theirs = 1\nalpha = 1\nmine')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, 'theirs = 1\nalpha = 1\n')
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
  await expect(content(page)).toBeFocused()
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
  // Both are kept: this choice can be undone, and then saved over the disk's version.
  expect(await kept(page)).toEqual(['alpha = 1\nmine', 'theirs = 1\n'])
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

test('a deleted file that can’t be written again keeps its text, and the next save works', async ({ page }) => {
  await start(page)
  await outside(page, 'a.py', null)
  await comeBack(page)
  await page.evaluate(() => window.fail('save_file', 'The disk is full.'))
  await button(page, 'Save it again').click()
  await expect(page.getByText('The disk is full.').first()).toBeVisible()
  await comeBack(page)
  await page.waitForTimeout(700)
  await expectText(page, 'alpha = 1\n')
  await expect(dirty(page, 'a.py')).toHaveCount(1)
  await page.evaluate(() => window.fail('save_file', null))
  await content(page).click()
  await page.keyboard.press('Control+s')
  await expect.poll(async () => (await disk(page))['a.py']).toBe('alpha = 1\n')
  await expect(dirty(page, 'a.py')).toHaveCount(0)
})

test('Save as works on a second try after the first couldn’t write', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mine')
  await outside(page, 'a.py', null)
  await comeBack(page)
  await page.evaluate(() => window.fail('save_file', 'The disk is full.'))
  await button(page, 'Save as…').click()
  const dialog = page.getByRole('dialog', { name: 'Save as' })
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog.getByRole('alert')).toContainText('The disk is full.')
  await page.evaluate(() => window.fail('save_file', null))
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  expect(await disk(page)).toEqual({ 'b.py': 'bravo = 1\n', 'a-mine.py': 'alpha = 1\nmine' })
})

test('Save as with a deleted file’s own name brings it back', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mine')
  await outside(page, 'a.py', null)
  await comeBack(page)
  await button(page, 'Save as…').click()
  const dialog = page.getByRole('dialog', { name: 'Save as' })
  await dialog.getByRole('textbox').fill('a.py')
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog).toHaveCount(0)
  await expect(bar(page)).toHaveCount(0)
  await expect(tab(page, 'a.py')).toHaveClass(/is-active/)
  expect((await disk(page))['a.py']).toBe('alpha = 1\nmine')
})

test('closing a deleted file’s tab asks first, even with nothing typed', async ({ page }) => {
  await start(page)
  await outside(page, 'a.py', null)
  await comeBack(page)
  await button(page, 'Close tab').click()
  const ask = page.getByRole('dialog', { name: 'Close a.py?' })
  await expect(ask).toContainText('its text is only in this tab')
  await ask.getByRole('button', { name: 'Discard changes' }).click()
  await expect(page.locator('.tab')).toHaveCount(1)
})

test('Still’s own rename is not taken for a deletion', async ({ page }) => {
  await start(page)
  await page.evaluate(() => window.hold('rename_path'))
  await page.locator('.tree-row').filter({ hasText: 'a.py' }).focus()
  await page.keyboard.press('F2')
  const dialog = page.getByRole('dialog', { name: 'Rename or move' })
  await dialog.getByRole('textbox').fill('c.py')
  await dialog.getByRole('button', { name: 'Rename' }).click()
  await expect.poll(() => page.evaluate(() => window.held('rename_path'))).toBe(true)
  await comeBack(page)
  await page.waitForTimeout(700)
  await expect(bar(page)).toHaveCount(0)
  await page.evaluate(() => window.release('rename_path'))
  await expect(tab(page, 'c.py')).toHaveClass(/is-active/)
  await comeBack(page)
  await page.waitForTimeout(500)
  await expect(page.locator('.tab.is-gone')).toHaveCount(0)
})

test('a file that isn’t on the branch switched to closes instead of counting as deleted outside', async ({ page }) => {
  await page.addInitScript(() => { addEventListener('DOMContentLoaded', () => { window.branch = 'main' }) })
  await start(page)
  await page.evaluate(() => window.hold('git_checkout'))
  await page.getByTitle('Switch branch').click()
  await page.getByText('other', { exact: true }).click()
  await expect.poll(() => page.evaluate(() => window.held('git_checkout'))).toBe(true)
  await comeBack(page)
  await page.waitForTimeout(700)
  await expect(bar(page)).toHaveCount(0)
  await page.evaluate(() => window.release('git_checkout'))
  await expect(page.locator('.tab')).toHaveCount(1)
  await expect(tab(page, 'b.py')).toHaveClass(/is-active/)
})

test('Ctrl+S in the comparison saves the file, so it asks', async ({ page }) => {
  await conflicted(page)
  await button(page, 'Compare').click()
  await expect(tab(page, 'a.py · compare')).toHaveClass(/is-active/)
  await page.keyboard.press('Control+s')
  await expect(page.getByRole('dialog', { name: 'a.py changed outside Still' })).toBeVisible()
})

test('a question that no longer applies doesn’t come back later', async ({ page }) => {
  await conflicted(page)
  await content(page).click()
  await page.keyboard.press('Control+s')
  const ask = page.getByRole('dialog', { name: 'a.py changed outside Still' })
  await expect(ask).toBeVisible()
  await outside(page, 'a.py', 'alpha = 1\nmine')
  await comeBack(page)
  await expect(ask).toHaveCount(0)
  await typeAtEnd(page, '!')
  await outside(page, 'a.py', 'again = 1\n')
  await comeBack(page)
  await expect(bar(page)).toBeVisible()
  await expect(ask).toHaveCount(0)
})

test('when the new version isn’t text, saving offers another name', async ({ page }) => {
  await start(page)
  await typeAtEnd(page, 'mine')
  await page.evaluate(() => { window.notText = 'a.py'; window.modified += 1000 })
  await page.keyboard.press('Control+s')
  const dialog = page.getByRole('dialog', { name: 'Save as' })
  await expect(dialog).toBeVisible()
  await expect(dialog).not.toContainText('version on disk')
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect.poll(async () => (await disk(page))['a-mine.py']).toBe('alpha = 1\nmine')
  expect((await disk(page))['a.py']).toBe('alpha = 1\n')
})

test('a deleted file’s text stays in the backup after a restart', async ({ page }) => {
  await page.addInitScript(() => sessionStorage.setItem('backup', JSON.stringify([{ path: 'c.py', contents: 'only here\n', base: 'x', time: 1, everSensitive: false }])))
  await start(page, {}, { 'a.py': 'alpha = 1\n' }, undefined, 'c.py')
  await tab(page, 'c.py').click()
  await expect(bar(page)).toContainText('c.py was deleted outside Still')
  await expectText(page, 'only here\n')
  await typeAtEnd(page, '!')
  await expect.poll(async () => JSON.parse(await page.evaluate(() => window.backup))[0]).toMatchObject({ path: 'c.py', contents: 'only here\n!', everSensitive: false })
})

test('text that was only in a deleted file’s tab goes to history if the file comes back different', async ({ page }) => {
  await start(page)
  await outside(page, 'a.py', null)
  await comeBack(page)
  await expect(bar(page)).toBeVisible()
  await outside(page, 'a.py', 'theirs = 1\n')
  await comeBack(page)
  await expectText(page, 'theirs = 1\n')
  await expect(bar(page)).toHaveCount(0)
  expect(await kept(page)).toContain('alpha = 1\n')
})

test('checking out a pull request without the file closes its tab too', async ({ page }) => {
  await page.addInitScript(() => { addEventListener('DOMContentLoaded', () => { window.branch = 'main' }) })
  await start(page)
  await page.keyboard.press('Control+Shift+p')
  await page.keyboard.type('pull requests')
  await page.locator('.palette').getByText('Git: pull requests').click()
  await page.locator('.history-row').filter({ hasText: 'A pull request' }).click()
  await page.evaluate(() => window.hold('git_checkout_pr'))
  await page.getByRole('button', { name: 'Check out locally' }).click()
  await expect.poll(() => page.evaluate(() => window.held('git_checkout_pr'))).toBe(true)
  await comeBack(page)
  await page.waitForTimeout(700)
  await expect(page.locator('.tab.is-gone')).toHaveCount(0)
  await page.evaluate(() => window.release('git_checkout_pr'))
  await expect(page.locator('.tab')).toHaveCount(1)
})

test('a deleted file’s text waits as a choice if history can’t keep it', async ({ page }) => {
  await start(page)
  await outside(page, 'a.py', null)
  await comeBack(page)
  await expect(bar(page)).toBeVisible()
  await page.evaluate(() => window.fail('history_save', 'The disk is full.'))
  await outside(page, 'a.py', 'theirs = 1\n')
  await comeBack(page)
  await expect(bar(page)).toContainText('a.py changed outside Still')
  await expectText(page, 'alpha = 1\n')
})

/** The longest time the page didn't answer while `change` was noticed. */
async function longestBlock(page: Page, change: () => Promise<void>, noticed: () => Promise<void>) {
  await page.evaluate(() => {
    let last = performance.now()
    window.blocked = 0
    const tick = () => { const now = performance.now(); window.blocked = Math.max(window.blocked, now - last); last = now; setTimeout(tick, 10) }
    tick()
  })
  await change()
  await noticed()
  return page.evaluate(() => window.blocked)
}

test('a large file rewritten from end to end doesn’t freeze Still', async ({ page }) => {
  // The same numbers every time, with nothing in common between the two versions.
  const numbers = (seed: number) => { let value = seed; return Array.from({ length: 6000 }, () => (value = value * 48271 % 2147483647) + ',' + (value = value * 48271 % 2147483647)).join('\n') + '\n' }
  const [before, after] = [numbers(1), numbers(2)]
  await start(page, {}, { 'data.csv': before }, null)
  const blocked = await longestBlock(page, async () => { await outside(page, 'data.csv', after); await comeBack(page) },
    () => expect(page.locator('.pane.is-current .cm-line').first()).toHaveText(after.split('\n')[0]))
  expect(blocked).toBeLessThan(2500)
})

test('a line added to a large log keeps the place and the keyboard', async ({ page }) => {
  const log = Array.from({ length: 5000 }, (_, index) => 'line ' + index + ' of a log that keeps growing while it is open').join('\n') + '\n'
  await start(page, {}, { 'run.log': log }, null)
  await content(page).click()
  await page.keyboard.press('Control+End')
  const top = () => page.locator('.pane.is-current .cm-scroller').evaluate(node => node.scrollTop)
  await expect.poll(top).toBeGreaterThan(50_000)
  const before = await top()
  await outside(page, 'run.log', log + 'the next line\n')
  await comeBack(page)
  await expect(content(page)).toContainText('the next line')
  expect(await top()).toBeGreaterThan(before - 100)
  await expect(content(page)).toBeFocused()
})
