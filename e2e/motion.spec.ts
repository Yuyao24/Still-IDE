import { expect, test, type Locator, type Page } from '@playwright/test'
import { content, held, start, tab } from './desktop'

// What moves after a click, and what must not: nothing after a key press, nothing with “Reduce motion”, and
// nothing left behind.

declare global { interface Window { played: string[] } }

const files = { 'c.py': 'charlie = 1\n', 'b.py': 'bravo = 1\n', 'a.py': 'alpha = 1\n' }
/** Notes what each movement played on. */
const watch = (page: Page) => page.addInitScript(() => {
  window.played = []
  const animate = Element.prototype.animate
  Element.prototype.animate = function (...args) { window.played.push(String(this.getAttribute('class') ?? this.tagName)); return animate.apply(this, args) }
})
const played = (page: Page, what: RegExp) => page.evaluate(what => window.played.filter(item => new RegExp(what).test(item)).length, what.source)
const forget = (page: Page) => page.evaluate(() => { window.played = [] })
const ghosts = (page: Page) => page.locator('.is-ghost')
const names = (page: Page) => page.locator('.tab:not(.is-ghost)').evaluateAll(tabs => tabs.map(tab => tab.querySelector('[role=tab]')!.textContent!.trim()))
const middle = async (target: Locator) => { const box = (await target.boundingBox())!; return { x: box.x + box.width / 2, y: box.y + box.height / 2 } }
const menu = (page: Page) => page.locator('.menu:not(.is-exiting)')

test('a menu grows from where it was asked for, but is simply there for the keyboard', async ({ page }) => {
  await start(page, {}, files)
  const at = await middle(tab(page, 'b.py'))
  await page.mouse.click(at.x, at.y, { button: 'right' })
  await expect(menu(page)).toHaveCSS('animation-name', /^menu-in\b/)
  const [origin, box] = await menu(page).evaluate((node: HTMLElement) => [node.style.transformOrigin, [node.offsetLeft, node.offsetTop]] as const)
  const grows = origin.split(' ').map((value, index) => parseFloat(value) + box[index])
  expect(Math.hypot(grows[0] - at.x, grows[1] - at.y)).toBeLessThan(2)
  await page.keyboard.press('Escape')
  await expect(menu(page)).toHaveCount(0)
  // In the bottom right corner it stays inside the window, although it starts smaller.
  const size = page.viewportSize()!
  await page.mouse.click(size.width - 30, size.height - 60, { button: 'right' })
  if (await menu(page).count()) {
    const edge = await menu(page).evaluate((node: HTMLElement) => [node.offsetLeft + node.offsetWidth, node.offsetTop + node.offsetHeight])
    expect(edge[0]).toBeLessThanOrEqual(size.width - 5)
    expect(edge[1]).toBeLessThanOrEqual(size.height - 5)
    await page.keyboard.press('Escape')
  }
  await tab(page, 'a.py').locator('[role=tab]').focus()
  await page.keyboard.press('Shift+F10')
  await expect(menu(page)).toBeVisible()
  await expect(menu(page)).toHaveCSS('animation-name', 'none')
})

test('a closed tab fades and the others glide over; a shortcut closes it at once', async ({ page }) => {
  await watch(page)
  await start(page, {}, files)
  await forget(page)
  await tab(page, 'c.py').locator('.tab-close').click()
  await expect.poll(() => played(page, /^tab.*is-ghost/)).toBe(1)
  await expect.poll(() => names(page)).toEqual(['b.py', 'a.py'])
  expect(await played(page, /^tab(?!.*is-ghost)/)).toBe(2)
  await expect(ghosts(page)).toHaveCount(0)
  // The last one of the row, the one that made the row too long for a moment.
  await tab(page, 'a.py').locator('.tab-close').click()
  await expect.poll(() => names(page)).toEqual(['b.py'])
  await expect(ghosts(page)).toHaveCount(0)
  await expect(page.getByRole('alert').filter({ hasText: 'ran into a problem' })).toHaveCount(0)
  await content(page).click()
  await page.keyboard.type('x')
  await page.keyboard.press('Control+z')
  await forget(page)
  await page.keyboard.press('Control+w')
  await expect(page.locator('.tab')).toHaveCount(0)
  expect(await played(page, /^tab/)).toBe(0)
})

test('a dragged tab follows the pointer, the others make room, and it lands where it was', async ({ page }) => {
  await start(page, {}, files)
  const from = await middle(tab(page, 'c.py')), to = await middle(tab(page, 'a.py'))
  await page.mouse.move(from.x, from.y)
  await page.mouse.down()
  await page.mouse.move(from.x + 10, from.y, { steps: 2 })
  await page.mouse.move(to.x + 6, to.y, { steps: 6 })
  await expect(tab(page, 'c.py')).toHaveAttribute('data-lifted', '')
  await expect(page.locator('.drop-caret')).toHaveCount(0)
  await expect.poll(async () => (await tab(page, 'b.py').boundingBox())!.x < from.x).toBe(true)
  // Escape: all back.
  await page.keyboard.press('Escape')
  await page.mouse.up()
  await expect.poll(async () => Math.round((await middle(tab(page, 'c.py'))).x)).toBe(Math.round(from.x))
  expect(await names(page)).toEqual(['c.py', 'b.py', 'a.py'])
  await page.mouse.move(from.x, from.y)
  await page.mouse.down()
  await page.mouse.move(from.x + 10, from.y, { steps: 2 })
  await page.mouse.move(to.x + 6, to.y, { steps: 6 })
  await page.mouse.up()
  await expect.poll(() => names(page)).toEqual(['b.py', 'a.py', 'c.py'])
  await expect(page.locator('[data-lifted]')).toHaveCount(0)
  await expect.poll(() => page.locator('.tab').evaluateAll(tabs => tabs.map(tab => (tab as HTMLElement).style.transform + getComputedStyle(tab).transform))).toEqual(['none', 'none', 'none'])
})

test('with Reduce motion nothing plays, and a line shows where a tab lands', async ({ page }) => {
  await watch(page)
  await page.emulateMedia({ reducedMotion: 'reduce' })
  await start(page, {}, files)
  await forget(page)
  const from = await middle(tab(page, 'c.py')), to = await middle(tab(page, 'a.py'))
  await page.mouse.move(from.x, from.y)
  await page.mouse.down()
  await page.mouse.move(to.x + 6, to.y, { steps: 6 })
  await expect(page.locator('.drop-caret')).toBeVisible()
  await expect(page.locator('[data-lifted]')).toHaveCount(0)
  await page.mouse.up()
  await expect.poll(() => names(page)).toEqual(['b.py', 'a.py', 'c.py'])
  await tab(page, 'b.py').locator('.tab-close').click()
  await expect(page.locator('.tab')).toHaveCount(2)
  expect(await played(page, /tab|roll|ghost/)).toBe(0)
})

test('a folder unfolds when clicked, not from the keyboard', async ({ page }) => {
  await watch(page)
  await start(page, {}, files)
  const project = page.locator('.project-row'), rows = page.locator('[role=tree] [role=group]:not(.is-ghost) .tree-row')
  await expect(rows).toHaveCount(3)
  await forget(page)
  await project.click()
  await expect(rows).toHaveCount(0)
  expect(await played(page, /is-ghost/)).toBe(1)
  await expect(ghosts(page)).toHaveCount(0)
  await project.click()
  await expect(rows).toHaveCount(3)
  await expect.poll(() => page.evaluate(() => window.played.length)).toBeGreaterThan(4)
  // Clicked twice quickly: the state counts, not what is still moving.
  await project.dblclick()
  await expect(rows).toHaveCount(3)
  await expect(ghosts(page)).toHaveCount(0)
  await project.focus()
  await page.keyboard.press('ArrowLeft')
  await forget(page)
  await page.keyboard.press('ArrowRight')
  await expect(rows).toHaveCount(3)
  expect(await page.evaluate(() => window.played.length)).toBe(0)
})

test('refreshing the files dims the list when they come in, not on the press', async ({ page }) => {
  await watch(page)
  await start(page, {}, files)
  const refresh = page.getByRole('button', { name: 'Refresh files' }), rows = page.locator('.tree-row')
  await expect(rows).toHaveCount(3)
  const dims = () => page.evaluate(() => document.querySelector('[role=tree]')!.getAnimations().length)
  await page.evaluate(() => { window.hold('list_directory'); window.disk['new.py'] = '' })
  await refresh.click()
  await held(page, 'list_directory')
  await page.waitForTimeout(700)
  // Still reading: the arrows turn, the list is as it was.
  expect(await dims()).toBe(0)
  await expect(refresh).toHaveAttribute('aria-busy', 'true')
  await expect(rows).toHaveCount(3)
  await page.evaluate(() => window.release('list_directory'))
  await expect.poll(dims).toBe(1)
  await expect(rows).toHaveCount(4)
  await expect(refresh.locator('.tick')).toBeVisible()
  await expect(refresh.locator('.tick')).toHaveCount(0)
  // One that fails has no tick and no dim, and the button works again.
  await page.evaluate(() => window.fail('list_directory', 'Access is denied. (os error 5)'))
  await refresh.click()
  await expect(page.locator('.toast')).toBeVisible()
  await page.waitForTimeout(800)
  await expect(refresh.locator('.tick')).toHaveCount(0)
  await page.evaluate(() => window.fail('list_directory', null))
  // From the keyboard the new files are there at once.
  await page.evaluate(() => { window.disk['newer.py'] = '' })
  await refresh.focus()
  await page.keyboard.press('Enter')
  await expect(rows).toHaveCount(5)
  await expect(refresh.locator('.tick')).toBeVisible()
})

test('one hint glides from icon to icon and goes when pressed', async ({ page }) => {
  await start(page, {}, files)
  const icons = page.locator('.side-tabs [data-tip]'), hint = page.locator('.hint')
  await icons.nth(0).hover()
  await expect(hint).toHaveClass(/is-shown/)
  const first = await hint.innerText()
  await icons.nth(1).hover()
  await expect(hint).toHaveClass(/is-gliding/)
  await expect(hint).not.toHaveText(first)
  await icons.nth(1).click()
  await expect(hint).not.toHaveClass(/is-shown/)
})

test('staged files move to their list and a commit ends with a tick', async ({ page }) => {
  await watch(page)
  await page.addInitScript(() => {
    const changes = [{ path: 'a.py', index: ' ', worktree: 'M' }, { path: 'b.py', index: ' ', worktree: 'M' }]
    let now = changes
    window.replies = {
      git_status: () => ({ branch: 'main', changes: now }),
      git_stage: ({ path }) => { now = now.map(item => item.path === path ? { path, index: 'M', worktree: ' ' } : item) },
      git_action: ({ id, action }) => { window.job = id; if (action === 'commit') now = now.filter(item => item.index === ' ') },
    }
  })
  await start(page, {}, files)
  await page.getByRole('tab', { name: /^Git\b/ }).click()
  const row = page.locator('.git-panel .panel-row:not(.is-ghost)').filter({ hasText: 'a.py' })
  await expect(row).toBeVisible()
  await forget(page)
  await row.hover()
  await row.getByRole('button', { name: /^Stage/ }).click()
  await expect.poll(() => played(page, /^panel-row/)).toBeGreaterThan(0)
  await expect(page.locator('.commit-btn')).toContainText('Commit 1 file')
  await expect(ghosts(page)).toHaveCount(0)
  await page.getByLabel('Commit message').fill('One')
  await page.locator('.commit-btn').click()
  await expect.poll(() => page.evaluate(() => window.job)).not.toBe('')
  await page.evaluate(() => { window.emit('job-output', { id: window.job, kind: 'exit', text: '', code: 0, diagnostics: [] }) })
  await expect(page.locator('.commit-btn')).toHaveText('Committed')
  await expect(page.locator('.commit-btn')).toHaveText('Commit')
})

test('Run says that it runs, and that it is done only when it went well', async ({ page }) => {
  await page.addInitScript(() => { window.replies = { run_file: ({ id }) => { window.job = id }, run_env_index_open: () => ({ state: 'ready' }), run_env_resolve: () => ({ state: 'none', token: 't' }), detect_runtimes: () => ({ python: 'Python 3.13', pythonVenv: false, java: null, shell: 'Shell' }) } })
  await start(page, {}, files)
  const button = page.locator('.run')
  const run = async (code: number) => {
    await page.evaluate(() => { window.job = '' })
    await button.click()
    await expect(button).toHaveText('Running')
    await expect.poll(() => page.evaluate(() => window.job)).not.toBe('')
    await page.evaluate(code => { window.emit('job-output', { id: window.job, kind: 'exit', text: '', code, diagnostics: [] }) }, code)
  }
  await run(0)
  await expect(button).toHaveText('Done')
  await expect(button).toHaveText('Run')
  await expect(button).toHaveAccessibleName('Run')
  await run(1)
  await expect(button).toHaveText('Run')
  await expect(button).not.toHaveClass(/is-done/)
})

test('restarting the kernel really starts it again, and says so', async ({ page }) => {
  await page.addInitScript(() => { window.replies = { notebook_start: () => 'Python 3.13', detect_runtimes: () => ({ python: 'Python 3.13', pythonVenv: false, java: null, shell: 'Shell' }) } })
  const book = JSON.stringify({ cells: [{ cell_type: 'code', id: 'a', metadata: {}, source: ['one = 1'], execution_count: null, outputs: [] }], metadata: {}, nbformat: 4, nbformat_minor: 5 })
  await start(page, {}, { 'n.ipynb': book }, null)
  const status = page.locator('.nb-status'), button = page.getByRole('button', { name: 'Restart the kernel (clears variables)' })
  const starts = () => page.evaluate(() => window.calls.notebook_start ?? 0)
  await button.click()
  await expect(status).toHaveText('Restarted, variables cleared')
  await expect(status).toHaveText('Idle · Python 3.13')
  expect(await starts()).toBe(1)
  // From idle, where it used to stay stopped.
  await page.evaluate(() => window.hold('notebook_start'))
  await button.click()
  await expect(status).toHaveText('Restarting…')
  await expect(button).toBeDisabled()
  await page.evaluate(() => window.release('notebook_start'))
  await expect(status).toHaveText('Restarted, variables cleared')
  await expect(button.locator('.tick')).toBeVisible()
  await expect(status).toHaveText('Idle · Python 3.13')
  expect(await starts()).toBe(2)
  // A restart that fails has no tick.
  await page.evaluate(() => window.fail('notebook_start', 'python was not found'))
  await button.click()
  await expect(status).toContainText('not found')
  await expect(button.locator('.tick')).toHaveCount(0)
})
