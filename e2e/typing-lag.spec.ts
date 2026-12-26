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

/** The coloured pieces of the open file: how many there are, and how much of the code on screen has none around it. */
const colours = (page: Page) => page.locator('.cm-content').last().evaluate(content => {
  const box = content.closest('.cm-scroller')!.getBoundingClientRect(), walker = document.createTreeWalker(content, NodeFilter.SHOW_TEXT)
  let plain = 0, seen = 0
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const range = document.createRange()
    range.selectNodeContents(node)
    if (![...range.getClientRects()].some(rect => rect.top >= box.top && rect.bottom <= box.bottom)) continue
    seen += node.textContent!.length
    // (Commas and spaces between coloured pieces are plain; a run of code without any colour isn't.)
    if (node.parentElement!.classList.contains('cm-line') && node.textContent!.length > 12) plain += node.textContent!.length
  }
  return { pieces: content.querySelectorAll('span').length, seen, plain }
})

test('a very long line is coloured where it is on screen, at the start, further down and at the end', async ({ page }) => {
  await expect.poll(async () => (await colours(page)).plain).toBe(0)
  // Read to its end by now (the check for mistakes found the one there), as it soon is on opening.
  await expect(page.locator('.cm-lint-marker-error').first()).toBeVisible({ timeout: 15_000 })
  for (const place of [0, .4, 1]) {
    // Measured in the frame the scroll is drawn in: there is no moment without colours.
    await page.locator('.cm-scroller').last().evaluate((scroller, place) => new Promise<void>(done => {
      scroller.scrollTop = place * (scroller.scrollHeight - scroller.clientHeight)
      requestAnimationFrame(() => requestAnimationFrame(() => done()))
    }), place)
    const { pieces, seen, plain } = await colours(page)
    expect(seen).toBeGreaterThan(1000)
    expect(plain).toBe(0)
    // Colouring all that is drawn of it would take over 3,000 pieces, and all of the line 50,000.
    expect(pieces).toBeLessThan(3000)
  }
})

test('typing in a large file waits for nothing that goes through all of it', async ({ page }) => {
  await page.evaluate(() => {
    const code = Array.from({ length: 60_000 }, (_, i) => i % 5 ? `    value_${i} = compute(${i}, "text")` : `def function_${i}(a, b):`).join('\n')
    localStorage.setItem('still.preview.files', JSON.stringify({ 'large.py': code + '\ndef broken(:\n' }))
  })
  // (The page starts over with the files of beforeEach, so this one is put beside them.)
  await page.addInitScript(files => localStorage.setItem('still.preview.files', files), await page.evaluate(() => localStorage.getItem('still.preview.files')!))
  await page.goto('/')
  await page.getByText('Orbit Lab').first().click()
  await expect(page.locator('.tab').first()).toBeVisible()
  await openFile(page, 'large.py')
  // The mistake on the last line is found, though the file is read in steps.
  await page.locator('.cm-content').last().focus()
  await page.keyboard.press('Control+End')
  await expect(page.locator('.cm-lintRange-error').first()).toBeVisible({ timeout: 20_000 })
  await page.keyboard.press('Control+Home')
  await page.evaluate(() => {
    const long: number[] = []
    Object.assign(window, { longest: long })
    new PerformanceObserver(list => { for (const entry of list.getEntries()) long.push(entry.duration) }).observe({ entryTypes: ['longtask'] })
  })
  // Slow enough for suggestions, symbols and the check for mistakes to start between the keys.
  await page.keyboard.type('zebra = 1', { delay: 300 })
  await page.waitForTimeout(1500)
  expect(Math.max(0, ...await page.evaluate(() => (window as unknown as { longest: number[] }).longest))).toBeLessThan(250)
  await expect(page.locator('.cm-content').last()).toContainText('zebra = 1')
})

test('the caret blinks only once the keys pause, and no animation runs for it', async ({ page }) => {
  await openFile(page, 'app.py')
  await page.locator('.cm-content').last().click()
  const caret = page.locator('.cm-focused .cm-cursorLayer')
  const shown = () => caret.evaluate(layer => getComputedStyle(layer).opacity === '1')
  await expect.poll(shown, { intervals: [50] }).toBe(false)
  await expect.poll(shown, { intervals: [50] }).toBe(true)
  for (let i = 0; i < 8; i++) {
    await page.keyboard.press('x')
    expect(await shown()).toBe(true)
    await page.waitForTimeout(150)
  }
  expect(await caret.evaluate(layer => layer.getAnimations().length)).toBe(0)
  await expect.poll(shown, { intervals: [50] }).toBe(false)
  // Somewhere else, it waits visible for the keyboard to come back.
  await page.keyboard.press('Control+p')
  await expect.poll(() => page.locator('.cm-cursorLayer').last().evaluate(layer => layer.style.opacity)).toBe('')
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
