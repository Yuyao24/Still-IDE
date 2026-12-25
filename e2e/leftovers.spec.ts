import { expect, test, type Page } from '@playwright/test'
import { content, disk, start, tab } from './desktop'

// The small leftovers of the audit, each under its number.

const cell = (id: string, source: string, outputs: unknown[] = [], type = 'code') => ({ cell_type: type, id, metadata: {}, source: [source], ...(type === 'code' ? { execution_count: null, outputs } : {}) })
const book = (cells: object[]) => JSON.stringify({ cells, metadata: {}, nbformat: 4, nbformat_minor: 5 })
const menu = (page: Page) => page.locator('.menu:not(.is-exiting) > .menu-item .menu-label')
const copied = (page: Page) => page.evaluate(() => (window as unknown as { copied: string }).copied)
/** Answers of Rust that a test needs from the start. */
const reply = (page: Page) => page.addInitScript(() => {
  window.replies = {
    'plugin:clipboard-manager|write_text': args => { (window as unknown as { copied: string }).copied = (args as unknown as { text: string }).text },
    'plugin:clipboard-manager|read_text': () => 'pasted',
    read_binary: ({ path }) => { if (path.startsWith('locked')) throw new Error('Permission denied (os error 13)'); return btoa('not an image') },
  }
})

test('F-121 a large notebook has editors only near the screen, and they keep their text, size and undo', async ({ page }) => {
  const cells = Array.from({ length: 300 }, (_, index) => cell('c' + index, index % 3 ? `value_${index} = ${index}` : `def f_${index}(a):\n\treturn "${'a long line that wraps '.repeat(12)}"\n`))
  await start(page, {}, { 'n.ipynb': book(cells) }, null)
  const editors = page.locator('.nb-cell .cm-editor')
  await expect(page.locator('.nb-cell')).toHaveCount(300)
  await expect(page.locator('.nb-text').first()).toBeAttached()
  expect(await editors.count()).toBeLessThan(40)

  const box = (id: string) => page.locator(`[data-cell="${id}"] .nb-editor`)
  // Without an editor a cell is as tall as with one, so nothing jumps while scrolling.
  const far = await box('c150').evaluate(node => node.getBoundingClientRect().height)
  await page.locator('[data-cell="c0"] .cm-content').click()
  await page.keyboard.press('Control+End')
  await page.keyboard.type('# mine')
  await box('c150').scrollIntoViewIfNeeded()
  await expect(box('c150').locator('.cm-content')).toBeVisible()
  expect(Math.abs(await box('c150').evaluate(node => node.getBoundingClientRect().height) - far)).toBeLessThan(1)
  // In use, however far away; without the focus, only its text.
  await expect(box('c0').locator('.cm-editor')).toHaveCount(1)
  await box('c150').click()
  await expect(box('c0').locator('.cm-editor')).toHaveCount(0)
  await expect(box('c0').locator('.nb-text')).toContainText('# mine')
  expect(await editors.count()).toBeLessThan(60)
  // Reached with the keyboard it becomes an editor again, and can still be undone.
  await box('c0').locator('.nb-text').focus()
  await expect(box('c0').locator('.cm-content')).toBeFocused()
  await page.keyboard.press('Control+z')
  await expect(box('c0').locator('.cm-content')).not.toContainText('mine')
  await page.keyboard.type('x')
  await page.keyboard.press('Control+s')
  await expect.poll(async () => JSON.parse((await disk(page))['n.ipynb']).cells.length).toBe(300)
})

test('F-033 with F-121: undo still prefers newer edits of a cell whose editor was away when another was deleted', async ({ page }) => {
  await start(page, {}, { 'n.ipynb': book(Array.from({ length: 120 }, (_, index) => cell('c' + index, 'v = ' + index))) }, null)
  await page.locator('[data-cell="c0"] .cm-content').click()
  await page.keyboard.press('End')
  await page.keyboard.type('0')
  await page.locator('[data-cell="c110"]').scrollIntoViewIfNeeded()
  await page.locator('[data-cell="c110"]').hover()
  await page.locator('[data-cell="c110"]').getByLabel('Delete cell').click()
  await expect(page.locator('.nb-cell')).toHaveCount(119)
  await page.locator('[data-cell="c0"] .nb-editor').scrollIntoViewIfNeeded()
  await page.locator('[data-cell="c0"] .cm-content').click()
  await page.keyboard.press('Control+z')
  await expect(page.locator('.nb-cell')).toHaveCount(120)
  await expect(page.locator('[data-cell="c0"] .cm-content')).toHaveText('v = 00')
})

test('F-021 notebook cells and their outputs have Still’s menu', async ({ page }) => {
  await reply(page)
  await start(page, {}, { 'n.ipynb': book([cell('a', 'one = 1', [{ output_type: 'stream', name: 'stdout', text: ['printed\n'] }]), cell('b', '# Title', [], 'markdown')]) }, null)
  await page.locator('[data-cell="a"] .cm-content').click({ button: 'right' })
  await expect(menu(page)).toHaveText(['Cut', 'Copy', 'Paste', 'Select all', 'Toggle comment'])
  await page.getByRole('menuitem', { name: 'Select all' }).click()
  await page.locator('[data-cell="a"] .cm-line').click({ button: 'right', position: { x: 20, y: 5 } })
  await page.getByRole('menuitem', { name: 'Paste' }).click()
  await expect(page.locator('[data-cell="a"] .cm-content')).toHaveText('pasted')
  await page.locator('.nb-out').click({ button: 'right' })
  await page.getByRole('menuitem', { name: 'Copy output' }).click()
  await expect.poll(() => copied(page)).toBe('printed')
  await page.locator('.nb-markdown').click({ button: 'right' })
  await expect(menu(page)).toHaveText(['Copy', 'Select all'])
})

test('F-019 output and previews have Still’s menu, never the browser’s', async ({ page }) => {
  await reply(page)
  await start(page, {}, { 'a.py': 'alpha = 1\n', 'r.md': '# Title\n\nSome words\n' }, null)
  // Where the browser's own menu would open, nobody has prevented it by the time the event has gone everywhere.
  await page.evaluate(() => { addEventListener('contextmenu', event => { (window as unknown as { native: boolean }).native = !event.defaultPrevented }) })
  const native = () => page.evaluate(() => (window as unknown as { native: boolean }).native)
  await page.getByRole('radio', { name: /^Preview/ }).click()
  await page.locator('.doc-preview h1').click({ button: 'right' })
  expect(await native()).toBe(false)
  await page.getByRole('menuitem', { name: 'Select all' }).click()
  await page.locator('.doc-preview h1').click({ button: 'right' })
  await page.getByRole('menuitem', { name: /^Copy/ }).click()
  await expect.poll(() => copied(page)).toContain('Some words')
  await page.keyboard.press('Control+j')
  await page.getByRole('tab', { name: 'Output' }).click()
  await page.locator('.console-scroll').click({ button: 'right' })
  expect(await native()).toBe(false)
  await expect(menu(page)).toContainText(['Copy', 'Select all'])
  await page.keyboard.press('Escape')
})

test('F-016 right-clicking a line number is about that line, and leaves the caret alone', async ({ page }) => {
  await start(page, {}, { 'a.py': 'alpha = 1\nbeta = 2\ngamma = 3\n' })
  await content(page).click()
  await page.keyboard.press('Control+Home')
  await page.locator('.cm-lineNumbers .cm-gutterElement', { hasText: '3' }).click({ button: 'right' })
  await expect(menu(page)).toHaveText(['Add breakpoint', 'Stop only when…', 'Log a message instead…'])
  await page.getByRole('menuitem', { name: 'Add breakpoint' }).click()
  await page.locator('.cm-lineNumbers .cm-gutterElement', { hasText: '3' }).click({ button: 'right' })
  await expect(menu(page)).toHaveText(['Stop only when…', 'Log a message instead…', 'Remove breakpoint'])
  await page.keyboard.press('Escape')
  await content(page).focus()
  await page.keyboard.type('x')
  await expect(page.locator('.cm-line').first()).toHaveText('xalpha = 1')
})

test('F-034 Ctrl+H opens Replace', async ({ page }) => {
  await start(page, {}, { 'a.py': 'alpha = 1\nalpha = 2\n' })
  await content(page).click()
  await page.keyboard.press('Control+h')
  await expect(page.locator('.cm-search [name="search"]')).toBeFocused()
  await page.keyboard.press('Escape')
  await page.locator('.cm-line').first().dblclick({ position: { x: 24, y: 5 } })
  await page.keyboard.press('Control+h')
  await expect(page.locator('.cm-search [name="search"]')).toHaveValue('alpha')
  await expect(page.locator('.cm-search input[name="replace"]')).toBeFocused()
  await page.keyboard.type('beta')
  await page.locator('.cm-search [name="replaceAll"]').click()
  await expect(page.locator('.cm-line').nth(1)).toHaveText('beta = 2')
})

test('F-035 the notice about a notebook’s two versions leaves with the notebook', async ({ page }) => {
  await start(page, {}, { 'a.py': 'alpha = 1\n', 'n.ipynb': book([cell('a', 'one = 1')]) }, null)
  await page.locator('.nb-cell .cm-content').click()
  await page.keyboard.type('mine ')
  await page.evaluate(text => { window.disk['n.ipynb'] = text; window.modified += 5000 }, book([cell('a', 'theirs = 1')]))
  await page.evaluate(() => { dispatchEvent(new Event('blur')); dispatchEvent(new Event('focus')) })
  const toast = page.locator('.toast', { hasText: 'n.ipynb' })
  await expect(toast).toBeVisible()
  await tab(page, 'a.py').click()
  await expect(toast).toHaveCount(0, { timeout: 2000 })
})

test('F-036 a broken SVG says what is wrong', async ({ page }) => {
  await start(page, {}, { 'x.svg': '<svg xmlns="http://www.w3.org/2000/svg">\n<rect width="9" height="9"' }, null)
  await page.getByRole('radio', { name: /^Preview/ }).click()
  await expect(page.locator('.svg-problem')).toContainText(/This SVG has a mistake: line \d+: ./)
  await expect(page.locator('.svg-view')).toHaveCount(0)
})

test('F-036 a good SVG has no message', async ({ page }) => {
  await start(page, {}, { 'x.svg': '<svg xmlns="http://www.w3.org/2000/svg" width="90" height="90"><rect width="9" height="9"/></svg>' }, null)
  await page.getByRole('radio', { name: /^Preview/ }).click()
  await expect(page.locator('.svg-art rect')).toBeVisible()
  await expect(page.locator('.svg-problem')).toHaveCount(0)
})

test('F-037 a broken diagram shows the whole message, and maths in a diagram still works', async ({ page }) => {
  await start(page, {}, { 'r.md': '```mermaid\nflowchart LR\n  A --> B\n  B --> --> C\n```\n\n```mermaid\nflowchart LR\n  A["$$x^2$$"] --> B\n```\n' }, null)
  await page.getByRole('radio', { name: /^Preview/ }).click()
  await expect(page.locator('.doc-mermaid.is-error')).toContainText(/Parse error on line \d[\s\S]*\^[\s\S]*got/, { timeout: 20000 })
  await expect(page.locator('.doc-mermaid svg')).toBeVisible()
})

test('F-043 an image that is damaged or can’t be read says so', async ({ page }) => {
  await reply(page)
  await start(page, {}, { 'locked.png': '', 'bad.png': '' }, null)
  // The stand-in's tabs were opened as text; from the sidebar they open as pictures.
  for (const left of [1, 0]) { await page.keyboard.press('Control+w'); await expect(page.locator('.tab')).toHaveCount(left) }
  await page.getByRole('treeitem', { name: 'bad.png' }).click()
  await expect(page.locator('.image-view')).toContainText('This image couldn\'t be shown: the file is damaged')
  await page.getByRole('treeitem', { name: 'locked.png' }).click()
  await expect(page.locator('.image-view')).toContainText('Permission denied')
})

test('F-135 the command palette finds a file’s history', async ({ page }) => {
  await start(page)
  await page.keyboard.press('Control+Shift+k')
  await page.keyboard.type('history')
  await expect(page.locator('.palette-result', { hasText: 'History of this file…' })).toBeVisible()
})

test('R-01 Fullscreen is offered only when it does something', async ({ page }) => {
  await start(page, {}, { 'a.py': 'alpha = 1\n' })
  const button = page.locator('.tab-max')
  const row = async () => { await page.locator('button.brand').click(); await page.getByRole('menuitem', { name: 'View' }).click(); const count = await page.getByRole('menuitem', { name: 'Fullscreen editor' }).count(); await page.keyboard.press('Escape'); await page.keyboard.press('Escape'); return count }
  expect(await row()).toBe(1)
  await page.keyboard.press('Control+Shift+m')
  await expect(page.locator('.bench.max-editor')).toBeVisible()
  await expect(button).toHaveAttribute('aria-label', /^Restore/)
  await page.keyboard.press('Control+Shift+m')
  await expect(page.locator('.bench.max-editor')).toHaveCount(0)
  await page.keyboard.press('Control+w')
  await expect(page.locator('.tab')).toHaveCount(0)
  await expect(button).toHaveCount(0)
  await page.keyboard.press('Control+Shift+m')
  await expect(page.locator('.bench.max-editor')).toHaveCount(0)
  expect(await row()).toBe(0)
})

test('F-031 resting on the maximise button asks Windows for its Snap layouts', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { get: () => 'Win32' }))
  await start(page)
  const asked = () => page.evaluate(() => window.calls.show_snap_layouts ?? 0)
  const button = page.getByLabel('Toggle maximize')
  await button.hover()
  await page.mouse.move(300, 300)
  await page.waitForTimeout(800)
  expect(await asked()).toBe(0)
  await button.hover()
  await expect.poll(asked).toBe(1)
})

test('F-127 everything in the introduction changes theme together', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, theme: 'still-light', followSystem: false })))
  await page.goto('/')
  await page.getByRole('button', { name: 'Replay intro (preview)' }).click()
  await page.getByRole('button', { name: 'Get started' }).click()
  await page.locator('.intro-steps').getByRole('button', { name: 'Appearance' }).click()
  await page.waitForTimeout(1200)
  await page.getByRole('radio', { name: 'Dark', exact: true }).click()
  await expect(page.locator('html')).toHaveClass(/theme-dark/)
  // Once the theme has changed, no colour is still on its way to it.
  await page.waitForTimeout(100)
  const late = await page.evaluate(() => document.querySelector('.intro')!.getAnimations({ subtree: true }).filter(item => item instanceof CSSTransition && /color|fill/.test(item.transitionProperty)).length)
  expect(late).toBe(0)
})

test('F-122 the Vim keys still work, now that they load when chosen', async ({ page }) => {
  await start(page, { editorKeymap: 'vim' }, { 'a.py': 'alpha = 1\nbeta = 2\n' })
  await expect(page.locator('.cm-vim-panel')).toBeVisible()
  await content(page).click()
  await page.keyboard.type('ggdd')
  await expect(page.locator('.cm-line').first()).toHaveText('beta = 2')
})

const stashes = async (page: Page) => {
  await page.addInitScript(() => {
    addEventListener('DOMContentLoaded', () => { window.branch = 'main' })
    const stashed = [{ index: 0, message: 'On main: newer', when: 'now' }, { index: 1, message: 'On main: older', when: '1 day ago' }]
    const asked: { action: string; index: number | null; message: string | null }[] = []
    Object.assign(window, { stashed, asked })
    window.replies = { git_stash: args => { asked.push(args as unknown as typeof asked[0]); return stashed } }
  })
  await start(page)
}
const askedFor = (page: Page, action: string) => page.evaluate(action => (window as unknown as { asked: { action: string; index: number | null; message: string | null }[] }).asked.filter(call => call.action === action).map(({ index, message }) => ({ index, message })), action)
async function command(page: Page, label: string) {
  await page.keyboard.press('Control+Shift+p')
  await page.keyboard.type(label)
  await page.locator('.palette').getByText(label).click()
}
async function askToDrop(page: Page) {
  await command(page, 'Git: stashes…')
  await page.getByRole('menuitem', { name: /older/ }).click()
  await page.getByRole('menuitem', { name: 'Drop' }).click()
}

test('F-143 dropping a stash asks first, and never drops another one', async ({ page }) => {
  await stashes(page)
  const dialog = page.getByRole('dialog', { name: 'Drop this stash?' })
  await askToDrop(page)
  await expect(dialog).toContainText('On main: older')
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await expect(dialog).toHaveCount(0)
  await askToDrop(page)
  // Made in a terminal meanwhile.
  await page.evaluate(() => { (window as unknown as { stashed: object[] }).stashed.unshift({ index: 0, message: 'On main: newest', when: 'now' }) })
  await dialog.getByRole('button', { name: 'Drop' }).click()
  await expect(page.locator('.toast', { hasText: 'nothing was dropped' })).toBeVisible()
  expect(await askedFor(page, 'drop')).toEqual([])
  await page.evaluate(() => { (window as unknown as { stashed: object[] }).stashed.shift() })
  await askToDrop(page)
  await dialog.getByRole('button', { name: 'Drop' }).click()
  await expect.poll(() => askedFor(page, 'drop')).toEqual([{ index: 1, message: null }])
})

test('F-144 changes can be stashed without a note', async ({ page }) => {
  await stashes(page)
  await command(page, 'Git: stash changes')
  await page.getByRole('dialog', { name: 'Stash changes' }).getByRole('button', { name: 'Stash', exact: true }).click()
  await expect.poll(() => askedFor(page, 'push')).toEqual([{ index: null, message: '' }])
})
