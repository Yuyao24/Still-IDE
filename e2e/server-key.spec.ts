import { test, expect, type Page } from '@playwright/test'
import { start } from './desktop'

// The window that asks to compare a new server's key. When it is asked is tested in src-tauri.

const fingerprint = 'SHA256:c+FIgHtvFm7lZSZya/GvXaCH5QKGYW72IL83gZh/Yc4'
const direct = { algorithm: 'ED25519', fingerprint, server: 'deploy@build.example.com', leadsTo: null, behind: null }
const ask = (page: Page, request: number, key: object = direct) => page.evaluate(([request, key]) => window.emit('ssh-prompt', { request, host: 'build', prompt: '', kind: 'key', retry: false, kept: false, key }), [request, key] as const)
const sheet = (page: Page) => page.getByRole('dialog', { name: 'New server key' })
const answers = (page: Page) => page.evaluate(() => window.answers)

test('shows the server and the whole fingerprint, and only Connect accepts it', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  await start(page)
  await ask(page, 1)
  await expect(sheet(page)).toContainText('deploy@build.example.com')
  await expect(sheet(page)).toContainText('You haven’t connected to this server from Still before.')
  await expect(sheet(page)).toContainText('ED25519 key, SHA256 fingerprint')
  await expect(sheet(page).getByRole('img', { name: fingerprint })).toBeVisible()
  expect((await sheet(page).locator('.server-key-print span').allInnerTexts()).join('')).toBe(fingerprint.slice(7))
  await sheet(page).getByRole('button', { name: 'Copy' }).click()
  await expect(sheet(page).getByRole('button', { name: 'Copied' })).toBeVisible()
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(fingerprint)
  expect(await answers(page)).toEqual([])
  await sheet(page).getByRole('button', { name: 'Connect' }).click()
  await expect(sheet(page)).toHaveCount(0)
  expect(await answers(page)).toEqual([{ request: 1, answer: 'yes' }])
})

test('Enter, Escape, the cross and Cancel don’t accept it', async ({ page }) => {
  await start(page)
  const leave = [
    () => page.keyboard.press('Enter'),
    () => page.keyboard.press('Escape'),
    () => sheet(page).getByRole('button', { name: 'Close' }).click(),
    () => sheet(page).getByRole('button', { name: 'Cancel' }).click(),
  ]
  for (const [index, close] of leave.entries()) {
    await ask(page, index)
    await expect(sheet(page).getByRole('button', { name: 'Cancel' })).toBeFocused()
    await close()
    await expect(sheet(page)).toHaveCount(0)
  }
  expect(await answers(page)).toEqual(leave.map((_, request) => ({ request, answer: null })))
})

test('says which server on the way it is, one window after another', async ({ page }) => {
  await start(page)
  await ask(page, 1, { ...direct, server: 'gate.example.com', leadsTo: 'build.example.com' })
  await ask(page, 2, { ...direct, server: '<b>build</b>', behind: 'gate.example.com' })
  await expect(sheet(page)).toHaveCount(1)
  await expect(sheet(page)).toContainText('gate.example.com is the jump host on the way to build.example.com. You haven’t connected to it from Still before.')
  await sheet(page).getByRole('button', { name: 'Connect' }).click()
  await expect(sheet(page)).toContainText('<b>build</b> is the server behind the jump host.')
  await expect(sheet(page).getByRole('button', { name: 'Cancel' })).toBeFocused()
})

test('a double-click on Connect answers one window, and a question that ended goes away', async ({ page }) => {
  await start(page)
  await ask(page, 1)
  await ask(page, 2)
  await sheet(page).getByRole('button', { name: 'Connect' }).dblclick()
  await expect(sheet(page)).toHaveCount(1)
  expect(await answers(page)).toEqual([{ request: 1, answer: 'yes' }])
  await page.evaluate(() => window.emit('ssh-prompt', { request: 2, kind: 'closed' }))
  await expect(sheet(page)).toHaveCount(0)
  expect(await answers(page)).toHaveLength(1)
})
