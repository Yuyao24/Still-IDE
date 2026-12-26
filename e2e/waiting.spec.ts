import { expect, type Page, test } from '@playwright/test'
import { held, start, tab } from './desktop'

// Things that can take long or get long: database queries, notebook outputs, recording memory. And
// where Still keeps the GitHub sign-in, which it asks first on a computer without a password store.

const command = async (page: Page, name: string) => {
  await page.keyboard.press('Control+Shift+P')
  await page.keyboard.type(name)
  await page.getByRole('option', { name }).first().click()
}

const rows = (from: number, count: number) => Array.from({ length: count }, (_, index) => [String(from + index), 'star ' + (from + index)])

async function openDatabase(page: Page) {
  await page.addInitScript(() => {
    localStorage.setItem('still.db./test', JSON.stringify([{ id: 'one', label: 'sky.db', kind: 'sqlite', path: 'sky.db', source: 'saved' }, { id: 'two', label: 'sea.db', kind: 'sqlite', path: 'sea.db', source: 'saved' }]))
  })
  await start(page)
  await page.evaluate(() => { window.replies.db_connections = () => []; window.replies.db_tables = () => [] })
  // The panel below opens with any of its tabs.
  await command(page, 'Profile memory of this file')
  await page.getByRole('tab', { name: 'Database', exact: true }).click()
  await page.locator('.db-label', { hasText: 'sky.db' }).click()
  await page.getByRole('textbox', { name: 'SQL' }).fill('SELECT * FROM stars')
}

const run = (page: Page) => page.locator('.db-actions').getByRole('button', { name: 'Run' })
const status = (page: Page) => page.locator('.db-actions .dbg-status')

test.setTimeout(15_000)

test('a query shows its first 2,000 rows and more on request', async ({ page }) => {
  await openDatabase(page)
  await page.evaluate(([first, second]) => {
    const page = { columns: ['id', 'name'], changed: null, statements: 1, millis: 38 }
    window.replies.db_query = () => ({ ...page, rows: first, truncated: true, more: true })
    window.replies.db_more = ({ skip }) => { if (Number(skip) !== 2000) throw new Error('skip ' + skip); return { ...page, rows: second, truncated: false, more: false } }
  }, [rows(1, 2000), rows(2001, 5)])
  await run(page).click()
  await expect(status(page)).toHaveText('First 2,000 rows · 38 ms')
  await page.getByRole('button', { name: 'Load 2,000 more' }).click()
  await expect(status(page)).toHaveText('2,005 rows · 38 ms')
  await expect(page.locator('.db-grid tbody tr')).toHaveCount(2005)
  await expect(page.getByText('There are more rows.')).toHaveCount(0)
})

test('a running query can be stopped, and says how long it has run', async ({ page }) => {
  await openDatabase(page)
  await page.evaluate(() => {
    let stop = (_: Error) => {}
    window.replies.db_query = () => new Promise((_, reject) => { stop = reject })
    window.replies.db_stop = () => { stop(Object.assign(new Error(), { toString: () => 'STOPPED' })) }
  })
  await run(page).click()
  await expect(run(page)).toHaveCount(0)
  await expect(status(page)).toHaveText('Running · 1 s')
  // Another one waits its turn.
  await page.getByRole('textbox', { name: 'SQL' }).press('Control+Enter')
  await expect(page.getByText('A query is still running. Stop it first.')).toBeVisible()
  await page.locator('.db-actions').getByRole('button', { name: 'Stop' }).click()
  await expect(status(page)).toHaveText(/^Stopped after \d+ s$/)
  await expect(page.getByText('You stopped this query, so it has no results.')).toBeVisible()
  await expect(run(page)).toBeEnabled()
})

test('a result that comes after another database was picked isn’t shown there', async ({ page }) => {
  await openDatabase(page)
  await page.evaluate(() => { window.replies.db_query = () => ({ columns: ['id'], rows: [['1']], changed: null, truncated: false, more: false, statements: 1, millis: 1 }); window.hold('db_query') })
  await run(page).click()
  await held(page, 'db_query')
  await page.locator('.db-label', { hasText: 'sea.db' }).click()
  await page.evaluate(() => window.release('db_query'))
  await expect(page.getByRole('group', { name: 'The query on sky.db is done.' })).toBeVisible()
  await expect(page.locator('.db-grid')).toHaveCount(0)
})

test('an open transaction is shown until it ends', async ({ page }) => {
  await openDatabase(page)
  const note = page.getByText('Not saved yet: a transaction is open.')
  await page.evaluate(() => {
    let open = false
    window.replies.db_in_transaction = ({ conn }) => open && (conn as unknown as { path: string }).path === 'sky.db'
    window.replies.db_query = ({ sql }) => {
      if (sql === 'bad') throw new Error('no such table')
      open = sql === 'BEGIN' || (open && sql !== 'COMMIT')
      return { columns: [], rows: [], changed: 1, truncated: false, more: false, statements: 1, millis: 1 }
    }
  })
  const type = async (sql: string) => { await page.getByRole('textbox', { name: 'SQL' }).fill(sql); await run(page).click() }
  await type('BEGIN')
  await expect(note).toBeVisible()
  await expect(status(page)).toHaveText('1 row changed · 1 ms · Transaction open')
  await type('bad')
  await expect(status(page)).toHaveText('The query failed. · Transaction open')
  await expect(note).toBeVisible()
  // It belongs to its database.
  await page.locator('.db-label', { hasText: 'sea.db' }).click()
  await expect(note).toHaveCount(0)
  await page.locator('.db-label', { hasText: 'sky.db' }).click()
  await expect(note).toBeVisible()
  await type('COMMIT')
  await expect(status(page)).toHaveText('1 row changed · 1 ms')
  await expect(note).toHaveCount(0)
})

test('closing Still and leaving the project ask while a transaction is open', async ({ page }) => {
  await openDatabase(page)
  await page.evaluate(() => { window.replies.db_open_transactions = () => ['sky.db'] })
  const closed = () => page.evaluate(() => window.order.includes('plugin:window|destroy'))
  const close = () => page.evaluate(() => window.emit('tauri://close-requested', null))
  await close()
  const ask = page.getByRole('dialog', { name: 'Close Still?' })
  await expect(ask).toContainText('A transaction is still open in sky.db. Closing Still undoes its changes. To keep them, run COMMIT first.')
  await ask.getByRole('button', { name: 'Cancel' }).click()
  await page.keyboard.press('Control+Shift+H')
  const leave = page.getByRole('dialog', { name: 'Leave Test?' })
  await expect(leave).toContainText('Leaving the project undoes its changes.')
  await expect(leave.getByRole('button', { name: 'Undo and leave' })).toBeVisible()
  await leave.getByRole('button', { name: 'Cancel' }).click()
  // Two of them are listed.
  await page.evaluate(() => { window.replies.db_open_transactions = () => ['sea.db', 'sky.db'] })
  await close()
  await expect(ask).toContainText('sea.db: open transaction')
  await expect(ask).toContainText('sky.db: open transaction')
  expect(await page.evaluate(() => window.calls.db_undo_open ?? 0)).toBe(0)
  expect(await closed()).toBe(false)
  await ask.getByRole('button', { name: 'Undo and close' }).click()
  await expect.poll(closed).toBe(true)
})

test('restarting to update names the open transaction', async ({ page }) => {
  await openDatabase(page)
  await page.evaluate(() => {
    window.replies.db_open_transactions = () => ['sky.db']
    dispatchEvent(new CustomEvent('still-update', { detail: { version: '9.9.9', download: async (progress: (event: object) => void) => progress({ event: 'Finished' }), install: async () => { window.order.push('install') } } }))
  })
  await page.locator('.update-bar').getByRole('button', { name: 'Restart to update' }).click()
  const ask = page.getByRole('dialog', { name: 'Restart to update to 9.9.9?' })
  await expect(ask).toContainText('sky.db')
  await expect(ask).toContainText('Restarting undoes its changes. To keep them, run COMMIT first.')
  expect(await page.evaluate(() => window.order.includes('install'))).toBe(false)
  await ask.getByRole('button', { name: 'Restart to update' }).click()
  await expect.poll(() => page.evaluate(() => window.order.includes('plugin:process|restart'))).toBe(true)
})

test('closing Still doesn’t ask when no transaction is open', async ({ page }) => {
  await openDatabase(page)
  await page.evaluate(() => { window.replies.db_open_transactions = () => []; window.emit('tauri://close-requested', null) })
  await expect.poll(() => page.evaluate(() => window.order.includes('plugin:window|destroy'))).toBe(true)
  await expect(page.getByRole('dialog')).toHaveCount(0)
})

test('a long notebook output shows its ends, all of it, or a tab of its own', async ({ page }) => {
  const text = Array.from({ length: 3000 }, (_, index) => 'line ' + (index + 1)).join('\n') + '\n'
  const book = JSON.stringify({ cells: [{ cell_type: 'code', execution_count: 1, id: 'c', metadata: {}, source: ['x'], outputs: [{ output_type: 'stream', name: 'stdout', text: [text] }] }], metadata: {}, nbformat: 4, nbformat_minor: 5 }, null, 1) + '\n'
  await start(page, {}, { 'b.py': 'bravo = 1\n', 'n.ipynb': book }, null)
  await expect(page.getByText('2,985 lines hidden')).toBeVisible()
  await expect(page.locator('.nb-out').first()).toHaveText(/line 1\n.*line 10$/s)
  await expect(page.locator('.nb-out').last()).toHaveText(/^line 2996\n.*line 3000$/s)
  await page.getByRole('button', { name: 'Show all' }).click()
  await expect(page.getByText('3,000 lines')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Show less' })).toBeFocused()
  await page.getByRole('button', { name: 'Open in a tab' }).click()
  await expect(tab(page, 'n output.txt')).toHaveClass(/is-active/)
  await expect(page.locator('.pane.is-current .cm-line').first()).toHaveText('line 1')
  // It isn't a file, so its menu has nothing about one.
  await tab(page, 'n output.txt').click({ button: 'right' })
  await expect(page.getByRole('menuitem', { name: 'Close others' })).toBeVisible()
  await expect(page.getByRole('menuitem', { name: /Copy|Rename|sidebar|Reveal/ })).toHaveCount(0)
  await page.keyboard.press('Escape')
  // Only to read, and the notebook is as it was.
  await page.locator('.pane.is-current .cm-content').click()
  await page.keyboard.type('zz')
  await expect(page.locator('.pane.is-current .cm-content')).not.toContainText('zz')
  expect(await page.evaluate(() => window.disk['n.ipynb'])).toBe(book)
})

test('recording memory starts from its own button, after the warning', async ({ page }) => {
  await start(page)
  await command(page, 'Profile memory of this file')
  await expect(page.getByText('Recording memory makes a program much slower, often 10 to 20 times')).toBeVisible()
  expect(await page.evaluate(() => window.calls.profile_start)).toBeUndefined()
  await page.evaluate(() => { window.replies.run_env_resolve = () => ({ state: 'none', token: 'ticket' }); window.hold('profile_start') })
  await page.getByRole('button', { name: 'Record memory' }).click()
  await held(page, 'profile_start')
})

async function openGit(page: Page) {
  await start(page)
  await page.evaluate(() => { const git = { everywhere: false }; window.replies.git_identity = () => ({ name: 'Sam Reed', email: 'sam@example.com', ...git }); window.replies.git_identity_everywhere = ({ everywhere }) => { git.everywhere = Boolean(everywhere) } })
  await page.keyboard.press('Control+,')
  await page.locator('.settings-nav button', { hasText: 'Git and GitHub' }).click()
}
const signedIn = (page: Page) => page.getByText('Signed in as samreed')

for (const [choice, keep] of [['Until I close Still', 'session'], ['In a plain text file', 'file']] as const) {
  test('signing in without a password store asks where to keep it: ' + choice, async ({ page }) => {
    await openGit(page)
    await page.evaluate(() => {
      window.replies.github_sign_in_asks = () => true
      window.replies.github_sign_in_token = ({ keep }) => { window.kept.push(keep); return { login: 'samreed', name: 'Sam Reed', email: 'sam@example.com' } }
    })
    await page.getByPlaceholder('github_pat_… or ghp_…').fill('not-a-real-token')
    await page.getByRole('button', { name: 'Sign in with token' }).click()
    const dialog = page.getByRole('dialog', { name: 'Where should Still keep your sign-in?' })
    // Escape closes only this question, and nothing is kept.
    await expect(dialog.getByRole('radio', { name: /Until I close Still/ })).toBeChecked()
    await page.keyboard.press('Escape')
    await expect(dialog).toHaveCount(0)
    expect(await page.evaluate(() => window.kept)).toEqual([])
    await page.getByPlaceholder('github_pat_… or ghp_…').fill('not-a-real-token')
    await page.getByRole('button', { name: 'Sign in with token' }).click()
    if (keep === 'file') await page.keyboard.press('ArrowDown')
    await expect(dialog.getByRole('radio', { name: choice })).toBeChecked()
    await dialog.getByRole('button', { name: 'Continue' }).click()
    await expect(signedIn(page)).toBeVisible()
    expect(await page.evaluate(() => window.kept)).toEqual([keep])
    expect(await page.evaluate(() => localStorage.getItem('still.githubAccount') !== null)).toBe(keep === 'file')
    // Which commits the name is for.
    const all = page.getByRole('radio', { name: 'All commits' })
    await expect(page.getByRole('radio', { name: 'Commits in Still' })).toBeChecked()
    await all.click()
    await expect(all).toBeChecked()
    await expect(page.getByText('Switching back puts your earlier Git settings back.')).toBeVisible()
  })
}
