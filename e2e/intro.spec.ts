import { test, expect, type Page } from '@playwright/test'

// The introduction's picture: the small icon's squares follow the setup steps, the large one stands still.

async function start(page: Page, settings: object = {}) {
  await page.addInitScript(settings => localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, ...settings })), settings)
  await page.goto('/')
  await page.getByRole('button', { name: 'Replay intro (preview)' }).click()
  await expect(page.locator('.intro')).toBeVisible()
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
  const large = page.locator('.intro-large')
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
