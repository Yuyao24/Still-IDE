import { test, expect, type Page } from '@playwright/test'
import { start as desktop } from './desktop'

// How the assistant shows its replies, in the browser preview with a simulated OpenAI endpoint that
// streams for real (nothing goes over the network): long replies, replies that end early, keys saved
// meanwhile, where the keyboard focus goes, and what a screen reader is told.

declare global { interface Window { reply: (pieces: string[], options?: { every?: number; end?: 'done' | 'closes' | 'waits' }) => void; tool: (name: string, args: object) => void; longTasks: number[]; chatRequests: number } }

async function start(page: Page, key = true) {
  await page.addInitScript(key => {
    localStorage.setItem('still.settings', JSON.stringify({ settingsVersion: 4, introSeen: true, autoSave: 'off', aiProvider: 'openai' }))
    localStorage.setItem('still.preview.files', JSON.stringify({ 'a.py': 'alpha = 1\n' }))
    if (key) sessionStorage.setItem('still.openai-key', 'sk-FAKE-not-real')
    window.longTasks = []
    new PerformanceObserver(list => { for (const entry of list.getEntries()) window.longTasks.push(entry.duration) }).observe({ entryTypes: ['longtask'] })
    window.chatRequests = 0
    const answers: { data: object[]; every: number; end: string }[] = []
    window.reply = (pieces, { every = 0, end = 'done' } = {}) => { answers.push({ data: pieces.map(delta => ({ type: 'response.output_text.delta', delta })), every, end }) }
    window.tool = (name, args) => { answers.push({ data: [{ type: 'response.output_item.done', item: { type: 'function_call', call_id: 'c' + Math.random(), name, arguments: JSON.stringify(args) } }], every: 0, end: 'done' }) }
    const real = window.fetch.bind(window)
    window.fetch = async (input, init) => {
      if (!String(input).startsWith('https://api.openai.com/')) return real(input, init)
      if (String(input).endsWith('/models')) return Response.json({ data: [] })
      window.chatRequests++
      const answer = answers.shift() ?? { data: [{ type: 'response.output_text.delta', delta: 'Done.' }], every: 0, end: 'done' }
      const encoder = new TextEncoder()
      const body = new ReadableStream({
        async start(controller) {
          init?.signal?.addEventListener('abort', () => { try { controller.error(new DOMException('Aborted', 'AbortError')) } catch { /* ended */ } })
          try {
            for (const event of answer.data) {
              controller.enqueue(encoder.encode('data: ' + JSON.stringify(event) + '\n\n'))
              if (answer.every) await new Promise(resolve => setTimeout(resolve, answer.every))
            }
            if (answer.end === 'waits') return
            if (answer.end === 'done') controller.enqueue(encoder.encode('data: {"type":"response.completed"}\n\n'))
            controller.close()
          } catch { /* aborted */ }
        },
      })
      return new Response(body, { status: 200, headers: { 'content-type': 'text/event-stream' } })
    }
  }, key)
  await page.goto('/')
  await page.getByText('Orbit Lab').first().click()
  await expect(page.locator('.tab').first()).toBeVisible()
  await page.keyboard.press('Control+Shift+A')
  await expect(box(page)).toBeVisible()
}
const box = (page: Page) => page.locator('.chat textarea')
const spoken = (page: Page) => page.locator('.chat [role="status"]')
async function ask(page: Page, text = 'Please') {
  await box(page).fill(text)
  await box(page).press('Enter')
}

test('a long reply is drawn piece by piece, leaving finished parts alone and the app responsive', async ({ page }) => {
  await start(page)
  await page.evaluate(() => {
    const section = (n: number) => `## Part ${n}\n\nSome **bold** words, \`code\` and a [link](https://example.com) in part ${n}, long enough to be like a real answer.\n\n- one\n- two\n\n\`\`\`python\ndef part_${n}(value):\n    return value + ${n}\n\`\`\`\n\n`
    const text = Array.from({ length: 330 }, (_, n) => section(n)).join('')
    window.reply(text.match(/[\s\S]{1,60}/g)!, { every: 1 })
    window.longTasks = []
  })
  await ask(page)
  await expect(page.locator('.chat-text h2').nth(3)).toBeVisible()
  await page.evaluate(() => { document.querySelector('.chat-text h2')!.setAttribute('data-seen', '') })
  await expect(page.locator('.chat-text h2').last()).toHaveText('Part 329', { timeout: 40_000 })
  await expect(page.getByRole('button', { name: 'Send' })).toBeVisible()
  await expect(page.locator('.chat-text h2')).toHaveCount(330)
  await expect(page.locator('.chat-text pre')).toHaveCount(330)
  await expect(page.locator('.chat-text h2[data-seen]')).toHaveText('Part 0')
  const tasks = await page.evaluate(() => window.longTasks)
  const total = Math.round(tasks.reduce((sum, task) => sum + task, 0))
  test.info().annotations.push({ type: 'long tasks', description: `${total} ms, longest ${Math.round(Math.max(0, ...tasks))} ms` })
  console.log('long tasks', total, 'ms, longest', Math.round(Math.max(0, ...tasks)), 'ms')
  // Redrawing the whole reply each time took about 28 s of long tasks.
  expect(total).toBeLessThan(8000)
})

test('a reply that is cut off says so', async ({ page }) => {
  await start(page)
  await page.evaluate(() => window.reply(['The answer ', 'is'], { end: 'closes' }))
  await ask(page)
  await expect(page.locator('.chat-text')).toHaveText('The answer is')
  await expect(page.locator('.chat').getByRole('alert')).toContainText('This reply is incomplete: the connection to OpenAI dropped')
  await ask(page, 'continue')
  await expect(page.locator('.chat-text').last()).toHaveText('Done.')
  await expect(page.locator('.chat').getByRole('alert')).toHaveCount(1)
})

test('the step limit is said', async ({ page }) => {
  await start(page)
  await page.evaluate(() => { for (let n = 0; n < 20; n++) window.tool('list_files', {}) })
  await ask(page)
  await expect(page.locator('.chat').getByRole('alert')).toContainText('limit of 16 steps')
  expect(await page.evaluate(() => window.chatRequests)).toBe(16)
})

test('a key saved or removed in Settings counts at once', async ({ page }) => {
  await start(page, false)
  await page.getByRole('button', { name: 'Add API key' }).click()
  const key = page.locator('.settings-scroll input[type="password"]').first()
  await key.fill('sk-FAKE-not-real')
  await key.press('Enter')
  await expect(page.getByText('Saved in the system keychain.')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(page.getByRole('button', { name: 'Add API key' })).toHaveCount(0)
  await ask(page)
  await expect(page.locator('.chat-text')).toHaveText('Done.')
  await page.getByRole('button', { name: 'New chat' }).click()
  await expect(box(page)).toBeFocused()
  await page.locator('.chat-model').click()
  await page.getByRole('button', { name: 'Remove key' }).click()
  await expect(page.getByText('Key removed.')).toBeVisible()
  await page.keyboard.press('Escape')
  await expect(page.locator('.chat').getByRole('button', { name: 'Add API key' })).toBeVisible()
})

test('Stop keeps the focus in the chat', async ({ page }) => {
  await start(page)
  await page.evaluate(() => window.reply(['Working on'], { end: 'waits' }))
  await ask(page)
  await expect(page.locator('.chat-text')).toHaveText('Working on')
  await page.getByRole('button', { name: 'Stop' }).focus()
  await page.keyboard.press('Enter')
  await expect(page.locator('.chat').getByRole('alert')).toHaveText('Stopped.')
  await expect(box(page)).toBeFocused()
})

test('Stop ends a running command, and nothing the assistant still wanted happens', async ({ page }) => {
  // Edits are applied without asking, so only Stop keeps this one from happening.
  await desktop(page, { aiAutoApprove: true })
  await page.evaluate(() => { window.wanted = [{ name: 'run_command', args: { command: 'sleep 60' } }, ...window.wanted] })
  await page.keyboard.press('Control+Shift+A')
  await page.evaluate(() => window.hold('ai_run_command'))
  await ask(page)
  await page.locator('.chat-approval').getByRole('button', { name: 'Run' }).click()
  await expect.poll(() => page.evaluate(() => window.held('ai_run_command'))).toBe(true)
  await page.getByRole('button', { name: 'Stop' }).click()
  // At once, though the command itself hasn't answered yet.
  await expect(page.locator('.chat').getByRole('alert')).toHaveText('Stopped.')
  await expect(page.locator('.chat-tool').first()).toContainText('stopped')
  await expect.poll(() => page.evaluate(() => window.calls.ai_stop_command)).toBe(1)
  await expect(page.locator('.chat-approval')).toHaveCount(0)
  expect(await page.evaluate(() => window.disk['a.py'])).toBe('alpha = 1\n')
})

test('focus on Stop or an approval moves to the message box when they go away', async ({ page }) => {
  await start(page)
  await page.evaluate(() => { window.tool('run_command', { command: 'ls' }); window.reply(['a ', 'b ', 'c'], { every: 400 }) })
  await ask(page)
  const run = page.locator('.chat-approval').getByRole('button', { name: 'Run' })
  await expect(run).toBeFocused()
  await expect(spoken(page)).toHaveText('Run this command? ls')
  await page.keyboard.press('Enter')
  await expect(box(page)).toBeFocused()
  await page.getByRole('button', { name: 'Stop' }).focus()
  await expect(page.getByRole('button', { name: 'Send' })).toBeVisible()
  await expect(box(page)).toBeFocused()
})

test('a screen reader is told a reply once, when it is finished', async ({ page }) => {
  await start(page)
  await page.evaluate(() => window.reply(['One ', 'two ', 'three.'], { every: 300 }))
  await ask(page)
  await expect(page.locator('.chat-text')).toContainText('One')
  await expect(spoken(page)).toHaveText('')
  await expect(page.locator('.chat-list')).not.toHaveAttribute('aria-live')
  await expect(spoken(page)).toHaveText('One two three.')
})
