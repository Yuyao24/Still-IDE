import { test, expect, type Page } from '@playwright/test'
import AxeBuilder from '@axe-core/playwright'
import { start, tab } from './desktop'

// Using Still without a mouse, and what a screen reader is told.

const book = JSON.stringify({
  cells: [{ cell_type: 'markdown', id: 'm', metadata: {}, source: ['# Title\n', '\n', '[a link](https://example.com)'] }, { cell_type: 'code', execution_count: null, id: 'c', metadata: {}, outputs: [], source: ['a = 1'] }],
  metadata: {}, nbformat: 4, nbformat_minor: 5,
}, null, 1) + '\n'

const now = (page: Page) => page.locator(':focus')
const editor = (page: Page) => page.locator('.pane.is-current .cm-content')
const openTab = (page: Page) => page.locator('.tab-list [role=tab][aria-selected=true]')
const names = (page: Page) => page.locator('.tab-list .tab-select').allInnerTexts()
const treeRow = (page: Page, name: string) => page.getByRole('treeitem', { name })

/** The browser preview with its sample project, which has folders. */
async function preview(page: Page, files: Record<string, string> = {}) {
  await page.addInitScript(files => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off' }))
    if (Object.keys(files).length) localStorage.setItem('still.preview.files', JSON.stringify(files))
  }, files)
  await page.goto('/')
}
async function project(page: Page, files?: Record<string, string>) {
  await preview(page, files)
  await page.getByText('Orbit Lab').first().click()
  await expect(editor(page)).toBeFocused()
}
async function open(page: Page, name: string) {
  await page.keyboard.press('Control+p')
  await page.keyboard.type(name)
  await page.keyboard.press('Enter')
  await expect(openTab(page)).toContainText(name)
}
async function problems(page: Page) {
  const { violations } = await new AxeBuilder({ page }).withRules(['aria-required-children', 'aria-required-parent', 'aria-allowed-role', 'aria-allowed-attr', 'aria-valid-attr-value', 'aria-hidden-focus', 'button-name', 'select-name', 'label', 'nested-interactive', 'landmark-no-duplicate-banner', 'label-content-name-mismatch']).analyze()
  return violations.map(item => item.id + ': ' + item.nodes[0].html.slice(0, 160))
}
const three = { 'c.py': 'c = 1\n', 'b.py': 'b = 1\n', 'a.py': 'a = 1\n' }

test('a Markdown cell of a notebook is reached and edited with the keyboard', async ({ page }) => {
  await project(page, { 'n.ipynb': book })
  await open(page, 'n.ipynb')
  const cell = page.locator('.nb-markdown')
  await expect(cell).toHaveAccessibleName('Markdown cell')
  await openTab(page).focus()
  for (let step = 0; step < 25 && !await cell.evaluate(node => node === document.activeElement); step++) await page.keyboard.press('Tab')
  await expect(cell).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(page.locator('.nb-cell.is-markdown .cm-content')).toBeFocused()
  await page.keyboard.press('Control+Home')
  await page.keyboard.press('End')
  await page.keyboard.type(' two')
  await page.keyboard.press('Escape')
  await expect(cell).toBeFocused()
  await expect(cell.locator('h1')).toHaveText('Title two')
  // Enter on a link in it is the link's own.
  await cell.locator('a').focus()
  await cell.locator('a').evaluate(node => node.addEventListener('click', event => event.preventDefault()))
  await page.keyboard.press('Enter')
  await expect(cell).toBeVisible()
  // On to the next cell.
  await cell.focus()
  await page.keyboard.press('Enter')
  await page.keyboard.press('Shift+Enter')
  await expect(page.locator('.nb-cell.is-code .cm-content')).toBeFocused()
  // And to a new one, made after it.
  await cell.focus()
  await page.keyboard.press('Enter')
  await page.keyboard.press('Alt+Enter')
  await expect(page.locator('.nb-cell')).toHaveCount(3)
  await page.waitForTimeout(100)
  await expect(page.locator('.nb-cell').nth(1).locator('.cm-content')).toBeFocused()
})

test('the open files are one Tab stop; the arrow keys move along them, Delete closes', async ({ page }) => {
  await start(page, {}, { ...three })
  await tab(page, 'a.py').locator('.tab-select').focus()
  await page.keyboard.press('ArrowLeft')
  await expect(tab(page, 'b.py').locator('.tab-select')).toBeFocused()
  await expect(editor(page)).toContainText('b = 1')
  await page.waitForTimeout(150)
  await page.keyboard.press('ArrowLeft')
  await expect(tab(page, 'c.py').locator('.tab-select')).toBeFocused()
  await expect(tab(page, 'c.py')).toHaveClass(/is-active/)
  await page.keyboard.press('End')
  await expect(tab(page, 'a.py').locator('.tab-select')).toBeFocused()
  // Next stop: past every tab and its close button.
  await page.keyboard.press('Tab')
  await expect(page.locator('.tab-add')).toBeFocused()
  await page.keyboard.press('Shift+Tab')
  await expect(tab(page, 'a.py').locator('.tab-select')).toBeFocused()
  await page.keyboard.press('Delete')
  await expect(page.locator('.tab')).toHaveCount(2)
  await expect(openTab(page)).toBeFocused()
  // Enter goes into the file.
  await page.keyboard.press('Enter')
  await expect(editor(page)).toBeFocused()
})

test('closing a tab never leaves the keyboard nowhere', async ({ page }) => {
  await start(page, {}, { ...three })
  // One that isn't open, with its close button.
  await tab(page, 'c.py').hover()
  await tab(page, 'c.py').locator('.tab-close').click()
  await expect(editor(page)).toBeFocused()
  // With unsaved changes: the question, then the next tab.
  await page.keyboard.type('x')
  await expect(openTab(page)).toHaveAccessibleName('a.py, unsaved')
  await openTab(page).focus()
  await page.keyboard.press('Delete')
  await expect(page.getByRole('dialog', { name: 'Close a.py?' })).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(openTab(page)).toBeFocused()
  await page.keyboard.press('Delete')
  await page.getByRole('button', { name: 'Discard changes' }).focus()
  await page.keyboard.press('Enter')
  await expect(tab(page, 'b.py').locator('.tab-select')).toBeFocused()
  await page.keyboard.press('Delete')
  await expect(page.locator('.tab')).toHaveCount(0)
  await expect(page.locator('.empty-keys button').first()).toBeFocused()
})

test('Ctrl+Shift+Page Up and Page Down move the open tab', async ({ page }) => {
  await start(page, {}, { ...three })
  await expect(editor(page)).toBeFocused()
  await page.keyboard.press('Control+Shift+PageUp')
  await expect.poll(() => names(page)).toEqual(['c.py', 'a.py', 'b.py'])
  await expect(editor(page)).toBeFocused()
  await openTab(page).focus()
  await page.keyboard.press('Control+Shift+PageUp')
  await page.keyboard.press('Control+Shift+PageUp')
  await expect.poll(() => names(page)).toEqual(['a.py', 'c.py', 'b.py'])
  await expect(openTab(page)).toBeFocused()
  await page.keyboard.press('Control+Shift+PageDown')
  await expect.poll(() => names(page)).toEqual(['c.py', 'a.py', 'b.py'])
  await expect(openTab(page)).toBeFocused()
  await expect(editor(page)).toHaveText(/a = 1/)
})

test('Shift+F10 opens the menu of what has the focus, and Escape goes back', async ({ page }) => {
  await start(page, {}, { ...three })
  const menu = page.locator('.menu:not(.is-exiting)')
  // The browser makes the menu event itself; here only the key press must not be swallowed.
  const swallowed = () => page.evaluate(() => { const event = new KeyboardEvent('keydown', { key: 'F10', shiftKey: true, bubbles: true, cancelable: true }); document.activeElement!.dispatchEvent(event); return event.defaultPrevented })
  expect(await swallowed()).toBe(false)
  for (const place of [openTab(page), editor(page), treeRow(page, 'b.py')]) {
    await place.focus()
    await place.dispatchEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 300, clientY: 200 })
    await expect(menu).toBeVisible()
    await page.keyboard.press('Escape')
    await expect(menu).toHaveCount(0)
    await expect(place).toBeFocused()
  }
})

test('a dialog keeps Tab inside and gives the focus back', async ({ page }) => {
  await preview(page)
  const button = page.getByRole('button', { name: 'New project' })
  await button.focus()
  await page.keyboard.press('Enter')
  const dialog = page.getByRole('dialog')
  await expect(dialog).toBeVisible()
  const inside = () => dialog.evaluate(node => node.contains(document.activeElement))
  for (const key of ['Tab', 'Shift+Tab']) for (let step = 0; step < 20; step++) { await page.keyboard.press(key); expect(await inside()).toBe(true) }
  await page.keyboard.press('Escape')
  await expect(button).toBeFocused()
  // A dialog over Settings, opened from a menu's row before that.
  await page.getByRole('button', { name: 'Actions for Orbit Lab' }).focus()
  await page.keyboard.press('Enter')
  await page.keyboard.press('Escape')
  await expect(page.getByRole('button', { name: 'Actions for Orbit Lab' })).toBeFocused()
  await page.getByRole('button', { name: 'Settings' }).focus()
  await page.keyboard.press('Enter')
  await page.locator('.settings-close, .settings-head button').focus()
  for (let step = 0; step < 4; step++) { await page.keyboard.press('Shift+Tab'); expect(await inside()).toBe(true) }
  await page.keyboard.press('Escape')
  await expect(page.getByRole('button', { name: 'Settings' })).toBeFocused()
})

test('Tab goes through Home and the project in the order of the screen', async ({ page }) => {
  await preview(page)
  await expect(page.getByText('Orbit Lab').first()).toBeVisible()
  const order = async (steps: number) => {
    const seen: number[] = []
    for (let step = 0; step < steps; step++) {
      await page.keyboard.press('Tab')
      seen.push(await page.evaluate(() => { const at = document.activeElement!; const part = at.closest('.chrome, .side, main, .drawer, .status'); return part ? ['chrome', 'side', 'main', 'home', 'drawer', 'status'].findIndex(name => part.classList.contains(name)) : -1 }))
    }
    return seen.filter((part, index) => part !== seen[index - 1])
  }
  expect(await order(8)).toEqual([0, 3])
  await page.getByText('Orbit Lab').first().click()
  await expect(editor(page)).toBeFocused()
  await page.locator('.chrome button').first().focus()
  const parts = await order(16)
  expect(parts).toEqual([0, 1])
  await page.locator('.tab-max').focus()
  await page.keyboard.press('Tab')
  await page.locator('.drawer-actions button').last().focus()
  await page.keyboard.press('Tab')
  await expect(page.locator('.status button').first()).toBeFocused()
})

test('switching how a Markdown file shows keeps the keyboard in it', async ({ page }) => {
  await start(page, {}, { 'n.md': '# Long\n\n' + 'word\n\n'.repeat(200) }, null)
  await expect(editor(page)).toBeFocused()
  // Edit, side by side, preview, and round again.
  for (let round = 0; round < 6; round++) {
    await page.keyboard.press('Control+Shift+V')
    await page.waitForTimeout(100)
    const alone = await page.locator('.preview-only').count()
    if (!alone) { await expect(editor(page)).toBeFocused(); continue }
    const box = page.locator('.doc-preview')
    await expect(box).toBeFocused()
    await page.keyboard.press('PageDown')
    await expect.poll(() => box.evaluate(node => node.scrollTop)).toBeGreaterThan(50)
  }
})

test('the other rows of tabs take the arrow keys and keep the focus', async ({ page }) => {
  await start(page, {}, { ...three })
  const side = page.getByRole('tablist', { name: 'Sidebar views' })
  await side.getByRole('tab', { name: 'Files' }).focus()
  await page.keyboard.press('ArrowRight')
  await expect(page.getByRole('textbox', { name: /search/i }).first()).toBeVisible()
  await page.waitForTimeout(150)
  await expect(side.getByRole('tab', { name: 'Search' })).toBeFocused()
  await page.keyboard.press('ArrowRight')
  await expect(side.getByRole('tab', { name: 'Git' })).toBeFocused()
  await expect(side.getByRole('tab', { selected: true })).toHaveAccessibleName('Git')
  await expect(side.locator('[tabindex="0"]')).toHaveCount(1)

  await page.keyboard.press('Control+j')
  await expect(page.locator('.session-tabs .session')).toHaveCount(1)
  await page.getByRole('button', { name: /^New terminal/ }).click()
  const sessions = page.getByRole('tablist', { name: 'Terminal sessions' })
  await sessions.getByRole('tab').last().focus()
  await page.keyboard.press('ArrowLeft')
  await page.waitForTimeout(150)
  await expect(sessions.getByRole('tab').first()).toBeFocused()
  await expect(sessions.getByRole('tab').first()).toHaveAttribute('aria-selected', 'true')
  await page.keyboard.press('Delete')
  await expect(page.locator('.session-tabs .session')).toHaveCount(1)
  await expect(sessions.getByRole('tab')).toBeFocused()

  const views = page.getByRole('tablist', { name: 'Console views' })
  await views.getByRole('tab', { selected: true }).focus()
  await page.keyboard.press('ArrowRight')
  await expect(views.getByRole('tab', { name: 'Output' })).toBeFocused()
  await page.keyboard.press('Home')
  await page.waitForTimeout(150)
  await expect(views.getByRole('tab', { name: 'Terminal' })).toBeFocused()
})

test('the files are a tree that the arrow keys walk', async ({ page }) => {
  await project(page)
  const tree = page.getByRole('tree', { name: 'Files' })
  await expect(tree.locator('[tabindex="0"]')).toHaveCount(1)
  await expect(tree.locator('[aria-selected=true]')).toHaveAttribute('aria-level', '3')
  const root = tree.getByRole('treeitem').first()
  await tree.locator('[aria-selected=true]').focus()
  // Out to the folder, close it, open it, and back in.
  await page.keyboard.press('ArrowLeft')
  const folder = tree.getByRole('treeitem', { name: 'src' })
  await expect(folder).toBeFocused()
  await page.keyboard.press('ArrowLeft')
  await expect(folder).toHaveAttribute('aria-expanded', 'false')
  await expect(folder).toBeFocused()
  await page.keyboard.press('ArrowRight')
  await expect(folder).toHaveAttribute('aria-expanded', 'true')
  await page.keyboard.press('ArrowRight')
  await expect(now(page)).toHaveAttribute('aria-level', '3')
  await page.keyboard.press('Home')
  await expect(root).toBeFocused()
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('ArrowUp')
  await expect(root).toBeFocused()
  await page.keyboard.press('r')
  await expect(now(page)).toHaveAttribute('data-name', /^r/i)
  await page.keyboard.press('Tab')
  await expect(page.locator('.outline-head')).toBeFocused()
  await page.keyboard.press('Shift+Tab')
  await expect(now(page)).toHaveAttribute('data-name', /^r/i)
  await page.keyboard.press('Enter')
  await expect(editor(page)).toBeFocused()
})

test('when a file with the focus goes away, the next row has it', async ({ page }) => {
  await start(page, {}, { ...three })
  await treeRow(page, 'b.py').focus()
  await page.keyboard.press('Delete')
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.evaluate(() => { delete window.disk['b.py'] })
  await page.getByRole('dialog').locator('button.primary').click()
  await expect(treeRow(page, 'b.py')).toHaveCount(0)
  await expect(now(page)).toHaveAttribute('role', 'treeitem')
})

test('nothing on the screen is wrongly named or grouped for a screen reader', async ({ page }) => {
  await project(page)
  expect(await problems(page)).toEqual([])
  await page.keyboard.press('Control+,')
  for (const name of ['Appearance', 'Editor', 'Formatting', 'Shortcuts', 'Git and GitHub', 'AI', 'Terminal', 'Projects', 'Servers', 'About & uninstall']) {
    await page.locator('.settings-nav').getByRole('button', { name, exact: true }).click()
    await expect(page.locator('.settings-head h2')).toHaveText(name)
    expect(await problems(page), name).toEqual([])
    if (name === 'Shortcuts') await expect(page.locator('.shortcut-row', { hasText: 'Leave the editor with the keyboard' })).toContainText('Esc, then Tab')
  }
})
