import { test, expect, type Page } from '@playwright/test'

// The introduction: the welcome page on the first start, then the setup. The small icon's squares follow the
// setup steps, the large ones stand still.

async function start(page: Page, settings: object = {}) {
  await page.addInitScript(settings => localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, ...settings })), settings)
  await page.goto('/')
  await page.getByRole('button', { name: 'Replay intro (preview)' }).click()
  await page.getByRole('button', { name: 'Get started' }).click()
  await expect(page.getByRole('heading', { name: 'Profile' })).toBeInViewport()
}

/** The middle of the strong and the grey square, in the icon's own units. */
const squares = (page: Page) => page.locator('.intro-mark').evaluate(mark => {
  const middle = (node: Element) => {
    const style = getComputedStyle(node)
    return [style.x, style.y].map(start => Math.round((parseFloat(start) + parseFloat(style.width) / 2) * 10) / 10)
  }
  return [middle(mark.querySelector(':scope > rect:last-child')!), middle(mark.querySelector('.intro-mark-soft > rect:last-child')!)]
})
const step = (page: Page, name: string) => page.locator('.intro-steps').getByRole('button', { name }).click()

test('the squares move on with each step, also when steps are skipped, and the large icon never moves', async ({ page }) => {
  await start(page)
  const large = page.locator('.intro-large.is-setup')
  const before = await large.innerHTML()
  await expect.poll(() => squares(page)).toEqual([[33.9, 14.1], [7.8, 29.4]])
  await step(page, 'Import')
  await expect.poll(() => squares(page)).toEqual([[33.9, 33.9], [7.8, 18.6]])
  await step(page, 'Editor')
  await expect.poll(() => squares(page)).toEqual([[14.1, 14.1], [29.4, 7.8]])
  await step(page, 'Git')
  await expect.poll(() => squares(page)).toEqual([[33.9, 14.1], [7.8, 29.4]])
  await step(page, 'Appearance')
  await expect.poll(() => squares(page)).toEqual([[14.1, 33.9], [7.8, 7.8]])
  expect(await large.innerHTML()).toBe(before)
  expect(await large.evaluate(node => node.getAnimations({ subtree: true }).length)).toBe(0)
})

test('with Reduce motion on, the squares are at once where they belong', async ({ page }) => {
  await start(page, { reduceMotion: true })
  await step(page, 'Editor')
  expect(await squares(page)).toEqual([[14.1, 14.1], [29.4, 7.8]])
})

test('the first start opens on the welcome page, and only its setup can be skipped', async ({ page }) => {
  await page.goto('/')
  const go = page.getByRole('button', { name: 'Get started' })
  const skip = page.getByRole('button', { name: 'Skip setup' })
  await expect(go).toBeVisible()
  await expect(page.getByText('Quiet on the surface.')).toBeVisible()
  await expect(skip).toBeHidden()
  await page.keyboard.press('Escape')
  await expect(go).toBeVisible()
  await page.keyboard.press('Enter')
  await expect(page.getByLabel('Your name')).toBeFocused()
  await expect(skip).toBeInViewport()
  // Its place in the setup: 36px from the left, 138px from the bottom.
  await expect.poll(async () => { const box = (await page.locator('.intro-mark').boundingBox())!; return [box.x, 720 - box.y - box.height, box.width].map(Math.round) }).toEqual([36, 138, 112])
  await skip.click()
  await expect(page.locator('.intro')).toHaveCount(0)
  await expect(page.locator('main.home h1')).toBeVisible()
  await page.reload()
  await expect(page.locator('main.home h1')).toBeVisible()
  await expect(page.locator('.intro')).toHaveCount(0)
})

test('with Reduce motion on, the welcome page is there at once', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: false, reduceMotion: true })))
  await page.goto('/')
  const go = page.getByRole('button', { name: 'Get started' })
  await go.waitFor()
  expect(await page.locator('.intro-side').evaluate(side => side.getAnimations({ subtree: true }).length)).toBe(0)
  expect(await go.evaluate(button => getComputedStyle(button).opacity)).toBe('1')
})
