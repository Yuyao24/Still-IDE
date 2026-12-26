import { expect, test, type Page } from '@playwright/test'
import { start, tab } from './desktop'

// Which files come back the next time a project opens.

const files = { 'c.py': 'charlie = 1\n', 'b.py': 'bravo = 1\n', 'a.py': 'alpha = 1\n' }
const session = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem('still.session./test')!) as { files: string[]; selected: string })
const close = (page: Page) => page.evaluate(() => window.emit('tauri://close-requested', null))
const closed = (page: Page) => page.evaluate(() => window.order.includes('plugin:window|destroy'))

test('a file opened just before closing Still is remembered', async ({ page }) => {
  await start(page, {}, files)
  await tab(page, 'c.py').click()
  await page.keyboard.press('Control+w')
  await expect.poll(async () => (await session(page)).files).toEqual(['b.py', 'a.py'])
  // Opened again and closed in one go, with no time in between.
  const kept = page.evaluate(() => new Promise<string>(resolve => {
    new MutationObserver((_, observer) => {
      if (![...document.querySelectorAll('.tab.is-active')].some(item => item.textContent?.includes('c.py'))) return
      observer.disconnect()
      requestAnimationFrame(() => { window.emit('tauri://close-requested', null); resolve(localStorage.getItem('still.session./test')!) })
    }).observe(document.body, { subtree: true, childList: true, attributes: true })
  }))
  await page.keyboard.press('Control+p')
  await page.keyboard.type('c.py')
  await page.keyboard.press('Enter')
  expect(JSON.parse(await kept)).toMatchObject({ files: expect.arrayContaining(['a.py', 'b.py', 'c.py']), selected: 'c.py' })
  await expect.poll(() => closed(page)).toBe(true)
})

test('closing Still while a project is still opening keeps its files', async ({ page }) => {
  await page.addInitScript(() => { const wait = setInterval(() => { if (window.hold) { clearInterval(wait); window.hold('read_file_checked') } }) })
  const opening = start(page, {}, files)
  await page.waitForFunction(() => window.held?.('read_file_checked'))
  await page.waitForTimeout(800)
  expect((await session(page)).files).toEqual(['c.py', 'b.py', 'a.py'])
  await close(page)
  await expect.poll(() => closed(page)).toBe(true)
  expect((await session(page)).files).toEqual(['c.py', 'b.py', 'a.py'])
  await page.evaluate(() => window.release('read_file_checked'))
  await opening
})

test('a slow folder doesn’t lose the files that were open', async ({ page }) => {
  await page.addInitScript(() => { const wait = setInterval(() => { if (window.hold) { clearInterval(wait); window.hold('list_directory') } }) })
  const opening = start(page, {}, files)
  await page.waitForFunction(() => window.held?.('list_directory'))
  await page.waitForTimeout(800)
  await page.evaluate(() => window.release('list_directory'))
  await opening
  await expect(page.locator('.tab')).toHaveCount(3)
})
