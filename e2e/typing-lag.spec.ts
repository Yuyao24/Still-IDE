import { test, expect, type Page } from '@playwright/test'

// Typing must not depend on what else is open. Every open file used to be coloured again for the overview
// on each keystroke, even with the overview closed, so one minified file made every key take over a second.
// The limit is far from both sides: a key takes tens of milliseconds now and took well over a second then.
const limit = 600

/** One line of JavaScript, `length` characters long, like a minified file. */
const minified = (length: number) => ('var a=' + Array.from({ length: Math.ceil(length / 30) }, (_, i) => `{k${i}:"v${i}",f:function(x){return x*${i}}}`).join(',')).slice(0, length) + ';\n'

/** An icon whose path runs far past a card's edge; the lines after it are coloured by how that line ends. */
const longPath = `export const Icon = () => <svg>\n  <path d="${'M12 3v18 '.repeat(250)}" />\n  <circle fill="red" />\n</svg>\n`

test.beforeEach(async ({ page }) => {
  await page.addInitScript(([text, icon]) => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off' }))
    localStorage.setItem('still.preview.files', JSON.stringify({ 'bundle.min.js': text, 'Icon.tsx': icon }))
  }, [minified(200_000), longPath])
  await page.goto('/')
  await page.getByText('Orbit Lab').first().click()
  await expect(page.locator('.tab').first()).toBeVisible()
  await openFile(page, 'bundle.min.js')
})

async function openFile(page: Page, name: string) {
  await page.keyboard.press('Control+p')
  await page.keyboard.type(name)
  await page.keyboard.press('Enter')
  await expect(page.getByRole('textbox', { name })).toBeVisible()
}

/** The median time from a key going down to the next frame being done, over a few keys. */
async function keyTime(page: Page) {
  await page.evaluate(() => {
    const times: number[] = []
    Object.assign(window, { keyTimes: times })
    document.addEventListener('keydown', () => {
      const start = performance.now()
      requestAnimationFrame(() => { const after = new MessageChannel(); after.port1.onmessage = () => times.push(performance.now() - start); after.port2.postMessage(0) })
    }, { capture: true })
  })
  const times = () => page.evaluate(() => (window as unknown as { keyTimes: number[] }).keyTimes)
  // Each key waits for the one before, so one key's work isn't counted in the next one's time.
  for (let i = 1; i <= 5; i++) {
    await page.keyboard.press('x')
    await expect.poll(async () => (await times()).length, { intervals: [20] }).toBe(i)
  }
  return (await times()).sort((a, b) => a - b)[2]
}

test('typing stays quick with a minified file open in another tab', async ({ page }) => {
  await openFile(page, 'app.py')
  await page.locator('.cm-content').last().click()
  await page.keyboard.press('Control+End')
  expect(await keyTime(page)).toBeLessThan(limit)
  await expect(page.locator('.cm-content').last()).toContainText('xxxxx')
})

test('typing stays quick in a file with a very long line', async ({ page }) => {
  await page.locator('.cm-content').last().focus()
  await page.keyboard.press('Control+End')
  expect(await keyTime(page)).toBeLessThan(limit)
  await expect(page.locator('.cm-content').last()).toContainText('xxxxx')
})

test('the overview still shows every open file in colour, with the text as it is now', async ({ page }) => {
  await openFile(page, 'app.py')
  await page.locator('.cm-content').last().click()
  await page.keyboard.press('Control+Home')
  await page.keyboard.type('zebra = 1')
  await page.keyboard.press('Control+Alt+o')
  const card = (name: string) => page.getByRole('button', { name: name + '. Enter to open' })
  await expect(card('app.py').locator('pre')).toContainText('zebra = 1')
  await expect(card('app.py').locator('pre [class^="tok-"]').first()).toBeVisible()
  await expect(card('bundle.min.js').locator('pre')).toContainText('var a={k0:"v0"')
  await expect(card('bundle.min.js').locator('pre .tok-keyword').first()).toHaveText('var')
  await page.keyboard.press('Escape')
  await expect(page.locator('.overview')).toHaveCount(0)
})

test('a very long line on an overview card leaves the colours after it alone', async ({ page }) => {
  await openFile(page, 'Icon.tsx')
  await page.keyboard.press('Control+Alt+o')
  const code = page.getByRole('button', { name: 'Icon.tsx. Enter to open' }).locator('pre')
  await expect(code.locator('.tok-attribute').filter({ hasText: 'fill' })).toHaveCount(1)
  await expect(code.locator('.tok-string').filter({ hasText: '"red"' })).toHaveCount(1)
  // The long line itself is drawn only as far as a card could ever show.
  expect(((await code.textContent()) ?? '').split('\n')[1]).toHaveLength(1000)
})
