import { expect, test } from '@playwright/test'
import { start } from './desktop'

const outlined = (element: Element) => { const style = getComputedStyle(element); return style.outlineStyle === 'solid' && style.outlineWidth === '1px' && style.outlineOffset === '-1px' }

test('the tab X and the search toggles are 24 by 24 pixels', async ({ page }) => {
  await start(page)
  await page.keyboard.press('Control+Shift+f')
  const targets = page.locator('.tab-close, .search-toggles .icon-btn')
  await expect(targets).toHaveCount(5)
  for (const target of await targets.all()) expect(await target.boundingBox()).toMatchObject({ width: 24, height: 24 })
  for (const toggle of await page.locator('.search-toggles .icon-btn').all()) {
    const box = (await toggle.boundingBox())!, field = (await page.locator('.search-field').boundingBox())!
    expect(box.y).toBeGreaterThanOrEqual(field.y)
    expect(box.y + 24).toBeLessThanOrEqual(field.y + field.height)
  }
})

test('line numbers use a readable colour, and the current one the text colour', async ({ page }) => {
  await start(page, {}, { 'a.py': 'alpha = 1\nbravo = 2\n' })
  await page.locator('.cm-content').click()
  const colors = await page.evaluate(() => {
    const style = (selector: string) => getComputedStyle(document.querySelector(selector)!)
    const probe = document.body.appendChild(document.createElement('i'))
    const value = (name: string) => { probe.style.color = `var(${name})`; return getComputedStyle(probe).color }
    return { number: style('.cm-lineNumbers .cm-gutterElement:not(.cm-activeLineGutter):not([style*="hidden"])').color, opacity: style('.cm-lineNumbers .cm-gutterElement').opacity, current: style('.cm-lineNumbers .cm-activeLineGutter').color, line: value('--line-number'), ink: value('--ink') }
  })
  expect(colors).toMatchObject({ number: colors.line, opacity: '1', current: colors.ink })
})

test('a menu row is outlined for the keyboard only', async ({ page }) => {
  await start(page)
  await page.locator('.tab').first().click({ button: 'right' })
  const rows = page.locator('.menu .menu-item')
  await rows.nth(1).hover()
  expect(await rows.nth(1).evaluate(outlined)).toBe(false)
  expect(await rows.first().evaluate(outlined)).toBe(false)
  await page.keyboard.press('ArrowDown')
  expect(await page.locator('.menu .menu-item:focus').evaluate(outlined)).toBe(true)
  await page.keyboard.press('Escape')
  // After typing in the editor too.
  await page.locator('.cm-content').click()
  await page.keyboard.type('x')
  await page.locator('.cm-content').click({ button: 'right' })
  await expect(page.locator('.menu .menu-item:focus')).toHaveCount(1)
  expect(await page.locator('.menu .menu-item:focus').evaluate(outlined)).toBe(false)
  await page.keyboard.press('ArrowDown')
  expect(await page.locator('.menu .menu-item:focus').evaluate(outlined)).toBe(true)
})

test('a project on Home is outlined for the keyboard only', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, openOnStart: 'home' })))
  await page.goto('/')
  const row = page.locator('.calm-row .project-open').first()
  await row.hover()
  expect(await row.evaluate(outlined)).toBe(false)
  await page.keyboard.press('Tab')
  await row.focus()
  expect(await row.evaluate(outlined)).toBe(true)
})
