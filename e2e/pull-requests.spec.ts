import { expect, type Page, test } from '@playwright/test'
import { start } from './desktop'

// The pull requests window while GitHub answers: hairlines where the text will be, only for a wait
// that's long enough, and gone (with nothing left over) once the answer is there.

const pull = (number: number, title: string) => ({ number, title, body: '', html_url: '', user: { login: 'someone' }, head: { ref: 'pr' }, base: { ref: 'main' }, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z' })
const file = { filename: 'src/one.ts', status: 'modified', additions: 1, deletions: 0, patch: '@@ -1 +1,2 @@\n one\n+two' }

/** GitHub answers when the test says so: window.answer(part of the address, answer, status). */
async function open(page: Page) {
  await start(page)
  await page.evaluate(() => {
    const asked: { id: string; url: string; done: (head: object) => void }[] = [], bodies = new Map<string, string>()
    window.replies.ai_fetch_start = ({ id, url }) => new Promise(done => { asked.push({ id, url, done: done as (head: object) => void }) })
    window.replies.ai_fetch_read = ({ id }) => { const body = bodies.get(id) ?? ''; bodies.delete(id); return new TextEncoder().encode(body).buffer }
    Object.assign(window, { answer: (part: string, body: unknown, status = 200) => {
      const at = asked.findIndex(item => item.url.includes(part))
      if (at < 0) return false
      const [item] = asked.splice(at, 1)
      bodies.set(item.id, JSON.stringify(body))
      item.done({ status, statusText: '', headers: [['content-type', 'application/json']] })
      return true
    } })
    // Every moment the hairlines were on screen.
    const seen: number[] = []
    Object.assign(window, { seen })
    const look = () => { if (document.querySelector('.skeleton.is-lines')) seen.push(performance.now()); requestAnimationFrame(look) }
    look()
  })
  await page.keyboard.press('Control+Shift+P')
  await page.keyboard.type('Git: pull requests')
  await page.keyboard.press('Enter')
}
const answer = (page: Page, part: string, body: unknown, status?: number) => expect.poll(() => page.evaluate(([part, body, status]) => (window as unknown as { answer: (...args: unknown[]) => boolean }).answer(part, body, status ?? undefined), [part, body, status] as const), { intervals: [10] }).toBe(true)
const seen = (page: Page) => page.evaluate(() => (window as unknown as { seen: number[] }).seen)
const lines = (page: Page, where: string) => page.locator(where + ' .skeleton.is-lines')

test('hairlines hold the place of the list, then of the changed files', async ({ page }) => {
  await open(page)
  await expect(lines(page, '.pr-side')).toBeVisible()
  await expect(page.locator('.pr-side [role=status]')).toHaveText('Loading…')
  const line = await page.locator('.pr-side .skeleton .history-row').first().boundingBox()
  await answer(page, '/pulls?', [pull(7, 'A pull request'), pull(8, 'Another one')])
  const row = page.locator('button.history-row').filter({ hasText: 'A pull request' })
  await expect(row).toBeVisible()
  await expect(page.locator('.pr-side .skeleton')).toHaveCount(0)
  // The row stands exactly where its hairlines were.
  expect(await row.boundingBox()).toEqual(line)

  await row.click()
  await expect(lines(page, '.pr-main')).toBeVisible()
  const head = await page.locator('.pr-main .pr-file-head').first().boundingBox()
  await answer(page, '/pulls/7/files', [file])
  await expect(page.locator('.pr-file-name')).toHaveText('src/one.ts')
  await expect(page.locator('.skeleton')).toHaveCount(0)
  const summary = await page.locator('.pr-file summary').boundingBox()
  expect(summary!.y).toBeCloseTo(head!.y, 0)
  // As wide as before, too: the page doesn't grow with what arrives.
  expect(summary!.width).toBeCloseTo(head!.width, 0)
  expect(Math.abs(summary!.height - head!.height)).toBeLessThan(2)
})

test('a quick answer shows no hairlines, and a later one doesn’t flash them', async ({ page }) => {
  await open(page)
  await answer(page, '/pulls?', [pull(7, 'A pull request')])
  const row = page.locator('button.history-row')
  await expect(row).toBeVisible()
  await page.waitForTimeout(500)
  expect(await seen(page)).toEqual([])
  // The files come just after their hairlines do.
  await row.click()
  await lines(page, '.pr-main').waitFor()
  await answer(page, '/pulls/7/files', [file])
  await expect(page.locator('.pr-file-name')).toBeVisible()
  const times = await seen(page)
  expect(times.at(-1)! - times[0]).toBeGreaterThan(340)
})

test('an error takes the place of the hairlines, and Refresh waits again', async ({ page }) => {
  await open(page)
  await lines(page, '.pr-side').waitFor()
  await answer(page, '/pulls?', { message: 'Not Found' }, 404)
  await expect(page.locator('.pr-side .full-empty')).toContainText('GitHub could not find this repository')
  await expect(page.locator('.skeleton')).toHaveCount(0)
  await page.getByRole('button', { name: 'Refresh' }).last().click()
  await expect(lines(page, '.pr-side')).toBeVisible()
  await expect(page.locator('.pr-side .full-empty')).toHaveCount(0)
  await answer(page, '/pulls?', [])
  await expect(page.locator('.pr-side .full-empty')).toHaveText('No open pull requests.')
})

test('with less motion the hairlines are there, but nothing glides', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' })
  await open(page)
  await expect(lines(page, '.pr-side')).toBeVisible()
  expect(await page.locator('.pr-side .skeleton').evaluate(node => getComputedStyle(node, '::after').animationName)).toBe('none')
})
