// Checks the assistant's protections for files that may hold secrets, against simulated providers:
// Claude (through the real Anthropic SDK), an OpenAI-compatible provider, and Ollama. Nothing goes over
// the network, and no test value is ever printed. Run: npm run test:agent
//
// The Rust side (what is sensitive, single-use approved operations, safe file access) has its own tests
// in src-tauri; here a small stand-in host plays Rust's part, and the checks are about what reaches the
// model: approvals, what each request carries, and what the stored history keeps.
import { build } from 'esbuild'
import { fileURLToPath } from 'node:url'
import { transport } from './provider-transport-mock.mjs'

const root = fileURLToPath(new URL('..', import.meta.url))
const stubs = {
  name: 'stubs',
  setup(builder) {
    builder.onResolve({ filter: /^@tauri-apps\/api\/core$/ }, () => ({ path: 'core', namespace: 'stub' }))
    builder.onResolve({ filter: /^@tauri-apps\/plugin-http$/ }, () => ({ path: 'http', namespace: 'stub' }))
    builder.onResolve({ filter: /^\.\/bridge$/ }, () => ({ path: 'bridge', namespace: 'stub' }))
    builder.onLoad({ filter: /.*/, namespace: 'stub' }, args => ({
      contents: {
        // Provider requests go through a stand-in for Rust's transport (Step 9), which adds the key.
        core: 'export const invoke = (...args) => globalThis.__invoke(...args)',
        http: 'export const fetch = (...args) => globalThis.__mockFetch(...args)',
        bridge: 'export const desktop = true',
      }[args.path],
      loader: 'js',
    }))
  },
}
const bundled = await build({ entryPoints: [root + 'src/ai.ts'], bundle: true, write: false, format: 'esm', platform: 'node', logLevel: 'silent', plugins: [stubs] })
globalThis.__invoke = transport({ root, keys: { anthropic: 'test-key', openai: 'test-key', kimi: 'test-key' }, provider: (url, init) => globalThis.__mockFetch(url, init) }).invoke
const ai = await import('data:text/javascript;base64,' + Buffer.from(bundled.outputFiles[0].text).toString('base64'))

// ---- Test values (never printed) ---------------------------------------------------------------

const SECRET = 'sk-live-STILLTEST-' + Math.random().toString(36).slice(2, 12)
const OTHER_SECRET = 'STILLTEST-KEYFILE-' + Math.random().toString(36).slice(2, 12)
const ENV = `API_KEY=${SECRET}\nDEBUG=1\nPORT=8080\n`
const SHORT = 'pw=Ab3dE9'

// ---- Simulated providers ------------------------------------------------------------------------

let queue = []
let requests = []
globalThis.__mockFetch = async (input, init = {}) => {
  const url = typeof input === 'string' ? input : input.url ?? String(input)
  requests.push({ url, raw: typeof init.body === 'string' ? init.body : '' })
  const turn = queue.shift()
  if (!turn) return new Response(JSON.stringify({ error: { message: 'no scripted turn' } }), { status: 500 })
  if (turn.unreachable) throw new TypeError('Failed to fetch')
  if (turn.hang) return new Promise((_, reject) => init.signal?.addEventListener('abort', () => reject(Object.assign(new Error('Aborted'), { name: 'AbortError' }))))
  if (turn.status) return new Response(JSON.stringify({ type: 'error', error: { type: 'overloaded_error', message: 'busy' } }), { status: turn.status, headers: { 'content-type': 'application/json' } })
  const kind = url.includes('/v1/messages') ? 'anthropic' : url.includes('/api/chat') ? 'ollama' : url.includes('/v1/responses') ? 'openai' : 'compat'
  const chunks = kind === 'anthropic' ? anthropicEvents(turn) : kind === 'ollama' ? ollamaLines(turn) : kind === 'openai' ? responsesEvents(turn) : compatEvents(turn)
  // A reply that is cut off loses its end: the connection closes, or fails.
  if (turn.cut) chunks.splice(kind === 'anthropic' ? -2 : -1)
  return stream(chunks, kind === 'ollama' ? 'application/x-ndjson' : 'text/event-stream', turn.cut === 'fails')
}

function stream(chunks, type, fails = false) {
  const encoder = new TextEncoder()
  return new Response(new ReadableStream({ pull(controller) { if (chunks.length) controller.enqueue(encoder.encode(chunks.shift())); else if (fails) controller.error(new TypeError('network error')); else controller.close() } }), { status: 200, headers: { 'content-type': type } })
}

let toolIds = 0
function anthropicEvents(turn) {
  const event = (name, data) => `event: ${name}\ndata: ${JSON.stringify(data)}\n\n`
  const out = [event('message_start', { type: 'message_start', message: { id: 'msg_' + (++toolIds), type: 'message', role: 'assistant', model: 'mock', content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } } })]
  let index = 0
  if (turn.thinking) {
    out.push(event('content_block_start', { type: 'content_block_start', index, content_block: { type: 'thinking', thinking: '', signature: '' } }))
    out.push(event('content_block_delta', { type: 'content_block_delta', index, delta: { type: 'thinking_delta', thinking: turn.thinking } }))
    out.push(event('content_block_delta', { type: 'content_block_delta', index, delta: { type: 'signature_delta', signature: 'mock-signature-' + index } }))
    out.push(event('content_block_stop', { type: 'content_block_stop', index })); index++
  }
  if (turn.text) {
    out.push(event('content_block_start', { type: 'content_block_start', index, content_block: { type: 'text', text: '' } }))
    out.push(event('content_block_delta', { type: 'content_block_delta', index, delta: { type: 'text_delta', text: turn.text } }))
    out.push(event('content_block_stop', { type: 'content_block_stop', index })); index++
  }
  for (const tool of turn.tools ?? []) {
    out.push(event('content_block_start', { type: 'content_block_start', index, content_block: { type: 'tool_use', id: 'toolu_' + (++toolIds), name: tool.name, input: {} } }))
    out.push(event('content_block_delta', { type: 'content_block_delta', index, delta: { type: 'input_json_delta', partial_json: JSON.stringify(tool.input) } }))
    out.push(event('content_block_stop', { type: 'content_block_stop', index })); index++
  }
  out.push(event('message_delta', { type: 'message_delta', delta: { stop_reason: turn.tooLong ? 'max_tokens' : turn.tools?.length ? 'tool_use' : 'end_turn', stop_sequence: null }, usage: { output_tokens: 1 } }))
  out.push(event('message_stop', { type: 'message_stop' }))
  return out
}

function compatEvents(turn) {
  const data = value => `data: ${JSON.stringify(value)}\n\n`
  const out = []
  if (turn.thinking) out.push(data({ choices: [{ delta: { reasoning_content: turn.thinking } }] }))
  if (turn.text) out.push(data({ choices: [{ delta: { content: turn.text }, ...(turn.tooLong ? { finish_reason: 'length' } : {}) }] }))
  ;(turn.tools ?? []).forEach((tool, index) => out.push(data({ choices: [{ delta: { tool_calls: [{ index, id: 'call_' + (++toolIds), function: { name: tool.name, arguments: JSON.stringify(tool.input) } }] } }] })))
  out.push('data: [DONE]\n\n')
  return out
}

function responsesEvents(turn) {
  const out = []
  const send = value => out.push(`data: ${JSON.stringify(value)}\n\n`)
  const item = value => send({ type: 'response.output_item.done', item: value })
  if (turn.thinking) item({ type: 'reasoning', id: 'rs_' + (++toolIds), summary: [], encrypted_content: 'SEALED' + Buffer.from(turn.thinking).toString('base64') })
  if (turn.text) { send({ type: 'response.output_text.delta', delta: turn.text }); item({ type: 'message', id: 'msg_' + (++toolIds), role: 'assistant', status: 'completed', content: [{ type: 'output_text', text: turn.text, annotations: [] }] }) }
  for (const tool of turn.tools ?? []) item({ type: 'function_call', id: 'fc_' + (++toolIds), call_id: 'call_' + toolIds, name: tool.name, arguments: JSON.stringify(tool.input), status: 'completed' })
  send(turn.tooLong ? { type: 'response.incomplete', response: { incomplete_details: { reason: 'max_output_tokens' } } } : { type: 'response.completed', response: {} })
  return out
}

function ollamaLines(turn) {
  const out = []
  if (turn.thinking) out.push(JSON.stringify({ message: { role: 'assistant', content: '', thinking: turn.thinking }, done: false }) + '\n')
  out.push(JSON.stringify({ message: { role: 'assistant', content: turn.text ?? '', tool_calls: turn.tools?.length ? turn.tools.map(tool => ({ function: { name: tool.name, arguments: tool.input } })) : undefined }, done: false }) + '\n')
  // The last line has no line break, as some servers send it.
  out.push(JSON.stringify({ done: true, done_reason: turn.tooLong ? 'length' : 'stop' }))
  return out
}

// ---- A stand-in for Rust and the editor ---------------------------------------------------------

const sensitiveName = path => /(^|\/)\.env$|(^|\/)id_ed25519$|(^|\/)\.ssh\//.test(path)

function makeHost(options = {}) {
  const files = { '.env': ENV, 'secrets/id_ed25519': OTHER_SECRET + '\n', 'src/app.py': 'print("hello")\n', 'notes.txt': 'notes\n', ...(options.files ?? {}) }
  const ops = new Map()
  const log = []
  const host = {
    root: '/project', remote: false, activeFile: options.activeFile,
    files, ops, log, approvals: [],
    listFiles: async () => ({ files: Object.keys(files), more: false }),
    check: async path => { log.push(['check', path]); if (options.checkFails) throw new Error('check failed'); return { sensitive: (options.sensitive ?? sensitiveName)(path) } },
    read: async path => { if (sensitiveName(path)) throw new Error('This file may hold secrets, so the assistant needs your approval first.'); if (!(path in files)) throw new Error('The file couldn\'t be read.'); return files[path] },
    search: async query => Object.entries(files).filter(([path]) => !sensitiveName(path)).flatMap(([path, text]) => text.split('\n').map((line, index) => [path, index + 1, line]).filter(([, , line]) => line.toLowerCase().includes(query.toLowerCase())).map(([p, n, line]) => `${p}:${n}: ${line}`)).join('\n') || 'No matches.',
    write: async (path, contents) => { if (sensitiveName(path)) throw new Error('needs approval'); if (options.unsaved) return 'unsaved'; files[path] = contents; return 'saved' },
    prepare: async (op, path, payload = {}) => {
      log.push(['prepare', op, path])
      const before = files[path] ?? null
      let status = 'ready', after = null
      if (op === 'edit') {
        const count = before && payload.oldText ? before.split(payload.oldText).length - 1 : 0
        status = count === 1 ? 'ready' : count > 1 ? 'ambiguous' : 'not_found'
        if (status === 'ready') after = before.replace(payload.oldText, () => payload.newText)
      } else if (op === 'write') after = payload.contents
      if (op !== 'read' && status !== 'ready') return { id: null, status, before, after: null, sensitive: true }
      const id = 'op' + Math.random().toString(16).slice(2)
      ops.set(id, { op, path, after })
      return { id, status, before: op === 'read' ? null : before ?? '', after, sensitive: true }
    },
    commit: async id => {
      log.push(['commit', id])
      const op = ops.get(id); ops.delete(id)
      if (!op) throw new Error('This approval is no longer valid.')
      if (options.commitFails) throw new Error(options.commitFails)
      if (op.op === 'read') return { contents: files[op.path] }
      files[op.path] = op.after
      return { contents: null }
    },
    drop: async id => { log.push(['drop', id]); ops.delete(id) },
    wrote: () => {},
    run: async command => 'ran: ' + command,
    open: path => { log.push(['open', path]) },
    approve: async request => { host.approvals.push(request); log.push(['approve', request.kind, request.path ?? '']); return (options.answer ?? (() => true))(request) },
  }
  return host
}

function recorder() {
  const shown = { text: '', thinking: '', tools: [], notes: [] }
  return { shown, events: { text: delta => { shown.text += delta }, thinking: delta => { shown.thinking += delta }, tool: call => { shown.tools.push(call) }, note: text => { shown.notes.push(text) } } }
}

const settings = { provider: 'anthropic', model: 'claude-sonnet-5-5', effort: 'low', ollamaUrl: 'http://localhost:11434', ollamaModel: 'mock-model', githubModel: 'openai/gpt-4.1', autoApproveEdits: true }

/** Runs one reply with the given provider; returns the new history. */
async function ask(provider, { host, history = [], prompt = 'Help me', redactor, signal = new AbortController().signal, events = recorder().events }) {
  if (provider === 'claude') return ai.askClaude({ settings, mode: 'agent', history, prompt, host, events, signal, redactor })
  if (provider === 'compat' || provider === 'openai') return ai.askCompatible({ provider: provider === 'openai' ? 'openai' : 'kimi', model: 'm', settings, mode: 'agent', history, prompt, host, events, signal, tools: true, redactor })
  return ai.askOllama({ settings, mode: 'agent', history, prompt, host, events, signal, redactor })
}

// ---- Helpers that inspect without printing ------------------------------------------------------

const escaped = value => JSON.stringify(value).slice(1, -1)
const carries = (text, value) => text.includes(value) || text.includes(escaped(value))
/** Request bodies with Claude's active-loop thinking blocks taken out (the one allowed exception). */
function withoutLoopThinking(raw) {
  const body = JSON.parse(raw)
  const messages = body.messages ?? []
  let start = messages.length
  for (let index = messages.length - 1; index >= 0; index--) {
    const content = messages[index].content
    if (messages[index].role === 'user' && (typeof content === 'string' || content.some(block => block.type !== 'tool_result'))) { start = index + 1; break }
  }
  const thinking = []
  body.messages = messages.map((message, index) => index >= start && message.role === 'assistant' && Array.isArray(message.content)
    ? { ...message, content: message.content.filter(block => { const keep = block.type !== 'thinking' && block.type !== 'redacted_thinking'; if (!keep) thinking.push(block); return keep }) }
    : message)
  return { rest: JSON.stringify(body), thinking }
}

let passed = 0
const failures = []
async function test(name, run) {
  queue = []; requests = []
  try { await run(); passed++; console.log('PASS ' + name) } catch (error) {
    failures.push(name)
    console.error('FAIL ' + name + ': ' + (error instanceof Error ? error.message : String(error)))
  }
}
function expect(condition, message) { if (!condition) throw new Error(message) }

const providers = ['claude', 'compat', 'openai', 'ollama']
const readEnv = { name: 'read_file', input: { path: '.env' } }

// ---- The checks ---------------------------------------------------------------------------------

for (const provider of providers) {
  await test(`${provider}: a denied read sends nothing and drops the operation`, async () => {
    const host = makeHost({ answer: request => request.kind !== 'read' })
    queue = [{ tools: [readEnv] }, { text: 'Understood.' }]
    await ask(provider, { host, redactor: new ai.Redactor() })
    expect(host.approvals.filter(item => item.kind === 'read').length === 1, 'expected exactly one read card')
    expect(requests.length === 2, 'expected two requests, got ' + requests.length)
    expect(!requests.some(request => carries(request.raw, SECRET)), 'the secret reached a request after a denial')
    expect(host.ops.size === 0, 'the operation was not dropped')
  })

  await test(`${provider}: an approved read is delivered once, then removed and scrubbed everywhere`, async () => {
    const host = makeHost()
    const redactor = new ai.Redactor()
    const { shown, events } = recorder()
    queue = [
      { tools: [readEnv] },
      // The model quotes the secret in its thinking, its text and a tool argument.
      { thinking: 'The key is ' + SECRET + ' apparently.', text: 'Your key is ' + SECRET + '.', tools: [{ name: 'search_project', input: { query: SECRET } }] },
      { text: 'Done. Again: API_KEY=' + SECRET },
    ]
    let history = await ask(provider, { host, redactor, events })
    expect(requests.length === 3, 'expected three requests, got ' + requests.length)
    expect(!carries(requests[0].raw, SECRET), 'the first request already carried the secret')
    expect(carries(requests[1].raw, SECRET), 'the approved result was not delivered')
    // After delivery: only Claude's active-loop signed thinking may still carry it, unchanged.
    if (provider === 'claude') {
      const { rest, thinking } = withoutLoopThinking(requests[2].raw)
      expect(!carries(rest, SECRET), 'the third request carried the secret outside the active-loop thinking')
      expect(thinking.length === 1 && thinking[0].thinking === 'The key is ' + SECRET + ' apparently.' && thinking[0].signature === 'mock-signature-0', 'the active-loop thinking was not passed back byte-for-byte')
    } else {
      expect(!carries(requests[2].raw, SECRET), 'the third request carried the secret')
    }
    // OpenAI's encrypted thinking can't be scrubbed, so it goes back only while the reply is being made.
    if (provider === 'openai') expect(requests[2].raw.includes('SEALED') && !JSON.stringify(history).includes('SEALED'), 'the encrypted thinking was not sent back, or was kept')
    expect(!carries(JSON.stringify(history), SECRET), 'the stored history kept the secret')
    expect(carries(shown.text, SECRET), 'the reply shown to the person was changed')
    // The next message: nothing at all, thinking included.
    queue = [{ text: 'Sure.' }]
    history = await ask(provider, { host, history, redactor, prompt: 'Thanks' })
    expect(!carries(requests[3].raw, SECRET), 'the next request carried the secret')
    expect(!carries(JSON.stringify(history), SECRET), 'the stored history kept the secret')
    expect(requests[3].raw.includes('[contents of .env removed after use]'), 'the placeholder is missing')
  })

  await test(`${provider}: each read asks again, and approving .env never opens another file`, async () => {
    const host = makeHost({ answer: request => !(request.kind === 'read' && request.path.includes('id_ed25519')) })
    const redactor = new ai.Redactor()
    queue = [{ tools: [readEnv] }, { tools: [readEnv] }, { tools: [{ name: 'read_file', input: { path: 'secrets/id_ed25519' } }] }, { text: 'ok' }]
    await ask(provider, { host, redactor })
    expect(host.approvals.filter(item => item.kind === 'read').length === 3, 'every read should show its own card')
    expect(host.log.filter(item => item[0] === 'commit').length === 2, 'only the two approved reads should run')
    expect(!requests.some(request => carries(request.raw, OTHER_SECRET)), 'the unapproved key file reached a request')
  })

  await test(`${provider}: search never reports protected files and always adds the same note`, async () => {
    const host = makeHost()
    queue = [{ tools: [{ name: 'search_project', input: { query: 'API_KEY' } }] }, { text: 'ok' }]
    await ask(provider, { host, redactor: new ai.Redactor() })
    expect(!carries(requests[1].raw, SECRET), 'search revealed the secret')
    expect(requests[1].raw.includes(ai.PROTECTED_NOTE.slice(1, 30)), 'the protected-files note is missing')
  })

  await test(`${provider}: a sensitive edit gives the model the same answer whatever happened`, async () => {
    const answers = []
    for (const [oldText, allow] of [['NOPE=1', true], ['DEBUG=1', false], ['=', true]]) {
      const host = makeHost({ answer: request => request.kind === 'edit' ? allow : true })
      queue = [{ tools: [{ name: 'edit_file', input: { path: '.env', old_text: oldText, new_text: 'X=1' } }] }, { text: 'ok' }]
      await ask(provider, { host, redactor: new ai.Redactor() })
      expect(host.approvals.length === 1 && host.approvals[0].sensitive, 'a sensitive edit must show a card')
      expect(host.files['.env'] === ENV, 'the file changed')
      answers.push(requests[1].raw.includes(ai.NOT_APPLIED))
      expect(!carries(requests[1].raw, SECRET) && !requests[1].raw.includes('appears') && !requests[1].raw.includes('not found'), 'the answer hinted at the contents')
    }
    expect(answers.every(Boolean), 'the answers were not all the same generic one')
  })

  await test(`${provider}: a sensitive write shows its card first, and an approved one is saved once`, async () => {
    const host = makeHost()
    queue = [{ tools: [{ name: 'write_file', input: { path: '.env', contents: 'NEW=1\n' } }] }, { text: 'ok' }]
    await ask(provider, { host, redactor: new ai.Redactor() })
    const order = host.log.map(item => item[0])
    expect(order.indexOf('approve') < order.indexOf('commit'), 'the card did not come first')
    expect(host.files['.env'] === 'NEW=1\n' && requests[1].raw.includes('Saved .env.'), 'the approved write was not saved')
  })

  await test(`${provider}: a failed commit tells the model only that nothing was applied`, async () => {
    const host = makeHost({ commitFails: 'Something else replaced the file while saving. Nothing was overwritten: Still kept it at .still-agent-x.tmp.' })
    const { shown, events } = recorder()
    queue = [{ tools: [{ name: 'write_file', input: { path: '.env', contents: 'NEW=1\n' } }] }, { text: 'ok' }]
    await ask(provider, { host, redactor: new ai.Redactor(), events })
    expect(requests[1].raw.includes(ai.NOT_APPLIED) && !requests[1].raw.includes('kept it'), 'the model saw the failure detail')
    expect(shown.tools.some(tool => tool.detail?.includes('kept it')), 'the person was not told where the file was kept')
  })

  await test(`${provider}: a save that didn't finish cleanly isn't reported as "not applied"`, async () => {
    const host = makeHost({ commitFails: "The save didn't finish cleanly: the contents were saved, but setuid/setgid/mode couldn't be restored. Still kept a backup at .still-backup-x-.env." })
    const { shown, events } = recorder()
    queue = [{ tools: [{ name: 'write_file', input: { path: '.env', contents: 'NEW=1\n' } }] }, { text: 'ok' }]
    await ask(provider, { host, redactor: new ai.Redactor(), events })
    expect(requests[1].raw.includes(ai.NOT_CLEAN.slice(10, 40)) && !requests[1].raw.includes(ai.NOT_APPLIED), 'the model was told the wrong outcome')
    expect(!requests[1].raw.includes('still-backup') && !requests[1].raw.includes('setuid'), 'the model saw the failure detail')
    expect(shown.tools.some(tool => tool.detail?.includes('kept a backup')), 'the person was not told')
  })

  await test(`${provider}: an edit or write left unsaved in the editor isn't reported as saved`, async () => {
    for (const tool of [{ name: 'edit_file', input: { path: 'notes.txt', old_text: 'notes', new_text: 'more' } }, { name: 'write_file', input: { path: 'notes.txt', contents: 'more\n' } }]) {
      for (const unsaved of [true, false]) {
        requests = []
        queue = [{ tools: [tool] }, { text: 'ok' }]
        await ask(provider, { host: makeHost({ unsaved }), redactor: new ai.Redactor() })
        expect(requests[1].raw.includes('Saved notes.txt.') === !unsaved && requests[1].raw.includes('in the editor but not saved') === unsaved, tool.name + ': the model was told the wrong outcome')
      }
    }
  })

  await test(`${provider}: the attached file is checked through Rust on every send`, async () => {
    const cases = [
      { label: 'tab safe, check now says sensitive', activeFile: { path: 'notes.txt', text: SECRET, everSensitive: false }, sensitive: () => true, withheld: true },
      { label: 'tab was sensitive once, check now says safe', activeFile: { path: 'notes.txt', text: SECRET, everSensitive: true }, sensitive: () => false, withheld: true },
      { label: 'check fails', activeFile: { path: 'notes.txt', text: SECRET, selection: SECRET, everSensitive: false }, checkFails: true, withheld: true },
      { label: 'ordinary file', activeFile: { path: 'notes.txt', text: 'plain text here', everSensitive: false }, sensitive: () => false, withheld: false },
    ]
    for (const item of cases) {
      requests = []
      const host = makeHost(item)
      queue = [{ text: 'ok' }]
      await ask(provider, { host, redactor: new ai.Redactor() })
      expect(host.log.some(entry => entry[0] === 'check' && entry[1] === 'notes.txt'), item.label + ': no Rust check')
      if (item.withheld) expect(!carries(requests[0].raw, SECRET) && requests[0].raw.includes('withheld'), item.label + ': not withheld')
      else expect(requests[0].raw.includes('plain text here'), item.label + ': an ordinary file was withheld')
    }
  })

  await test(`${provider}: a reply that fails or is stopped after delivery leaves nothing to resend`, async () => {
    for (const ending of ['error', 'stop']) {
      requests = []
      const host = makeHost()
      const redactor = new ai.Redactor()
      const controller = new AbortController()
      queue = [{ tools: [readEnv] }, ending === 'error' ? { status: 400 } : { hang: true }]
      const reply = ask(provider, { host, redactor, signal: controller.signal })
      if (ending === 'stop') { while (requests.length < 2) await new Promise(resolve => setTimeout(resolve, 5)); controller.abort() }
      let failed = false
      try { await reply } catch { failed = true }
      expect(failed, ending + ': the reply should have failed')
      expect(carries(requests[1].raw, SECRET), ending + ': the result was not delivered first')
      // The caller keeps its earlier history (empty here); the next message must not carry the secret.
      queue = [{ text: 'ok' }]
      requests = []
      await ask(provider, { host, redactor, prompt: 'Again' })
      expect(!carries(requests[0].raw, SECRET), ending + ': the next request carried the secret')
    }
  })

  await test(`${provider}: the limits of exact-copy scrubbing are as documented`, async () => {
    const host = makeHost({ files: { '.env': ENV + SHORT + '\n' } })
    const redactor = new ai.Redactor()
    const base64 = Buffer.from(SECRET).toString('base64')
    queue = [{ tools: [readEnv] }, { text: `Encoded: ${base64}. Short value: ${SHORT.split('=')[1]}. Paraphrase: your key starts with sk-live.` }]
    const history = await ask(provider, { host, redactor })
    const stored = JSON.stringify(history)
    expect(stored.includes(base64), 'expected an encoded copy to remain (documented limit)')
    expect(stored.includes('Ab3dE9'), 'expected a value under 8 characters to remain (documented limit)')
    expect(!carries(stored, SECRET), 'an exact copy remained')
  })
}

for (const provider of providers) {
  const label = { claude: 'Anthropic', compat: 'Kimi', openai: 'OpenAI', ollama: 'Ollama' }[provider]
  for (const cut of ['closes', 'fails']) {
    await test(`${provider}: a reply whose connection ${cut} part-way is marked, and the chat goes on`, async () => {
      const redactor = new ai.Redactor()
      const { shown, events } = recorder()
      queue = [{ thinking: 'hm', text: 'The answer is', cut }]
      const history = await ask(provider, { host: makeHost(), redactor, events })
      expect(shown.text === 'The answer is', 'the part that arrived was not shown')
      expect(shown.notes.length === 1 && shown.notes[0].includes('incomplete') && shown.notes[0].includes(label), 'not marked: ' + shown.notes)
      queue = [{ text: ' 42.' }]
      const next = recorder()
      await ask(provider, { host: makeHost(), redactor, history, prompt: 'continue', events: next.events })
      expect(requests[1].raw.includes('The answer is') && !requests[1].raw.includes('"thinking":"hm"'), 'the next request lacks the part that arrived, or has its thinking')
      expect(next.shown.notes.length === 0, 'a whole reply was marked: ' + next.shown.notes)
    })

    await test(`${provider}: a tool call in a reply whose connection ${cut} is never run`, async () => {
      const { shown, events } = recorder()
      const host = makeHost()
      queue = [{ tools: [{ name: 'run_command', input: { command: 'rm x' } }], cut }]
      const history = await ask(provider, { host, redactor: new ai.Redactor(), events })
      expect(host.approvals.length === 0 && requests.length === 1, 'the tool call went on')
      expect(shown.notes.length === 1, 'not marked')
      expect(!JSON.stringify(history).includes('rm x'), 'the history kept a call without a result')
    })
  }

  await test(`${provider}: a reply at the length limit is marked`, async () => {
    const { shown, events } = recorder()
    queue = [{ text: 'Long', tooLong: true }]
    await ask(provider, { host: makeHost(), redactor: new ai.Redactor(), events })
    expect(shown.notes.length === 1 && shown.notes[0].includes('length limit'), 'not marked: ' + shown.notes)
  })

  await test(`${provider}: stopping at the step limit is said, and the chat goes on from there`, async () => {
    const { shown, events } = recorder()
    const steps = provider === 'claude' ? 24 : 16
    const redactor = new ai.Redactor()
    queue = Array.from({ length: 40 }, () => ({ tools: [{ name: 'list_files', input: {} }] }))
    const history = await ask(provider, { host: makeHost(), redactor, events })
    expect(requests.length === steps, 'expected ' + steps + ' requests, got ' + requests.length)
    expect(shown.notes.length === 1 && shown.notes[0].includes(steps + ' steps'), 'not said: ' + shown.notes)
    if (provider === 'claude') {
      const calls = history.flatMap(message => Array.isArray(message.content) ? message.content : [])
      expect(calls.filter(block => block.type === 'tool_use').length === steps && calls.filter(block => block.type === 'tool_result').length === steps, 'every call in the history needs one result')
    }
    queue = [{ text: 'Finished.' }]
    const next = recorder()
    await ask(provider, { host: makeHost(), redactor, history, prompt: 'continue', events: next.events })
    expect(next.shown.text === 'Finished.' && next.shown.notes.length === 0, 'the chat did not go on')
  })

  await test(`${provider}: no connection is explained in words`, async () => {
    queue = Array.from({ length: 5 }, () => ({ unreachable: true }))
    let message = ''
    try { await ask(provider, { host: makeHost(), redactor: new ai.Redactor() }) } catch (error) { message = ai.explain(error) }
    expect(message.startsWith('Couldn’t reach ' + label), message)
  })
}

await test('ollama: a model that is not there, or can’t use tools, is explained', async () => {
  const fetchBefore = globalThis.__mockFetch
  try {
    for (const [status, error, expected] of [[404, 'model not found', 'ollama pull mock-model'], [400, 'mock-model does not support tools', 'can’t use tools'], [500, 'out of memory', 'Ollama answered 500: out of memory']]) {
      globalThis.__mockFetch = async () => new Response(JSON.stringify({ error }), { status })
      let message = ''
      try { await ask('ollama', { host: makeHost(), redactor: new ai.Redactor() }) } catch (error) { message = ai.explain(error) }
      expect(message.includes(expected), message)
    }
  } finally { globalThis.__mockFetch = fetchBefore }
})

await test('claude: a rejected request shows Anthropic’s sentence, not its JSON', async () => {
  queue = [{ status: 400 }]
  let message = ''
  try { await ask('claude', { host: makeHost(), redactor: new ai.Redactor() }) } catch (error) { message = ai.explain(error) }
  expect(message === 'The request was not accepted: busy', message)
})

await test('claude: a retried delivery request carries the result again, and nothing after it does', async () => {
  const host = makeHost()
  const redactor = new ai.Redactor()
  queue = [{ tools: [readEnv] }, { status: 529 }, { tools: [{ name: 'list_files', input: {} }] }, { text: 'done' }]
  await ask('claude', { host, redactor })
  expect(requests.length === 4, 'expected a retry, got ' + requests.length + ' requests')
  expect(carries(requests[1].raw, SECRET) && carries(requests[2].raw, SECRET), 'the retry should carry the same delivery')
  expect(!carries(requests[3].raw, SECRET), 'a request after the delivery carried the secret')
})

await test('clearing a chat forgets every remembered secret', async () => {
  const redactor = new ai.Redactor()
  redactor.approve('x', '.env', ENV)
  expect(redactor.active && redactor.scrubText('key ' + SECRET) === 'key [removed]', 'scrubbing did not work')
  redactor.clear()
  expect(!redactor.active && redactor.scrubText(SECRET) === SECRET, 'clear() kept something')
})

console.log(`${passed} / ${passed + failures.length} agent protection checks passed`)
process.exit(failures.length ? 1 : 0)
