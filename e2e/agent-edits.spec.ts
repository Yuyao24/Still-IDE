import { test, expect, type Page } from '@playwright/test'

// The assistant's approved edits against what the person types meanwhile, in the browser preview (files
// live in localStorage there) with a simulated OpenAI endpoint; nothing goes over the network. An edit
// never drops typed text, never saves the person's own unsaved changes, and is one Ctrl+Z to undo.

type Call = { name: 'edit_file' | 'write_file'; args: Record<string, string> }
const edit = (path: string, old_text: string, new_text: string): Call => ({ name: 'edit_file', args: { path, old_text, new_text } })
const sse = (event: object) => ({ status: 200, headers: { 'content-type': 'text/event-stream' }, body: 'data: ' + JSON.stringify(event) + '\n\ndata: {"type":"response.completed"}\n\n' })

const A = 'alpha = 1\nbeta = 2\ngamma = 3\n'
const files = { 'a.py': A, 'b.py': A, '.env': 'KEY=fake\nPORT=1\n' }

/** Opens the project with the assistant ready; each entry of `calls` is one tool call, in order. */
async function start(page: Page, calls: Call[], settings: object = {}) {
  const requests: string[] = []
  await page.addInitScript(([files, settings]) => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off', aiProvider: 'openai', ...settings as object }))
    localStorage.setItem('still.preview.files', JSON.stringify(files))
    sessionStorage.setItem('still.openai-key', 'sk-FAKE-not-real')
  }, [files, settings] as const)
  await page.route('https://api.openai.com/**', async route => {
    const call = calls[requests.length]
    requests.push(route.request().postData() ?? '')
    await route.fulfill(sse(call ? { type: 'response.output_item.done', item: { type: 'function_call', call_id: 'c' + requests.length, name: call.name, arguments: JSON.stringify(call.args) } } : { type: 'response.output_text.delta', delta: 'Done.' }))
  })
  await page.goto('/')
  await page.getByText('Orbit Lab').first().click()
  await expect(page.locator('.tab').first()).toBeVisible()
  await page.keyboard.press('Control+Shift+A')
  await page.locator('.chat-modes button', { hasText: 'Agent' }).click()
  return requests
}

async function open(page: Page, path: string) {
  await page.keyboard.press('Control+p')
  await page.keyboard.type(path)
  await page.keyboard.press('Enter')
  await expect(tab(page, path)).toHaveClass(/is-active/)
  await expect(content(page)).toBeVisible()
}
const tab = (page: Page, path: string) => page.locator('.tab').filter({ hasText: path })
const content = (page: Page) => page.locator('.pane.is-current .cm-content')
const shown = async (page: Page, pane = '.pane.is-current') => (await page.locator(pane + ' .cm-line').allInnerTexts()).map(line => line.replace(/[\n\u200b]/g, '')).join('\n')
const expectText = (page: Page, text: string, pane?: string) => expect.poll(() => shown(page, pane)).toBe(text)
const disk = (page: Page, path: string) => page.evaluate(path => JSON.parse(localStorage.getItem('still.preview.files')!)[path] as string | undefined, path)
const dirty = (page: Page, path: string) => expect(tab(page, path).locator('.tab-close.dirty'))
async function typeAtEnd(page: Page, text: string) {
  await content(page).click()
  await page.keyboard.press('Control+End')
  await page.keyboard.type(text)
}
async function ask(page: Page) {
  const box = page.locator('.chat textarea')
  await box.fill('Please')
  await box.press('Enter')
}
async function askForCard(page: Page) {
  await ask(page)
  await expect(page.getByRole('button', { name: 'Apply' })).toBeVisible()
}
async function apply(page: Page) {
  await page.getByRole('button', { name: 'Apply' }).click()
  await expect(page.locator('.chat-text').last()).toHaveText('Done.')
}

test('text typed while the card waits is kept, unsaved, and Ctrl+Z undoes only the assistant’s edit', async ({ page }) => {
  const requests = await start(page, [edit('a.py', 'alpha = 1', 'alpha = 100')])
  await open(page, 'a.py')
  await askForCard(page)
  await typeAtEnd(page, 'typed')
  await apply(page)
  await expectText(page, 'alpha = 100\nbeta = 2\ngamma = 3\ntyped')
  expect(await disk(page, 'a.py')).toBe('alpha = 100\nbeta = 2\ngamma = 3\n')
  await dirty(page, 'a.py').toHaveCount(1)
  expect(requests[1]).toContain('Saved a.py.')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, A + 'typed')
  await page.keyboard.press('Control+z')
  await expectText(page, A)
  await page.keyboard.press('Control+y')
  await page.keyboard.press('Control+y')
  await expectText(page, 'alpha = 100\nbeta = 2\ngamma = 3\ntyped')
})

test('unsaved edits made before asking are not saved along with the assistant’s edit', async ({ page }) => {
  await start(page, [edit('a.py', 'alpha = 1', 'alpha = 100')])
  await open(page, 'a.py')
  await typeAtEnd(page, 'mine')
  await askForCard(page)
  await expect(page.locator('.chat-diff')).not.toContainText('mine')
  await apply(page)
  await expectText(page, 'alpha = 100\nbeta = 2\ngamma = 3\nmine')
  expect(await disk(page, 'a.py')).toBe('alpha = 100\nbeta = 2\ngamma = 3\n')
  await dirty(page, 'a.py').toHaveCount(1)
})

test('with nothing unsaved the tab stays saved, and Ctrl+Z still undoes the edit', async ({ page }) => {
  await start(page, [edit('a.py', 'beta = 2', 'beta = 200')])
  await open(page, 'a.py')
  await askForCard(page)
  await apply(page)
  await expectText(page, 'alpha = 1\nbeta = 200\ngamma = 3\n')
  await dirty(page, 'a.py').toHaveCount(0)
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, A)
  await dirty(page, 'a.py').toHaveCount(1)
})

test('typing on the same lines refuses the edit and changes nothing', async ({ page }) => {
  const requests = await start(page, [edit('a.py', 'gamma = 3', 'gamma = 300')])
  await open(page, 'a.py')
  await askForCard(page)
  await content(page).click()
  await page.keyboard.press('Control+End')
  await page.keyboard.press('ArrowUp')
  await page.keyboard.press('End')
  await page.keyboard.type('456')
  await apply(page)
  await expectText(page, 'alpha = 1\nbeta = 2\ngamma = 3456\n')
  expect(await disk(page, 'a.py')).toBe(A)
  await expect(page.locator('.chat-tool.state-failed')).toHaveCount(1)
  expect(requests[1]).toContain('Read the file again')
  expect(requests[1]).not.toContain('Saved a.py.')
})

test('an edit that builds on unsaved lines lands in the editor and is not saved', async ({ page }) => {
  const requests = await start(page, [edit('a.py', 'mine = 4', 'mine = 400')])
  await open(page, 'a.py')
  await typeAtEnd(page, 'mine = 4')
  await askForCard(page)
  await apply(page)
  await expectText(page, A + 'mine = 400')
  expect(await disk(page, 'a.py')).toBe(A)
  await dirty(page, 'a.py').toHaveCount(1)
  await expect(page.locator('.toast')).toContainText('a.py')
  expect(requests[1]).toContain('not saved')
  expect(requests[1]).not.toContain('Saved a.py.')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, A + 'mine = 4')
})

test('an edit to a tab in the background keeps its typing and its undo history', async ({ page }) => {
  await start(page, [edit('a.py', 'alpha = 1', 'alpha = 100')])
  await open(page, 'a.py')
  await typeAtEnd(page, 'typed')
  await open(page, 'b.py')
  await askForCard(page)
  await apply(page)
  await expectText(page, A)
  await tab(page, 'a.py').locator('.tab-select').click()
  await expectText(page, 'alpha = 100\nbeta = 2\ngamma = 3\ntyped')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, A + 'typed')
  await page.keyboard.press('Control+z')
  await expectText(page, A)
})

test('edits to an open tab never looked at yet can be undone one by one', async ({ page }) => {
  await start(page, [edit('src/Main.java', 'class Main', 'class Main /* one */'), edit('src/Main.java', '/* one */', '/* one */ /* two */')])
  await expect(tab(page, 'Main.java')).toHaveCount(1)
  await askForCard(page)
  await page.getByRole('button', { name: 'Apply' }).click()
  await expect(page.locator('.chat-tool.state-done')).toHaveCount(1)
  await apply(page)
  await tab(page, 'Main.java').locator('.tab-select').click()
  await expect(content(page)).toContainText('/* one */ /* two */')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expect(content(page)).not.toContainText('/* two */')
  await expect(content(page)).toContainText('/* one */')
  await page.keyboard.press('Control+z')
  await expect(content(page)).not.toContainText('/* one */')
  await expect(content(page)).toContainText('class Main')
})

test('two panes on the same file both show the edit, and one undo takes it back in both', async ({ page }) => {
  await start(page, [edit('a.py', 'alpha = 1', 'alpha = 100')])
  await open(page, 'a.py')
  await content(page).click()
  await page.keyboard.press('Control+\\')
  await expect(page.locator('.pane')).toHaveCount(2)
  await askForCard(page)
  await typeAtEnd(page, 'typed')
  await apply(page)
  for (const pane of ['.pane:not(.is-current)', '.pane.is-current']) await expectText(page, 'alpha = 100\nbeta = 2\ngamma = 3\ntyped', pane)
  await content(page).click()
  await page.keyboard.press('Control+z')
  for (const pane of ['.pane:not(.is-current)', '.pane.is-current']) await expectText(page, A + 'typed', pane)
  await page.keyboard.press('Control+z')
  for (const pane of ['.pane:not(.is-current)', '.pane.is-current']) await expectText(page, A, pane)
})

test('edits applied without asking keep unsaved text too', async ({ page }) => {
  await start(page, [edit('a.py', 'alpha = 1', 'alpha = 100'), edit('a.py', 'beta = 2', 'beta = 200')], { aiAutoApprove: true })
  await open(page, 'a.py')
  await typeAtEnd(page, 'typed')
  await ask(page)
  await expect(page.locator('.chat-text').last()).toHaveText('Done.')
  await expectText(page, 'alpha = 100\nbeta = 200\ngamma = 3\ntyped')
  expect(await disk(page, 'a.py')).toBe('alpha = 100\nbeta = 200\ngamma = 3\n')
})

test('auto save and an approved edit end up with both changes', async ({ page }) => {
  await start(page, [edit('a.py', 'alpha = 1', 'alpha = 100')], { autoSave: 'delay' })
  await open(page, 'a.py')
  await askForCard(page)
  await typeAtEnd(page, 'typed')
  await expect.poll(() => disk(page, 'a.py')).toContain('typed')
  await apply(page)
  const both = 'alpha = 100\nbeta = 2\ngamma = 3\ntyped'
  await expect.poll(async () => (await disk(page, 'a.py'))!.trimEnd()).toBe(both)
  await expect.poll(async () => (await shown(page)).trimEnd()).toBe(both)
})

test('a protected file keeps typed text, is undoable, and the assistant learns only that it was saved', async ({ page }) => {
  const requests = await start(page, [edit('.env', 'PORT=1', 'PORT=8080')])
  await open(page, '.env')
  await askForCard(page)
  await typeAtEnd(page, 'MINE=1')
  await apply(page)
  await expectText(page, 'KEY=fake\nPORT=8080\nMINE=1')
  expect(await disk(page, '.env')).toBe('KEY=fake\nPORT=8080\n')
  await dirty(page, '.env').toHaveCount(1)
  expect(requests[1]).toContain('Saved .env.')
  expect(requests[1]).not.toContain('KEY=fake')
  await content(page).click()
  await page.keyboard.press('Control+z')
  await expectText(page, 'KEY=fake\nPORT=1\nMINE=1')
})

test('typing on the same lines of a protected file refuses the edit without telling the assistant why', async ({ page }) => {
  const requests = await start(page, [edit('.env', 'PORT=1', 'PORT=8080')])
  await open(page, '.env')
  await askForCard(page)
  await content(page).click()
  await page.keyboard.press('Control+Home')
  await page.keyboard.press('ArrowDown')
  await page.keyboard.press('End')
  await page.keyboard.type('234')
  await apply(page)
  await expectText(page, 'KEY=fake\nPORT=1234\n')
  expect(await disk(page, '.env')).toBe('KEY=fake\nPORT=1\n')
  const messages = JSON.parse(requests[1]).input as { output?: string }[]
  expect(messages.at(-1)!.output).toBe('DECLINED: The change was not applied.')
})

test('a file changed by discarding a tab’s unsaved text is not overwritten', async ({ page }) => {
  await start(page, [edit('a.py', 'alpha = 1', 'alpha = 100')])
  await open(page, 'a.py')
  await typeAtEnd(page, 'mine')
  await askForCard(page)
  await tab(page, 'a.py').locator('.tab-close').click()
  await page.getByRole('button', { name: 'Discard changes' }).click()
  await expect(tab(page, 'a.py')).toHaveCount(0)
  await apply(page)
  expect(await disk(page, 'a.py')).toBe(A)
  await expect(page.locator('.chat-tool.state-failed')).toHaveCount(1)
})

test('new files, and files that aren’t open, are written as before', async ({ page }) => {
  await start(page, [{ name: 'write_file', args: { path: 'new.py', contents: 'new = 1\r\n' } }, edit('b.py', 'alpha = 1', 'alpha = 100')])
  await askForCard(page)
  await page.getByRole('button', { name: 'Apply' }).click()
  await expect(page.locator('.chat-tool.state-done')).toHaveCount(1)
  await apply(page)
  expect(await disk(page, 'new.py')).toBe('new = 1\n')
  expect(await disk(page, 'b.py')).toBe('alpha = 100\nbeta = 2\ngamma = 3\n')
})
