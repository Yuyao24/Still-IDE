import { test, expect, type Page } from '@playwright/test'

// Closing editor tabs in the browser preview (files live in localStorage there). A tab with unsaved
// work always asks before it closes, however it's closed, including a notebook edit still waiting for
// its debounce; a clean tab closes at once. The unsaved dot turns into the close X on hover and focus.

const book = (source: string) => JSON.stringify({
  cells: [{ cell_type: 'code', execution_count: null, id: 'c0', metadata: {}, outputs: [], source: [source] }],
  metadata: {}, nbformat: 4, nbformat_minor: 5,
}, null, 1) + '\n'

test.beforeEach(async ({ page }) => {
  await page.addInitScript(([notebook]) => {
    // Seeded once per test, so a reload inside a test keeps what the test did.
    if (sessionStorage.getItem('seeded')) return
    sessionStorage.setItem('seeded', '1')
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off' }))
    localStorage.setItem('still.preview.files', JSON.stringify({ 'n.ipynb': notebook }))
  }, [book('a = 1')])
  await page.goto('/')
  await page.getByText('Orbit Lab').first().click()
  await expect(page.locator('.tab').first()).toBeVisible()
})

async function openNotebook(page: Page) {
  await page.keyboard.press('Control+p')
  await page.keyboard.type('n.ipynb')
  await page.keyboard.press('Enter')
  await expect(page.locator('.nb-editor .cm-content').first()).toBeVisible()
}

/** Types into the notebook's first cell; `settle` waits past the notebook's 250 ms debounce. */
async function editNotebook(page: Page, settle: boolean) {
  const cell = page.locator('.nb-editor .cm-content').first()
  await cell.click()
  await page.keyboard.press('End')
  await page.keyboard.type('0')
  if (settle) await expect(notebookTab(page).locator('.tab-close.dirty')).toBeVisible()
  else await page.waitForTimeout(100)
}

const notebookTab = (page: Page) => page.locator('.tab').filter({ hasText: 'n.ipynb' })
const closeButton = (page: Page) => notebookTab(page).locator('.tab-close')
const prompt = (page: Page) => page.getByText('This file has unsaved changes.')

async function expectPromptThenCancel(page: Page) {
  await expect(page.getByText('Close n.ipynb?')).toBeVisible()
  await expect(prompt(page)).toBeVisible()
  await page.getByRole('button', { name: 'Cancel' }).click()
  await expect(prompt(page)).toBeHidden()
  await expect(notebookTab(page)).toHaveCount(1)
  await expect(page.locator('.nb-editor .cm-content').first()).toHaveText('a = 10')
  await expect(closeButton(page)).toHaveClass(/dirty/)
}

test('the close button asks before closing a notebook edited a moment ago (edit still waiting)', async ({ page }) => {
  await openNotebook(page)
  await editNotebook(page, false)
  await closeButton(page).click()
  await expectPromptThenCancel(page)
})

test('the close button asks before closing a notebook with unsaved changes, and Discard closes it', async ({ page }) => {
  await openNotebook(page)
  await editNotebook(page, true)
  await closeButton(page).click()
  await expect(prompt(page)).toBeVisible()
  await page.getByRole('button', { name: 'Discard changes' }).click()
  await expect(notebookTab(page)).toHaveCount(0)
})

test('middle-click asks before closing an unsaved tab', async ({ page }) => {
  await openNotebook(page)
  await editNotebook(page, true)
  await notebookTab(page).click({ button: 'middle' })
  await expectPromptThenCancel(page)
})

test('Ctrl+W asks before closing an unsaved tab, even right after typing', async ({ page }) => {
  await openNotebook(page)
  await editNotebook(page, false)
  await page.keyboard.press('Control+w')
  await expectPromptThenCancel(page)
})

test('a clean tab closes at once with no question', async ({ page }) => {
  await openNotebook(page)
  await expect(closeButton(page)).not.toHaveClass(/dirty/)
  await closeButton(page).click()
  await expect(notebookTab(page)).toHaveCount(0)
  await expect(prompt(page)).toBeHidden()
})

test('the unsaved dot turns into the close X on hover and keyboard focus', async ({ page }) => {
  await openNotebook(page)
  await editNotebook(page, true)
  const button = closeButton(page)
  const dot = button.locator('.tab-dot'), x = button.locator('.tab-x')
  // Neither hovered nor focused: the dot.
  await page.mouse.move(5, 5)
  await expect(dot).toBeVisible()
  await expect(x).toBeHidden()
  // Hovered: the X.
  await button.hover()
  await expect(x).toBeVisible()
  await expect(dot).toBeHidden()
  // Pointer away again: the dot.
  await page.mouse.move(5, 5)
  await expect(dot).toBeVisible()
  await expect(x).toBeHidden()
  // Reached with the keyboard (Tab from the tab's name): the X.
  await notebookTab(page).locator('.tab-select').focus()
  await page.keyboard.press('Tab')
  await expect(button).toBeFocused()
  await expect(x).toBeVisible()
  await expect(dot).toBeHidden()
  // Enter on the focused button closes safely.
  await page.keyboard.press('Enter')
  await expectPromptThenCancel(page)
})

test('a clean tab keeps its plain X', async ({ page }) => {
  await openNotebook(page)
  const button = closeButton(page)
  await expect(button.locator('.tab-dot')).toHaveCount(0)
  await expect(button.locator('svg')).toHaveCount(1)
  await button.hover()
  await expect(button).toBeVisible()
})
