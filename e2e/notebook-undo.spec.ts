import { expect, test } from '@playwright/test'
import { disk, start } from './desktop'

const notebook = JSON.stringify({ cells: ['first = 1', 'second = 2', 'third = 3'].map((source, index) => ({ cell_type: 'code', execution_count: null, id: 'c' + index, metadata: {}, outputs: [], source: [source] })), metadata: {}, nbformat: 4, nbformat_minor: 5 })

test('Ctrl+Z brings a deleted notebook cell back, right away and after looking at another tab (F-033)', async ({ page }) => {
  await start(page, {}, { 'a.py': 'alpha = 1\n', 'n.ipynb': notebook }, null)
  const cells = page.locator('.nb-cell .cm-content')
  const remove = async (index: number) => { await page.locator('.nb-cell').nth(index).hover(); await page.getByLabel('Delete cell').nth(index).click() }
  await expect(cells).toHaveText(['first = 1', 'second = 2', 'third = 3'])
  await remove(1)
  await expect(cells).toHaveText(['first = 1', 'third = 3'])
  await page.keyboard.press('Control+z')
  await expect(cells).toHaveText(['first = 1', 'second = 2', 'third = 3'])

  await remove(0)
  await page.locator('.tab', { hasText: 'a.py' }).click()
  await expect(cells).toHaveCount(0)
  await page.locator('.tab', { hasText: 'n.ipynb' }).click()
  await cells.first().click()
  await page.keyboard.press('Control+z')
  await expect(cells).toHaveText(['first = 1', 'second = 2', 'third = 3'])
  await page.keyboard.press('Control+s')
  await expect.poll(async () => JSON.parse((await disk(page))['n.ipynb']).cells.length).toBe(3)
})
