import { test, expect } from '@playwright/test'
import AxeBuilder from '@axe-core/playwright'

test.beforeEach(async ({ page }) => {
  // Skip the first-run intro so Home is shown.
  await page.addInitScript(() => localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true })))
})

test('home screen loads with no serious accessibility violations', async ({ page }) => {
  await page.goto('/')
  await expect(page.locator('main.home h1')).toBeVisible()
  await expect(page.getByLabel('Search projects')).toBeVisible()

  const results = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa']).analyze()
  const serious = results.violations.filter(v => v.impact === 'serious' || v.impact === 'critical')
  expect(serious, JSON.stringify(serious.map(v => ({ id: v.id, nodes: v.nodes.length })), null, 2)).toEqual([])
})
