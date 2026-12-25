import { expect, test, type Page } from '@playwright/test'
import { start } from './desktop'

// Quick open and search in projects too large to go through at once. What Rust answers is played here;
// the walk itself is tested in src-tauri (workspace.rs, walk_tests).

type Args = { rest: number | null; limit: number; query: string; only?: string[] }
declare global { interface Window { total: number; asked: Args[]; gate: Promise<void> | null; letGo: () => void; broken: boolean } }

/** A project of `total` files; the list holds the first 4,000. */
async function large(page: Page, total: number) {
  await start(page)
  await page.evaluate(total => {
    Object.assign(window, { total, asked: [], gate: null, broken: false })
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: (command: string, args: Args) => Promise<unknown> } }).__TAURI_INTERNALS__
    const before = internals.invoke
    const path = (i: number) => i === 4500 ? 'deep/orbit.py' : i === 150_000 ? 'far/orbit_far.py' : `src/file_${i}.txt`
    const part = (from: number, to: number) => Array.from({ length: Math.max(0, to - from) }, (_, i) => path(from + i))
    internals.invoke = async (command, args) => {
      if (command === 'list_files') return part(0, Math.min(4000, window.total)).map(path => ({ path, name: path.split('/').pop(), directory: false }))
      if (command === 'find_files') {
        window.asked.push(args)
        await window.gate
        if (window.broken) throw new Error('gone')
        const from = args.rest ?? 0, to = Math.min(window.total, from + args.limit)
        return { files: part(from, to), rest: to < window.total ? to : null }
      }
      if (command === 'search_workspace') {
        window.asked.push(args)
        await window.gate
        const hit = (path: string, line: number) => ({ path, line, column: 5, preview: 'def period(r):', skipped: 0 })
        if (args.query === 'perihelion') return { matches: [], files: 0, truncated: false, scanned: 217, rest: null, large: ['a.log', 'b.log', 'c.log'] }
        if (args.only) return { matches: [{ path: 'logs/big.log', line: 9, column: 5001, preview: 'x'.repeat(40) + 'period' + 'y'.repeat(100), skipped: 4960 }], files: 1, truncated: false, scanned: 1, rest: null, large: [] }
        if (args.rest) return { matches: [hit('tools/report.py', 63)], files: 1, truncated: false, scanned: 1234, rest: null, large: [] }
        return { matches: [hit('src/orbit.py', 12), hit('src/orbit.py', 31), hit('src/planet.py', 8)], files: 2, truncated: true, scanned: 20_000, rest: 7, large: ['logs/big.log'] }
      }
      return before(command, args)
    }
  }, total)
}
const hold = (page: Page) => page.evaluate(() => { window.gate = new Promise(resolve => { window.letGo = () => resolve() }) })
const release = (page: Page) => page.evaluate(() => { window.gate = null; window.letGo() })
const rows = (page: Page) => page.locator('.palette-result')
const note = (page: Page) => page.locator('.more-note')

test('files beyond the first 4,000 join the list, and the chosen row stays chosen', async ({ page }) => {
  await large(page, 6000)
  await hold(page)
  await page.keyboard.press('Control+p')
  await expect(note(page)).toHaveText('Looking through the rest of this project…')
  await page.keyboard.type('orbit')
  await expect(rows(page)).toHaveCount(0)
  await expect(page.locator('.palette')).not.toContainText('No matching')
  await page.locator('.palette input').fill('file_45')
  await page.keyboard.press('ArrowDown')
  const chosen = await page.locator('.palette-result.is-selected').innerText()
  await release(page)
  await expect(note(page)).toHaveCount(0)
  await expect(rows(page).filter({ hasText: 'file_4501.txt' })).toHaveCount(1)
  expect(await page.locator('.palette-result.is-selected').innerText()).toBe(chosen)
  await page.locator('.palette input').fill('orbit')
  await expect(rows(page).first()).toContainText('orbit.py')
})

test('a very large project stops at 100,000 files and goes on when asked, also by keyboard', async ({ page }) => {
  await large(page, 160_000)
  await page.keyboard.press('Control+p')
  await page.keyboard.type('orbit_far')
  await expect(note(page)).toContainText('Looked through the first 100,000 files.')
  await expect(page.locator('.palette')).toContainText('No matching files or commands.')
  await page.keyboard.press('Tab')
  await expect(note(page).getByRole('button')).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(rows(page).first()).toContainText('orbit_far.py')
  await expect(note(page)).toHaveCount(0)
  await expect(page.locator('.palette input')).toBeFocused()
  // Opened again: what was found is there at once, and it looks as far as before.
  await page.keyboard.press('Escape')
  await hold(page)
  await page.keyboard.press('Control+p')
  await page.keyboard.type('orbit_far')
  await expect(note(page)).toContainText('Looking')
  await expect(rows(page).first()).toContainText('orbit_far.py')
  await release(page)
  await expect(note(page)).toHaveCount(0)
})

test('closing stops the look, and a failed one says so', async ({ page }) => {
  await large(page, 90_000)
  await hold(page)
  await page.keyboard.press('Control+p')
  await expect(note(page)).toContainText('Looking')
  await page.keyboard.press('Escape')
  await release(page)
  await page.waitForTimeout(300)
  expect(await page.evaluate(() => window.asked.length)).toBe(1)
  await page.evaluate(() => { window.broken = true })
  await page.keyboard.press('Control+p')
  await expect(note(page)).toContainText('Couldn’t look through the rest of this project.')
  await page.evaluate(() => { window.broken = false })
  await note(page).getByRole('button', { name: 'Try again' }).click()
  await expect(note(page)).toHaveCount(0)
})

test('a small project is not looked through again', async ({ page }) => {
  await large(page, 3999)
  await page.keyboard.press('Control+p')
  await expect(rows(page).first()).toBeVisible()
  await page.waitForTimeout(300)
  expect(await page.evaluate(() => window.asked.length)).toBe(0)
})

test('search says what it left out, and goes on', async ({ page }) => {
  await large(page, 10)
  await page.keyboard.press('Control+Shift+f')
  await page.locator('.search-field input').fill('period')
  const notes = page.locator('.search-notes'), help = page.locator('.side-body .help').first()
  await expect(help).toHaveText('3 results in 2 files so far')
  await expect(notes).toContainText('Stopped after 20,000 files.')
  await expect(notes).toContainText('1 file over 1 MB was left out.')
  await notes.getByRole('button', { name: 'Search it too' }).focus()
  await page.keyboard.press('Enter')
  await expect(help).toHaveText('4 results in 3 files so far')
  await expect(page.locator('.search-field input')).toBeFocused()
  await expect(page.locator('.search-hit mark').last()).toHaveText('period')
  await expect(notes).not.toContainText('over 1 MB')
  await notes.getByRole('button', { name: 'Keep searching' }).click()
  await expect(help).toHaveText('5 results in 4 files')
  await expect(notes).toHaveCount(0)
  await page.locator('.search-field input').fill('perihelion')
  await expect(help).toHaveText('No results in 214 files')
  await expect(notes).toHaveText(/3 files over 1 MB were left out\.\s*Search them too/)
})

test('a search that goes on is dropped when something else is searched', async ({ page }) => {
  await large(page, 10)
  await page.keyboard.press('Control+Shift+f')
  await page.locator('.search-field input').fill('period')
  await expect(page.locator('.search-notes')).toBeVisible()
  await hold(page)
  await page.getByRole('button', { name: 'Keep searching' }).click()
  await page.locator('.search-field input').fill('perihelion')
  await release(page)
  await expect(page.locator('.side-body .help').first()).toHaveText('No results in 214 files')
  await expect(page.locator('.search-hit')).toHaveCount(0)
})
