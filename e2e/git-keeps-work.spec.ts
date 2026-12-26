import { expect, test, type Page } from '@playwright/test'
import { content, disk, expectText, start, tab, typeAtEnd } from './desktop'

// Git actions that replace files wait for unsaved work, and say what became of the person's commits.
// (What the Rust side keeps is tested in src-tauri/src/git.rs.)

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => { addEventListener('DOMContentLoaded', () => { window.branch = 'main' }) })
  await start(page)
})

const calls = (page: Page, command: string) => page.evaluate(command => window.calls[command] ?? 0, command)

async function palette(page: Page, label: string) {
  await page.keyboard.press('Control+Shift+p')
  await page.keyboard.type(label)
  await page.locator('.palette').getByText(label).click()
}

async function checkOut(page: Page) {
  await palette(page, 'Git: pull requests')
  await page.locator('.history-row').filter({ hasText: 'A pull request' }).click()
  await page.getByRole('button', { name: 'Check out locally' }).click()
}

test('a pull request isn’t checked out over unsaved changes', async ({ page }) => {
  await typeAtEnd(page, 'mine')
  await checkOut(page)
  await expect(page.locator('.toast').getByText('Save or close modified files before switching branches.')).toBeVisible()
  expect(await calls(page, 'git_checkout_pr')).toBe(0)
})

for (const [button, message] of [['Update', 'The 2 commits that aren’t in it are now in the branch pr-7-earlier.'], ['Switch without updating', 'It has 2 commits that aren’t in the pull request.']]) {
  test('commits of one’s own on a pull request that moved on: ' + button, async ({ page }) => {
    await page.evaluate(() => { window.diverged = true })
    await checkOut(page)
    const dialog = page.getByRole('dialog', { name: 'Update pr-7?' })
    await expect(dialog).toContainText('your branch pr-7 has 2 commits that aren’t in it')
    expect('a.py' in await disk(page)).toBe(true)
    await dialog.getByRole('button', { name: button, exact: true }).click()
    await expect(page.locator('.toast').getByText(message)).toBeVisible()
    await expect(page.locator('.tab')).toHaveCount(1)
  })
}

test('cancelling leaves the branch as it was', async ({ page }) => {
  await page.evaluate(() => { window.diverged = true })
  await checkOut(page)
  await page.getByRole('dialog', { name: 'Update pr-7?' }).getByRole('button', { name: 'Cancel' }).click()
  await expect(page.getByRole('button', { name: 'Check out locally' })).toBeEnabled()
  expect(await calls(page, 'git_checkout_pr')).toBe(1)
  await expect(page.locator('.tab')).toHaveCount(2)
})

test('a stash isn’t brought back over unsaved changes', async ({ page }) => {
  await typeAtEnd(page, 'mine')
  await palette(page, 'Git: bring back the latest stash')
  await expect(page.locator('.toast').getByText('Save or close modified files before bringing back a stash.')).toBeVisible()
  expect(await calls(page, 'git_stash')).toBe(0)
})

test('a stash that conflicts says so, and the open file shows both versions', async ({ page }) => {
  await page.evaluate(() => { window.fail('git_stash', 'The stash conflicts with your files in a.py.'); window.disk['a.py'] = '<<<<<<< Updated upstream\n'; window.modified += 1000 })
  await palette(page, 'Git: bring back the latest stash')
  await expect(page.locator('.toast').getByText('The stash conflicts with your files in a.py.')).toBeVisible()
  await expectText(page, '<<<<<<< Updated upstream\n')
  await expect(content(page)).toBeVisible()
})

const stashDialog = async (page: Page) => { await palette(page, 'Git: stash changes'); return page.getByRole('dialog', { name: 'Stash changes' }) }

test('stashing names the files whose unsaved text goes along, before and after', async ({ page }) => {
  await typeAtEnd(page, 'mine')
  await tab(page, 'b.py').click()
  await typeAtEnd(page, 'mine too')
  const dialog = await stashDialog(page)
  await expect(dialog).toContainText('2 files have unsaved text. Still saves them first, so that text goes into the stash too.')
  await expect(dialog.getByRole('listitem')).toHaveText(['b.py', 'a.py'])
  // Cancelling neither saves nor stashes.
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  expect(await calls(page, 'save_file') + await calls(page, 'git_stash')).toBe(0)
  await (await stashDialog(page)).getByRole('button', { name: 'Stash', exact: true }).click()
  await expect(page.locator('.toast', { hasText: 'Changes stashed.' })).toContainText('The unsaved text in b.py and a.py is in the stash too.')
  expect((await disk(page))['a.py']).toContain('mine')
})

test('a stash with everything saved says nothing about unsaved text', async ({ page }) => {
  const dialog = await stashDialog(page)
  await expect(dialog).toContainText('Puts your uncommitted changes')
  await expect(dialog).not.toContainText('unsaved')
  await dialog.getByRole('button', { name: 'Stash', exact: true }).click()
  await expect(page.locator('.toast', { hasText: 'Changes stashed.' })).not.toContainText('unsaved')
})

test('an ignored file with unsaved text isn’t said to be in the stash', async ({ page }) => {
  await page.evaluate(() => { window.replies = { git_ignored: () => ['a.py'] } })
  await typeAtEnd(page, 'mine')
  await tab(page, 'b.py').click()
  await typeAtEnd(page, 'mine too')
  const dialog = await stashDialog(page)
  await expect(dialog).toContainText('1 file has unsaved text. Still saves it first')
  await expect(dialog.getByRole('listitem')).toHaveText(['b.py'])
  await dialog.getByRole('button', { name: 'Stash', exact: true }).click()
  await expect(page.locator('.toast', { hasText: 'Changes stashed.' })).toContainText('The unsaved text in b.py is in the stash too.')
})
