import { expect, test, type Page } from '@playwright/test'
import { start } from './desktop'

// Line numbers, the current-line highlight and the line-length guide stay with the code, whatever changes
// the size or place of the text (F-125, F-064), and the editor shows its code after the drawer closes (F-137).

const settings = { lineGuide: 88, centerCode: true, wordWrap: false }
const lines = (count: number, text = 'def handler(request, response):  # some text') => (text + '\n').repeat(count)

/** The largest distance between a line number and its line, among those on screen. */
const drift = (page: Page) => page.evaluate(() => {
  const pane = document.querySelector('.pane.is-current')!
  const numbers = [...pane.querySelectorAll<HTMLElement>('.cm-lineNumbers .cm-gutterElement')].filter(item => item.style.visibility !== 'hidden')
  const rows = [...pane.querySelectorAll('.cm-line')]
  if (!rows.length || numbers.length !== rows.length) return Infinity
  return Math.max(...rows.map((row, index) => Math.abs(row.getBoundingClientRect().top - numbers[index].getBoundingClientRect().top)))
})

/** Where the guide is drawn, and where column 88 of the code is. */
const guide = (page: Page) => page.evaluate(() => {
  const content = document.querySelector<HTMLElement>('.pane.is-current .cm-content')!
  const row = [...content.querySelectorAll('.cm-line')].find(item => item.textContent!.length >= 88)!
  const walker = document.createTreeWalker(row, NodeFilter.SHOW_TEXT)
  let left = 88, node = walker.nextNode() as Text
  while (left > node.length) { left -= node.length; node = walker.nextNode() as Text }
  const range = document.createRange()
  range.setStart(node, left - 1); range.setEnd(node, left)
  // The browser's own answer for the place given to the background.
  const probe = document.createElement('div')
  probe.style.cssText = 'position: absolute; width: ' + getComputedStyle(content).backgroundPositionX
  content.parentElement!.append(probe)
  const drawn = content.getBoundingClientRect().left + probe.getBoundingClientRect().width
  probe.remove()
  return { drawn, column: range.getBoundingClientRect().right }
})
async function expectGuide(page: Page) { const { drawn, column } = await guide(page); expect(Math.abs(drawn - column)).toBeLessThan(1) }

test('line numbers follow the code when its size changes unannounced', async ({ page }) => {
  await start(page, settings, { 'a.py': lines(200) }, null)
  await expect.poll(() => drift(page)).toBeLessThan(1)
  for (const [name, value] of [['--editor-font-size', '17px'], ['--editor-line-height', '1.9'], ['--editor-font-size', '14px']]) {
    await page.evaluate(([name, value]) => document.documentElement.style.setProperty(name, value), [name, value])
    await expect.poll(() => drift(page)).toBeLessThan(1)
  }
})

test('line numbers match the code when the font arrives late', async ({ page }) => {
  let arrive = () => {}
  const late = new Promise<void>(resolve => { arrive = resolve })
  await page.route(/\.woff2?(\?|$)/, async route => { await late; await route.continue() })
  await start(page, settings, { 'a.py': lines(200) + 'x'.repeat(100) + '\n' + lines(20) }, null)
  arrive()
  await page.evaluate(() => document.fonts.ready)
  await expect.poll(() => drift(page)).toBeLessThan(1)
})

test('the line-length guide stays on its column', async ({ page }) => {
  await start(page, settings, { 'a.py': 'x'.repeat(100) + '\n' + lines(30) }, null)
  await expectGuide(page)
  await page.evaluate(() => document.documentElement.style.setProperty('--editor-font-size', '18px'))
  await expectGuide(page)
  // While the code glides to the middle as the sidebar goes, and once it's there.
  await page.keyboard.press('Control+b')
  for (let step = 0; step < 6; step++) { await expectGuide(page); await page.waitForTimeout(50) }
  await page.waitForTimeout(300)
  await expectGuide(page)
})

test('wrapped code too narrow for the guide shows none, and can’t be scrolled sideways to it', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 700 })
  await start(page, { ...settings, wordWrap: true }, { 'a.py': 'x '.repeat(100) + '\n' + lines(30) }, null)
  const scroller = page.locator('.pane.is-current .cm-scroller')
  expect(await scroller.evaluate(element => element.scrollWidth - element.clientWidth)).toBe(0)
})

test('the editor shows its code after the drawer closes', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('still.bars', JSON.stringify({ side: 'explorer', drawer: true }))
  })
  await start(page, settings, { 'a.py': lines(400) }, null)
  await page.locator('.pane.is-current .cm-content').click()
  await page.keyboard.press('Control+End')
  await page.reload()
  await expect(page.locator('.pane.is-current .cm-line').first()).toBeVisible()
  await page.keyboard.press('Control+j')
  await page.waitForTimeout(400)
  // Code is drawn at the top, middle and bottom of the editor.
  const shown = await page.locator('.pane.is-current .cm-scroller').evaluate(element => {
    const box = element.getBoundingClientRect(), rows = [...element.querySelectorAll('.cm-line')].map(row => row.getBoundingClientRect())
    return [.1, .5, .9].map(part => { const y = box.top + box.height * part; return rows.some(row => row.top <= y && row.bottom >= y) })
  })
  expect(shown).toEqual([true, true, true])
  expect(await drift(page)).toBeLessThan(1)
})

for (const by of ['Windows', 'Settings']) test('line numbers match a short file with motion turned off in ' + by, async ({ page }) => {
  if (by === 'Windows') await page.emulateMedia({ reducedMotion: 'reduce' })
  // The text is one size in the page and another in the editor. Nothing may arrive there in steps.
  await start(page, { ...settings, wordWrap: true, reduceMotion: by === 'Settings' }, { 'a.py': lines(5) }, null)
  for (let time = 0; time < 3; time++) {
    await page.waitForTimeout(500)
    expect(await drift(page)).toBeLessThan(1)
    await page.evaluate(size => document.documentElement.style.setProperty('--editor-font-size', size), 15 + time + 'px')
    expect(await page.evaluate(() => document.querySelector('.cm-editor')!.getAnimations({ subtree: true }).filter(item => item instanceof CSSTransition).length)).toBe(0)
    await page.reload()
    await expect(page.locator('.pane.is-current .cm-line').first()).toBeVisible()
  }
})
