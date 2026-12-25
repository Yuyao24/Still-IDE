// Step 9: checks the page's side of provider requests through Rust, for all six providers and GitHub's
// pull-request API, against a stand-in for Rust's transport (provider-transport-mock.mjs, which applies
// the same policy file as Rust). It shows that:
// - the page never holds a key: marker keys exist only in the stand-in's store, and never appear in
//   anything the page sends, receives, keeps or shows;
// - the real Anthropic SDK still works with exactly the headers Rust lets through;
// - streaming, model lists, inline suggestions (DeepSeek fill-in-the-middle too), error messages and
//   stopping a request behave as before;
// - Ollama stays on this computer and never goes through the provider transport or gets a key.
// Nothing goes over the network, and no marker value is printed. Run: npm run test:provider-fetch
import { build } from 'esbuild'
import { fileURLToPath } from 'node:url'
import { transport, CANCELLED } from './provider-transport-mock.mjs'

const root = fileURLToPath(new URL('..', import.meta.url))
const stubs = {
  name: 'stubs',
  setup(builder) {
    builder.onResolve({ filter: /^@tauri-apps\/api\/core$/ }, () => ({ path: 'core', namespace: 'stub' }))
    builder.onResolve({ filter: /^@tauri-apps\/plugin-http$/ }, () => ({ path: 'http', namespace: 'stub' }))
    builder.onResolve({ filter: /^\.\/bridge$/ }, () => ({ path: 'bridge', namespace: 'stub' }))
    builder.onLoad({ filter: /.*/, namespace: 'stub' }, args => ({
      contents: {
        core: 'export const invoke = (...args) => globalThis.__invoke(...args)',
        http: 'export const fetch = (...args) => globalThis.__pluginFetch(...args)',
        bridge: 'export const desktop = true, api = {}',
      }[args.path],
      loader: 'js',
    }))
  },
}

let results = []
function check(name, ok, detail = '') { results.push(Boolean(ok)); console.log((ok ? 'PASS ' : 'FAIL ') + name + (ok ? '' : ' — ' + String(detail).slice(0, 300))) }

const mark = name => 'STILLTEST-' + name + '-' + Math.random().toString(36).slice(2, 12)
const KEYS = { anthropic: mark('ANTHROPIC'), openai: mark('OPENAI'), gemini: mark('GEMINI'), deepseek: mark('DEEPSEEK'), kimi: mark('KIMI'), github: mark('GITHUB'), 'github-account': mark('ACCOUNT') }
const ALL_KEYS = Object.values(KEYS)
const hasKey = text => ALL_KEYS.some(key => String(text).includes(key))

// ---- Simulated providers ------------------------------------------------------------------------

const encoder = new TextEncoder()
const sse = (events, status = 200) => new Response(new ReadableStream({ start(c) { for (const e of events) c.enqueue(encoder.encode(e)); c.close() } }), { status, headers: { 'content-type': 'text/event-stream', 'request-id': 'req_1', 'set-cookie': 'tracking=1' } })
const json = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } })
const anthropicStream = text => sse([
  ['message_start', { type: 'message_start', message: { id: 'm', type: 'message', role: 'assistant', model: 'x', content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } } }],
  ['content_block_start', { type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } }],
  ...[...text].map(ch => ['content_block_delta', { type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: ch } }]),
  ['content_block_stop', { type: 'content_block_stop', index: 0 }],
  ['message_delta', { type: 'message_delta', delta: { stop_reason: 'end_turn', stop_sequence: null }, usage: { output_tokens: 1 } }],
  ['message_stop', { type: 'message_stop' }],
].map(([type, data]) => `event: ${type}\ndata: ${JSON.stringify(data)}\n\n`))
const responsesStream = (items, end = { type: 'response.completed' }) => sse([
  ...items.flatMap(item => [...(item.type === 'message' ? [...item.content[0].text].map(ch => ({ type: 'response.output_text.delta', delta: ch })) : []), { type: 'response.output_item.done', item }]), end,
].map(event => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`))
const said = text => ({ type: 'message', id: 'msg_1', role: 'assistant', status: 'completed', content: [{ type: 'output_text', text, annotations: [] }] })
const compatStream = text => sse([...[...text].map(ch => `data: ${JSON.stringify({ choices: [{ delta: { content: ch } }] })}\n\n`), 'data: [DONE]\n\n'])

let script = null // (url, init) => Response | Promise<Response>
const store = { ...KEYS }
const { invoke, log } = transport({ root, keys: store, provider: (url, init) => script(url, init) })
globalThis.__invoke = invoke
const pluginRequests = []
globalThis.__pluginFetch = async (url, init = {}) => { pluginRequests.push({ url: String(url), headers: Object.fromEntries(new Headers(init.headers)) }); return String(url).endsWith('/api/tags') ? json({ models: [{ name: 'qwen2.5-coder' }] }) : json({ response: 'ollama-suggestion' }) }

const bundled = await build({ entryPoints: [root + 'src/ai.ts'], bundle: true, write: false, format: 'esm', platform: 'node', logLevel: 'silent', plugins: [stubs] })
const ai = await import('data:text/javascript;base64,' + Buffer.from(bundled.outputFiles[0].text).toString('base64'))

const settings = { provider: 'anthropic', model: 'claude-sonnet-5-5', effort: 'low', ollamaUrl: 'http://localhost:11434', ollamaModel: 'm', githubModel: 'openai/gpt-4.1', autoApproveEdits: false }
const host = { root: '/p', name: 'p', activeFile: () => null, selection: () => '', listFiles: async () => ({ files: [], more: false }), readFile: async () => '', searchProject: async () => [], openInEditor: async () => {}, approve: async () => false, runCommand: async () => ({ code: 0, stdout: '', stderr: '' }) }
const events = () => { const out = { text: '' }; return { out, text: d => { out.text += d }, thinking: () => {}, tool: () => {}, note: text => { out.note = text } } }
const redactor = () => new ai.Redactor()
/** What follows the status when the provider itself failed. */
const theirs = name => `. That is a problem at ${name}, not in Still. Try again in a moment.`

// ---- Claude (the real SDK) ----------------------------------------------------------------------

script = () => anthropicStream('hello from claude')
{
  const e = events()
  await ai.askClaude({ settings, mode: 'ask', history: [], prompt: 'hi', host: { ...host, activeFile: () => null }, events: e, signal: new AbortController().signal, redactor: redactor() })
  check('claude: the SDK streams a reply through Rust', e.out.text === 'hello from claude', e.out.text)
  const sent = log.toProvider.at(-1)
  check('claude: Rust sent it to api.anthropic.com with the saved key as a bearer token', sent.url.startsWith('https://api.anthropic.com/') && sent.headers.authorization === 'Bearer ' + KEYS.anthropic)
  const names = Object.keys(sent.headers).sort()
  check('claude: exactly the listed headers reach the provider', JSON.stringify(names) === JSON.stringify(['accept', 'anthropic-beta', 'anthropic-version', 'authorization', 'content-type']), names.join(','))
  const page = log.fromPage.filter(item => item.command === 'ai_fetch_start').at(-1).args
  check('claude: the page sent only the SDK\'s placeholder, never a key', !hasKey(JSON.stringify(page)) && page.headers.some(([name, value]) => name === 'authorization' && value === 'Bearer key-added-by-still'))
}

script = () => json({ id: 'm', type: 'message', role: 'assistant', model: 'x', content: [{ type: 'text', text: 'return 1' }], stop_reason: 'end_turn', stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } })
{
  const text = await ai.suggestCode({ settings: { provider: 'anthropic', model: 'claude-haiku-5-5', ollamaUrl: '', githubModel: '' }, hasKey: true, path: 'a.py', language: 'python', prefix: 'def f():\n    ', suffix: '', signal: new AbortController().signal })
  check('claude: an inline suggestion comes back', text === 'return 1', text)
}

// ---- OpenAI-compatible providers and GitHub Models ----------------------------------------------

const hosts = { openai: 'api.openai.com', gemini: 'generativelanguage.googleapis.com', deepseek: 'api.deepseek.com', kimi: 'api.moonshot.ai', github: 'models.github.ai' }
for (const provider of ['openai', 'gemini', 'deepseek', 'kimi', 'github']) {
  script = () => provider === 'openai' ? responsesStream([said('hi from openai')]) : compatStream('hi from ' + provider)
  const e = events()
  await ai.askCompatible({ provider, model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: e, signal: new AbortController().signal, tools: false, redactor: redactor() })
  const sent = log.toProvider.at(-1)
  const key = KEYS[provider]
  check(provider + ': a streamed reply arrives through Rust', e.out.text === 'hi from ' + provider, e.out.text)
  check(provider + ': Rust used the provider\'s own host and saved key', new URL(sent.url).hostname === hosts[provider] && sent.headers.authorization === 'Bearer ' + key)
  check(provider + ': the page sent no key', !hasKey(JSON.stringify(log.fromPage.filter(item => item.command === 'ai_fetch_start').at(-1).args)))

  script = url => url.endsWith('/catalog/models') ? json([{ id: 'openai/gpt-4.1', name: 'GPT-4.1', publisher: 'OpenAI', capabilities: ['tool-calling'] }]) : json({ data: [{ id: 'm1' }, { id: 'text-embedding-3' }] })
  const models = await ai.compatModels(provider)
  check(provider + ': the model list loads without the page reading the key', models.length >= 1, JSON.stringify(models))

  script = url => provider === 'deepseek' ? json({ choices: [{ text: 'pass' }] }) : json({ choices: [{ message: { content: 'pass' } }] })
  const suggestion = await ai.suggestCode({ settings: { provider, model: 'm1', ollamaUrl: '', githubModel: 'm1' }, hasKey: true, path: 'a.py', language: 'python', prefix: 'def f():\n    ', suffix: '\n', signal: new AbortController().signal })
  check(provider + ': an inline suggestion comes back' + (provider === 'deepseek' ? ' (fill-in-the-middle)' : ''), suggestion === 'pass' && (provider !== 'deepseek' || log.toProvider.at(-1).url === 'https://api.deepseek.com/beta/completions'), suggestion)
}

// DeepSeek answers 400 when a reply is sent back without the thinking that went with it.
{
  const replies = [
    [{ reasoning_content: 'look ' }, { reasoning_content: 'first' }, { tool_calls: [{ index: 0, id: 'c1', function: { name: 'list_files', arguments: '{}' } }] }],
    [{ content: 'done' }],
    [{ content: 'again' }],
  ]
  script = () => sse([...replies.shift().map(delta => `data: ${JSON.stringify({ choices: [{ delta }] })}\n\n`), 'data: [DONE]\n\n'])
  const ask = history => ai.askCompatible({ provider: 'deepseek', model: 'deepseek-flash', settings, mode: 'agent', history, prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: true, redactor: redactor() })
  const thoughts = () => JSON.parse(log.toProvider.at(-1).body).messages.filter(message => message.role === 'assistant').map(message => message.reasoning_content)
  const history = await ask([])
  check('deepseek: the thinking behind a tool call goes back with it', JSON.stringify(thoughts()) === '["look first"]', JSON.stringify(thoughts()))
  await ask(history)
  check('deepseek: every earlier reply carries its thinking in the next question', JSON.stringify(thoughts()) === '["look first",""]', JSON.stringify(thoughts()))
  check('deepseek: a saved model name that no longer exists becomes the current one', ai.currentModel('deepseek', 'deepseek-chat') === 'deepseek-flash' && ai.currentModel('deepseek', 'deepseek-v4-pro') === 'deepseek-v4-pro')
}

// Kimi's models want their thinking back too, and Gemini its signature with a tool call.
{
  const call = { index: 0, id: 'c1', function: { name: 'list_files', arguments: '{}' } }
  const second = async (provider, first) => {
    const replies = [first, [{ content: 'done' }]]
    script = () => sse([...replies.shift().map(delta => `data: ${JSON.stringify({ choices: [{ delta }] })}\n\n`), 'data: [DONE]\n\n'])
    await ai.askCompatible({ provider, model: ai.compatible[provider].models[0], settings, mode: 'agent', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: true, redactor: redactor() })
    return JSON.parse(log.toProvider.at(-1).body).messages.find(message => message.role === 'assistant')
  }
  const kimi = await second('kimi', [{ reasoning_content: 'look first' }, { tool_calls: [call] }])
  check('kimi: the thinking behind a tool call goes back with it', kimi.reasoning_content === 'look first', JSON.stringify(kimi))
  const signature = { google: { thought_signature: 'signed' } }
  const gemini = await second('gemini', [{ tool_calls: [{ ...call, extra_content: signature }] }])
  check('gemini: the signature of a tool call goes back with it', JSON.stringify(gemini.tool_calls[0].extra_content) === JSON.stringify(signature), JSON.stringify(gemini))
}

// OpenAI's current models can use tools only through the Responses API.
{
  const thinking = { type: 'reasoning', id: 'rs_1', summary: [], encrypted_content: 'sealed' }
  const call = { type: 'function_call', id: 'fc_1', call_id: 'c1', name: 'list_files', arguments: '{}', status: 'completed' }
  const ask = (history, model = 'gpt-6.2-sol', e = events()) => ai.askCompatible({ provider: 'openai', model, settings, mode: 'agent', history, prompt: 'hi', host, events: e, signal: new AbortController().signal, tools: true, redactor: redactor() })
  const sent = () => { const { url, body } = log.toProvider.at(-1); return { url, ...JSON.parse(body) } }
  const kinds = () => sent().input.map(item => item.type ?? item.role).join(' ')
  const replies = [[thinking, call], [said('done')]]
  script = () => responsesStream(replies.shift())
  const history = await ask([])
  check('openai: a tool call runs, and goes back with its thinking and its result', kinds() === 'user reasoning function_call function_call_output' && sent().input[1].encrypted_content === 'sealed' && sent().input[3].call_id === 'c1', kinds())
  check('openai: it uses the Responses API, keeps nothing at OpenAI, and sends the instructions and tools', sent().url === 'https://api.openai.com/v1/responses' && sent().store === false && sent().instructions.length > 0 && sent().tools.every(tool => tool.name && tool.strict === false))
  script = () => responsesStream([said('again')])
  await ask(history)
  check('openai: the next question carries the whole conversation', kinds() === 'user reasoning function_call function_call_output message user', kinds())
  await ask(history, 'gpt-6-luna')
  check('openai: another model gets the conversation without the first one\'s thinking', kinds() === 'user function_call function_call_output assistant user', kinds())
  const cut = events()
  script = () => responsesStream([said('half'), { ...call, status: 'incomplete' }], { type: 'response.incomplete', response: { incomplete_details: { reason: 'max_output_tokens' } } })
  const before = log.toProvider.length
  await ask([], 'gpt-6.2-sol', cut)
  check('openai: a reply that got too long says so, and its unfinished tool call isn\'t run', Boolean(cut.out.note) && log.toProvider.length === before + 1, cut.out.note)
  script = () => sse([`data: ${JSON.stringify({ type: 'response.output_text.delta', delta: 'half' })}\n\n`])
  const lost = events()
  await ask([], 'gpt-6.2-sol', lost)
  check('openai: a reply that was cut off says so', Boolean(lost.out.note), lost.out.note)
  script = () => sse([`data: ${JSON.stringify({ type: 'response.failed', response: { error: { message: 'model overloaded' } } })}\n\n`])
  const error = await ask([]).then(() => null, e => e)
  check('openai: a failed reply shows OpenAI\'s reason', error?.message === 'OpenAI reported a problem: model overloaded', error?.message)
}
{
  const at = (model, day) => ai.currentModel('openai', model, new Date(day))
  check('openai: gpt-4.1 is replaced only from the day it ends', at('gpt-4.1', '2027-01-13') === 'gpt-4.1' && at('gpt-4.1', '2027-01-14') === 'gpt-6-luna' && at('o4-mini', '2026-12-25') === 'gpt-6.1-terra')
  check('kimi: names that ended become the current model', ai.currentModel('kimi', 'kimi-k2-turbo-preview') === 'kimi-k3.1-pro' && ai.currentModel('kimi', 'kimi-k3') === 'kimi-k3')
  check('no list offers a model that has ended', Object.entries(ai.compatible).every(([provider, { models, fast }]) => [...models, fast].every(model => ai.currentModel(provider, model, new Date('2028-01-01')) === model)))
}

// ---- Error messages ---------------------------------------------------------------

for (const [status, expected] of [[401, 'OpenAI rejected the key. Check it in Settings → AI.'], [403, 'OpenAI rejected the key. Check it in Settings → AI.'], [429, 'OpenAI rate limit reached. Wait a moment and try again.'], [500, 'OpenAI answered 500'], [404, 'OpenAI answered 404']]) {
  script = () => json({ error: { message: '' } }, status)
  const error = await ai.askCompatible({ provider: 'openai', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  check(`errors: ${status} gives the same message as before`, error && error.message.startsWith(expected) && !hasKey(error.message), error && error.message)
}
script = () => new Response('<html>not json</html>', { status: 502, headers: { 'content-type': 'text/html' } })
{
  const error = await ai.askCompatible({ provider: 'kimi', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  check('errors: a malformed body still gives a plain message', error && error.message === 'Kimi answered 502' + theirs('Kimi'), error && error.message)
}
script = () => json({ message: 'Bad credentials' }, 401)
{
  const error = await ai.githubModels().then(() => null, e => e)
  check('errors: GitHub Models 401 keeps its message', error && error.message.startsWith('GitHub rejected the token.'), error && error.message)
}
script = () => json({ type: 'error', error: { type: 'authentication_error', message: 'invalid x-api-key' } }, 401)
{
  const e = events()
  const error = await ai.askClaude({ settings, mode: 'ask', history: [], prompt: 'hi', host, events: e, signal: new AbortController().signal, redactor: redactor() }).then(() => null, err => err)
  check('errors: Claude 401 is reported as before', error && /401|authentication|key/i.test(ai.explain(error)) && !hasKey(ai.explain(error)), error && ai.explain(error))
}

// ---- Provider error texts never show a key or request details ----------------------------------
// Some providers quote part of the key in their error text (DeepSeek: "Your api key: ****abcd is
// invalid"). Fragments here are random fakes; none is a real credential.

{
  const tail = 'q' + String(Math.random()).slice(2, 7)
  const prompt = mark('PROMPT')
  const leaks = text => [tail, '****', 'api key:', 'api.deepseek.com', prompt, 'Bearer'].filter(bit => String(text).includes(bit)).concat(hasKey(text) ? ['saved key'] : [])
  // DeepSeek's real 401 shape.
  script = () => json({ error: { message: `Authentication Fails, Your api key: ****${tail} is invalid`, type: 'authentication_error', param: null, code: 'invalid_request_error' } }, 401)
  const expected = 'DeepSeek rejected the key. Check it in Settings → AI.'
  const chat = await ai.askCompatible({ provider: 'deepseek', model: 'm1', settings, mode: 'ask', history: [], prompt, host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  check('secrets: DeepSeek 401 in chat says the key was rejected, with no key fragment or request details', chat?.message === expected && leaks(chat.message).length === 0, chat && chat.message)
  const fim = await ai.suggestCode({ settings: { provider: 'deepseek', model: 'm1', ollamaUrl: '', githubModel: '' }, hasKey: true, path: 'a.py', language: 'python', prefix: prompt, suffix: '', signal: new AbortController().signal }).then(() => null, e => e)
  check('secrets: DeepSeek 401 for an inline suggestion is the same safe message', fim?.message === expected && leaks(fim.message).length === 0, fim && fim.message)
  const listed = await ai.compatModels('deepseek').then(() => null, e => e)
  check('secrets: DeepSeek 401 for the model list says the key was rejected', listed?.message === 'DeepSeek rejected the key.' && leaks(listed.message).length === 0, listed && listed.message)
}
{
  // Other errors keep the provider's useful words but hide anything credential-like.
  const tail = 'q' + String(Math.random()).slice(2, 7)
  const fakeKey = 'sk-proj-' + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2)
  const message = `Invalid model 'meta/Llama-4-Maverick-17B-128E-Instruct-FP8'. Incorrect API key provided: sk-****${tail}. Also tried ${fakeKey} at https://api.openai.com/v1/chat/completions?key=AIzaFAKE${tail}FAKEFAKE with Bearer abc${tail}.def, request req_0123456789abcdefABCDEF${tail}, token=tok${tail}x, contact ops@example.com, id 0f8fad5b-d9cb-469f-a165-70867728950e`
  script = () => json({ error: { message } }, 400)
  const error = await ai.askCompatible({ provider: 'openai', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  const text = error?.message ?? ''
  const shown = [tail, fakeKey, '****', 'https://', 'AIza', 'req_0123', 'ops@example.com', '0f8fad5b'].filter(bit => text.includes(bit))
  check('secrets: a 400 keeps the useful part (the model name) and hides every credential-like part', text.startsWith('OpenAI answered 400: Invalid model \'meta/Llama-4-Maverick-17B-128E-Instruct-FP8\'') && shown.length === 0 && text.length <= 240, text + ' | shown: ' + shown.join(','))
}
{
  // A streamed error event, GitHub Models, Claude and the pull-request view go through the same filter.
  const tail = 'q' + String(Math.random()).slice(2, 7)
  script = () => sse([`data: ${JSON.stringify({ error: { message: `Your api key: ****${tail} is invalid` } })}\n\n`])
  const streamed = await ai.askCompatible({ provider: 'kimi', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  check('secrets: a streamed error event hides the key fragment', streamed && !streamed.message.includes(tail) && !streamed.message.includes('****') && /api key: \[hidden\]/.test(streamed.message), streamed && streamed.message)
  script = url => url.endsWith('/catalog/models') ? json({ error: { message: 'x' } }, 500) : json({ error: { message: `Token ghp_FAKE${tail}FAKEFAKEFAKE lacks models:read` } }, 403)
  const github = await ai.askCompatible({ provider: 'github', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  check('secrets: GitHub Models 403 hides a token in its text', github && github.message.startsWith('This GitHub token can’t use GitHub Models.') && !github.message.includes(tail) && !github.message.includes('ghp_'), github && github.message)
  script = () => json({ type: 'error', error: { type: 'invalid_request_error', message: `bad request for key sk-ant-api03-FAKE${tail}FAKEFAKE` } }, 400)
  const claude = await ai.askClaude({ settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, redactor: redactor() }).then(() => null, e => e)
  const explained = claude ? ai.explain(claude) : ''
  check('secrets: a Claude 400 explanation hides a key in its text', explained.startsWith('The request was not accepted') && !explained.includes(tail) && !explained.includes('sk-ant'), explained)
}
// ---- Error texts can't freeze the page, and more fragment formats are hidden ----------------------

{
  // Hostile shapes that made the old patterns scan ahead from every position (200,000 letters took
  // over a minute). The input is now cut to MAX_DETAIL_INPUT before any pattern runs.
  const shapes = ['a', 'a.', 'a-', '*a', 'a@', 'a1', 'key: ', 'eyJ-', '...a', 'key "', 'ending in ', 'a'.repeat(39) + '/']
  let slowest = 0
  let longest = 0
  for (const unit of shapes) {
    const text = unit.repeat(Math.ceil(1_000_000 / unit.length))
    const started = performance.now()
    const out = ai.safeDetail(text)
    slowest = Math.max(slowest, performance.now() - started)
    longest = Math.max(longest, out.length)
  }
  check('freeze: 1 MB error texts of every hostile shape are handled in well under a second', slowest < 250 && longest <= 200, slowest.toFixed(1) + ' ms, ' + longest + ' chars')
  check('freeze: the input limit is 2 KB', ai.MAX_DETAIL_INPUT === 2048)
  const tail = 'q' + String(Math.random()).slice(2, 7)
  // Only the first 2 KB is looked at: a word after 3,000 spaces is cut off before anything else happens.
  check('freeze: text past the input limit is never processed or shown', ai.safeDetail(' '.repeat(3000) + 'secret ' + tail) === '' && ai.safeDetail(' '.repeat(100) + 'kept') === 'kept')
  // End to end: a long error message within the body limit is shown short and safe, quickly.
  script = () => json({ error: { message: 'Invalid ' + 'a'.repeat(30_000) + ' request' } }, 400)
  const started = performance.now()
  const error = await ai.askCompatible({ provider: 'openai', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  const took = performance.now() - started
  check('freeze: a 30 KB provider error message gives a short message quickly', error && error.message.startsWith('OpenAI answered 400: Invalid') && error.message.length <= 240 && took < 1000, took.toFixed(1) + ' ms: ' + (error && error.message.slice(0, 60)))
  // A 2 MB one is over the body limit: reported as too large, never parsed or shown.
  script = () => json({ error: { message: 'Invalid ' + 'a'.repeat(2_000_000) + ' request' } }, 400)
  const startedLarge = performance.now()
  const large = await ai.askCompatible({ provider: 'openai', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  check('freeze: a 2 MB provider error message is reported as too large, quickly', large?.message === 'OpenAI answered 400 (its error response was too large to show)' && performance.now() - startedLarge < 1000, large && large.message)
}
{
  const tail = 'q' + String(Math.random()).slice(2, 7)
  const cases = [
    [`Your API key ending in ${tail} is invalid`, 'Your API key ending in [hidden] is invalid'],
    [`key ends with ${tail}.`, 'key ends with [hidden]'],
    [`key ...${tail} rejected`, 'key …[hidden] rejected'],
    [`key …${tail} rejected`, 'key …[hidden] rejected'],
    [`API key "${tail}abcd" is not valid`, 'API key "[hidden]" is not valid'],
    [`token '${tail}' expired`, "token '[hidden]' expired"],
    [`secret \`${tail}\` revoked`, 'secret `[hidden]` revoked'],
  ]
  const wrong = cases.filter(([input, expected]) => { const out = ai.safeDetail(input); return out.includes(tail) || !out.startsWith(expected) })
  check('secrets: values after "ending in", after an ellipsis, and quoted after "key" are hidden', wrong.length === 0, wrong.map(([input]) => ai.safeDetail(input)).join(' | '))
  const prose = ['Please wait... then try again', 'Loading...', 'The model is overloaded. Try again later.', "Invalid model 'meta/Llama-4-Maverick-17B-128E-Instruct-FP8'"]
  check('secrets: ordinary prose, ellipses and model names stay readable', prose.every(text => ai.safeDetail(text) === text), prose.map(text => ai.safeDetail(text)).join(' | '))
  script = () => json({ error: { message: `Quota exceeded for API key ending in ${tail}` } }, 429)
  const limited = await ai.askCompatible({ provider: 'deepseek', model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, tools: false, redactor: redactor() }).then(() => null, e => e)
  check('secrets: a 429 keeps its useful words but hides the key ending', limited && limited.message.startsWith('DeepSeek rate limit reached.') && limited.message.includes('Quota exceeded') && !limited.message.includes(tail), limited && limited.message)
}

// ---- Error response bodies are read only up to a byte limit -------------------------------------

/** A provider answer whose body is `total` bytes in `size`-byte chunks, produced only as it is read;
 *  `pulled.bytes` says how much the provider was asked for. */
function produced(status, total, size, { headers = {}, fill = 0x61, stallAfter = Infinity, failAfter = Infinity } = {}) {
  const pulled = { bytes: 0, cancelled: false }
  const stream = new ReadableStream({
    pull(controller) {
      if (pulled.bytes >= failAfter) { controller.error(new Error('connection reset')); return }
      if (pulled.bytes >= stallAfter) return new Promise(() => {})
      if (pulled.bytes >= total) { controller.close(); return }
      const length = Math.min(size, total - pulled.bytes)
      controller.enqueue(new Uint8Array(length).fill(fill))
      pulled.bytes += length
    },
    cancel() { pulled.cancelled = true },
  }, { highWaterMark: 0 })
  return { pulled, response: new Response(stream, { status, headers }) }
}
const chat = (provider, signal = new AbortController().signal) => ai.askCompatible({ provider, model: 'm1', settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal, tools: false, redactor: redactor() }).then(() => null, e => e)
const lastId = () => log.fromPage.filter(item => item.command === 'ai_fetch_start').at(-1).args.id
const LIMIT = ai.MAX_ERROR_BODY
const TOO_LARGE = 'OpenAI answered 500 (its error response was too large to show)' + theirs('OpenAI')

{
  check('body limit: error bodies are read up to 32 KiB', LIMIT === 32 * 1024)
  // A normal error still gives the usual safe message.
  script = () => json({ error: { message: 'The server had an error while processing your request.' } }, 500)
  const normal = await chat('openai')
  check('body limit: a normal error response still gives the provider\'s safe message', normal?.message === 'OpenAI answered 500: The server had an error while processing your request' + theirs('OpenAI'), normal && normal.message)
  // An endless-looking 4 MiB body in 1 KiB chunks: reading stops at the limit and the request is cancelled.
  let source
  script = () => { source = produced(500, 4 * 1024 * 1024, 1024); return source.response }
  const big = await chat('openai')
  check('body limit: a body over the limit is stopped at the limit', big?.message === TOO_LARGE && source.pulled.bytes <= LIMIT + 2 * 1024 && log.cancelled.includes(lastId()), (big && big.message) + ' | read ' + source.pulled.bytes)
  for (const [label, headers] of [['missing', {}], ['too small', { 'content-length': '20' }], ['claimed zero', { 'content-length': '0' }]]) {
    script = () => { source = produced(500, 1024 * 1024, 4096, { headers }); return source.response }
    const answer = await chat('openai')
    check(`body limit: a ${label} Content-Length can't get past the limit`, answer?.message === TOO_LARGE && source.pulled.bytes <= LIMIT + 2 * 4096, (answer && answer.message) + ' | read ' + source.pulled.bytes)
  }
  // Chunked: one chunk bigger than the whole limit is dropped, not kept.
  script = () => { source = produced(500, 512 * 1024, 100 * 1024); return source.response }
  const oneChunk = await chat('openai')
  check('body limit: a single chunk larger than the limit is dropped and reading stops', oneChunk?.message === TOO_LARGE && source.pulled.bytes <= 2 * 100 * 1024, (oneChunk && oneChunk.message) + ' | read ' + source.pulled.bytes)
  // Exactly at the limit is still read.
  script = () => produced(500, LIMIT, 1024).response
  const atLimit = await chat('openai')
  check('body limit: a body exactly at the limit is still read', atLimit?.message === 'OpenAI answered 500' + theirs('OpenAI'), atLimit && atLimit.message)
}
{
  // Invalid UTF-8, an empty body and a read failure give a plain message, never a crash or raw bytes.
  script = () => new Response(new Uint8Array([0xff, 0xfe, 0xfd, 0x7b, 0xc3]), { status: 500 })
  const binary = await chat('openai')
  check('body limit: invalid UTF-8 is handled safely', binary?.message === 'OpenAI answered 500' + theirs('OpenAI'), binary && binary.message)
  script = () => new Response(JSON.stringify({ error: { message: 'bad \ud800 text' } }).replace('\\ud800', 'ÿ'), { status: 500 })
  const odd = await chat('openai')
  check('body limit: odd characters inside a message are shown safely', odd && odd.message.startsWith('OpenAI answered 500: bad'), odd && odd.message)
  const direct = await ai.readErrorBody(new Response(new Uint8Array([0x61, 0xff, 0x62]), { status: 500 }))
  check('body limit: invalid UTF-8 bytes become the replacement character', direct.text === 'a�b', JSON.stringify(direct))
  script = () => new Response(null, { status: 500 })
  const empty = await chat('openai')
  check('body limit: an empty body gives the plain message', empty?.message === 'OpenAI answered 500' + theirs('OpenAI'), empty && empty.message)
  script = () => produced(500, 64 * 1024, 1024, { failAfter: 2048 }).response
  const failed = await chat('openai')
  check('body limit: a read failure gives the plain message', failed?.message === 'OpenAI answered 500' + theirs('OpenAI'), failed && failed.message)
}
{
  // Stopping while an error body is being read is still immediate.
  let source
  script = () => { source = produced(500, 64 * 1024, 1024, { stallAfter: 2048 }); return source.response }
  const controller = new AbortController()
  setTimeout(() => controller.abort(), 50)
  const started = performance.now()
  const stopped = await chat('openai', controller.signal)
  check('body limit: aborting while reading an error body stops at once', stopped?.name === 'AbortError' && performance.now() - started < 1000 && log.cancelled.includes(lastId()), stopped && stopped.name)
}
{
  // The fallback reveals nothing from the oversized body, on every path that reads error bodies.
  const tail = 'q' + String(Math.random()).slice(2, 7)
  const marker = `MARKER-${tail} key ****${tail} sk-proj-${tail}FAKEFAKE `
  const huge = status => json({ error: { message: marker.repeat(Math.ceil(200_000 / marker.length)) } }, status)
  const leaks = text => !text || text.includes(tail) || text.includes('MARKER') || text.includes('sk-proj')
  script = () => huge(500)
  const compat = await chat('openai')
  check('body limit: the oversized-body fallback reveals nothing (OpenAI-compatible)', compat?.message === TOO_LARGE && !leaks(compat.message) === true, compat && compat.message)
  script = url => url.endsWith('/catalog/models') ? json([]) : huge(503)
  const models = await chat('github')
  check('body limit: the oversized-body fallback reveals nothing (GitHub Models)', models?.message === 'GitHub Models answered 503 (its error response was too large to show)' + theirs('GitHub Models') && !leaks(models.message), models && models.message)
  script = () => huge(500)
  const claude = await ai.askClaude({ settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: new AbortController().signal, redactor: redactor() }).then(() => null, e => e)
  const explained = claude ? ai.explain(claude) : ''
  check('body limit: the oversized-body fallback reveals nothing (Claude, through the SDK)', /too large to show/.test(explained) && !leaks(explained), explained)
  // Successful responses are not limited: a 100 KiB 200 still streams in full.
  script = () => produced(200, 100 * 1024, 4096).response
  const okResponse = await ai.providerFetch('openai')('https://api.openai.com/v1/models')
  const okBytes = (await okResponse.arrayBuffer()).byteLength
  check('body limit: successful responses are not limited', okBytes === 100 * 1024, okBytes)
  // Outside the desktop transport (browser preview) the reader enforces the limit itself.
  const plain = produced(500, 4 * 1024 * 1024, 1024)
  const read = await ai.readErrorBody(plain.response)
  check('body limit: the reader itself stops at the limit on any response', 'tooLarge' in read && plain.pulled.bytes <= LIMIT + 1024 && plain.pulled.cancelled, JSON.stringify(read) + ' | read ' + plain.pulled.bytes)
}

// ---- Stopping a request -------------------------------------------------------------------------

{
  script = (_, init) => new Promise((_, reject) => init.signal.addEventListener('abort', () => reject(new Error('aborted')), { once: true }))
  const controller = new AbortController()
  const pending = ai.providerFetch('openai')('https://api.openai.com/v1/chat/completions', { method: 'POST', body: '{}', signal: controller.signal })
  setTimeout(() => controller.abort(), 50)
  const error = await pending.then(() => null, e => e)
  check('stop: aborting before the answer cancels in Rust and rejects with AbortError', error?.name === 'AbortError' && log.cancelled.length >= 1, error && error.name)
}
{
  let push
  script = () => new Response(new ReadableStream({ start(c) { c.enqueue(encoder.encode('data: one\n\n')); push = c } }), { status: 200, headers: { 'content-type': 'text/event-stream' } })
  const controller = new AbortController()
  const response = await ai.providerFetch('openai')('https://api.openai.com/v1/chat/completions', { method: 'POST', body: '{}', signal: controller.signal })
  const reader = response.body.getReader()
  const first = await reader.read()
  const before = log.cancelled.length
  const next = reader.read()
  setTimeout(() => controller.abort(), 50)
  const error = await next.then(() => null, e => e)
  check('stop: aborting mid-stream cancels in Rust and the stream errors with AbortError', new TextDecoder().decode(first.value) === 'data: one\n\n' && error?.name === 'AbortError' && log.cancelled.length === before + 1, error && error.name)
  void push
}
{
  // The reply starts, then stalls; stopping it mid-reply must end it as a user abort.
  const start = `event: message_start\ndata: ${JSON.stringify({ type: 'message_start', message: { id: 'm', type: 'message', role: 'assistant', model: 'x', content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } } })}\n\n`
  script = () => new Response(new ReadableStream({ start(c) { c.enqueue(encoder.encode(start)) } }), { status: 200, headers: { 'content-type': 'text/event-stream' } })
  const controller = new AbortController()
  setTimeout(() => controller.abort(), 100)
  const error = await ai.askClaude({ settings, mode: 'ask', history: [], prompt: 'hi', host, events: events(), signal: controller.signal, redactor: redactor() }).then(() => null, e => e)
  check('stop: stopping a Claude reply ends it as a user abort', error && /abort/i.test(error.name + ' ' + error.message), error && error.name)
}

// ---- GitHub's pull-request API ------------------------------------------------------------------

script = () => json([{ number: 1, title: 'A change' }])
{
  const response = await ai.providerFetch('github-api')('https://api.github.com/repos/o/r/pulls?state=open&per_page=50', { headers: { Accept: 'application/vnd.github+json', 'X-GitHub-Api-Version': '2022-11-28' } })
  const sent = log.toProvider.at(-1)
  check('pull requests: listed through Rust with the signed-in account\'s token', response.ok && sent.headers.authorization === 'Bearer ' + KEYS['github-account'] && sent.headers['x-github-api-version'] === '2022-11-28')
  check('pull requests: the GitHub Models token is never sent to the pull-request API', !JSON.stringify(sent).includes(KEYS.github) && log.keyReads.at(-1) === 'github-account')
}

// ---- Option A: each GitHub use has its own credential, with no fallback -------------------------

const prStubs = {
  name: 'pr-stubs',
  setup(builder) {
    builder.onResolve({ filter: /^(react|react\/jsx-runtime|lucide-react|\.\/Preview|\.\/ui)$/ }, args => ({ path: args.path, namespace: 'pr-stub' }))
    builder.onLoad({ filter: /.*/, namespace: 'pr-stub' }, args => ({
      contents: {
        react: 'export const useEffect = () => {}, useMemo = () => {}, useState = () => [undefined, () => {}], useRef = (v) => ({ current: v })',
        'react/jsx-runtime': 'export const jsx = () => null, jsxs = () => null, Fragment = null',
        'lucide-react': 'export const ExternalLink = null, GitPullRequest = null, RefreshCw = null',
        './Preview': 'export const renderMarkdown = () => \'\'',
        './ui': 'export const Icon = null, IconButton = null, relativeTime = () => \'\'',
      }[args.path],
      loader: 'js',
    }))
  },
}
const prBundle = await build({ entryPoints: [root + 'src/PullRequests.tsx'], bundle: true, write: false, format: 'esm', platform: 'node', jsx: 'automatic', logLevel: 'silent', plugins: [stubs, prStubs] })
const pr = await import('data:text/javascript;base64,' + Buffer.from(prBundle.outputFiles[0].text).toString('base64'))
{
  const repo = pr.repoFrom('https://github.com/my-org/my_repo.js.git')
  check('pull requests: a repository name with ".", "-" and "_" is read from the remote', repo?.owner === 'my-org' && repo?.repo === 'my_repo.js', JSON.stringify(repo))
  const ssh = pr.repoFrom('git@github.com:a.b_c-d/e-f.g_h.git')
  check('pull requests: the SSH form is read too', ssh?.owner === 'a.b_c-d' && ssh?.repo === 'e-f.g_h', JSON.stringify(ssh))
  // The same literal paths are checked against the Rust policy in ai_http_tests.rs.
  const paths = [pr.prPaths.list(repo), pr.prPaths.files(repo, 12), pr.prPaths.comments(repo, 12), pr.prPaths.reply(repo, 12)]
  check('pull requests: the view builds exactly the paths Rust allows', JSON.stringify(paths) === JSON.stringify(['/repos/my-org/my_repo.js/pulls?state=open&per_page=50', '/repos/my-org/my_repo.js/pulls/12/files?per_page=100', '/repos/my-org/my_repo.js/issues/12/comments?per_page=100', '/repos/my-org/my_repo.js/issues/12/comments']), paths.join(' '))
  script = () => json({})
  let allPassed = true
  for (const [index, path] of paths.entries()) {
    const post = index === 3
    const response = await ai.providerFetch('github-api')('https://api.github.com' + path, { method: post ? 'POST' : 'GET', headers: { Accept: 'application/vnd.github+json', ...(post ? { 'Content-Type': 'application/json' } : {}) }, body: post ? '{"body":"hi"}' : undefined })
    await response.text()
    const sent = log.toProvider.at(-1)
    allPassed &&= response.ok && sent.url === 'https://api.github.com' + path && sent.headers.authorization === 'Bearer ' + KEYS['github-account']
  }
  check('pull requests: every path goes through with the account token', allPassed)
}
{
  // Not signed in, but a GitHub Models token is saved: the request goes without any credential.
  delete store['github-account']
  script = () => json([])
  const reads = log.keyReads.length
  const response = await ai.providerFetch('github-api')('https://api.github.com/repos/octo/hello/pulls?state=open&per_page=50', { headers: { Accept: 'application/vnd.github+json' } })
  await response.text()
  const sent = log.toProvider.at(-1)
  check('no fallback: signed out, pull requests go without a credential (not the Models token)', response.ok && !sent.headers.authorization && !JSON.stringify(sent).includes(KEYS.github) && JSON.stringify(log.keyReads.slice(reads)) === '["github-account"]')
  check('no fallback: the view knows nobody is signed in', await invoke('github_account_signed_in') === false)
  store['github-account'] = KEYS['github-account']
  // No Models token, but an account is signed in: GitHub Models refuses; the account isn't used.
  delete store.github
  const before = log.toProvider.length
  const error = await ai.githubModels().then(() => null, e => e)
  check('no fallback: without a Models token, GitHub Models sends nothing (the account token isn\'t used)', error && /No key is saved/.test(error.message) && log.toProvider.length === before && log.keyReads.at(-1) === 'github')
  store.github = KEYS.github
}
{
  const messages = [pr.prError(404, '', false), pr.prError(404, '', true), pr.prError(401, 'Bad credentials', false), pr.prError(403, 'Forbidden', true), pr.prError(500, 'oops', true)]
  check('pull requests: messages point to signing in, not to a token in Settings → AI', messages[0].includes('sign in to GitHub in Settings → Git and GitHub') && messages[2].startsWith('GitHub needs you to sign in for this (Settings → Git and GitHub)') && messages[3].startsWith('GitHub refused your signed-in account') && messages.every(text => !text.includes('Settings → AI') && !/token/i.test(text)) && messages[4] === 'GitHub: oops', messages.join(' | '))
}
{
  // An invalid request is refused before any credential is read.
  const reads = log.keyReads.length
  const error = await ai.providerFetch('github-api')('https://evil.example/repos/o/r/pulls?state=open&per_page=50').then(() => null, e => e)
  check('order: a refused address reads no credential', error && log.keyReads.length === reads)
}

// ---- Responses nobody reads are cancelled (L1) and an abort during the start (L2) --------------

for (const [name, run, status] of [['GitHub Models list', () => ai.githubModels(), 401], ['OpenAI model list', () => ai.compatModels('openai'), 500]]) {
  script = () => new Response(new ReadableStream({ start(c) { c.enqueue(encoder.encode('{"message":"x"}')) } }), { status, headers: { 'content-type': 'application/json' } })
  const error = await run().then(() => null, e => e)
  const id = log.fromPage.filter(item => item.command === 'ai_fetch_start').at(-1).args.id
  check(`unread bodies: a failed ${name} (${status}) cancels its request in Rust`, error && log.cancelled.includes(id), error && error.message)
}
{
  // The start finishes in Rust just as the page aborts: the page must cancel and throw AbortError.
  script = () => json({ ok: true })
  const controller = new AbortController()
  globalThis.__invoke = async (command, args) => {
    const answer = await invoke(command, args)
    if (command === 'ai_fetch_start') { controller.abort(); await new Promise(resolve => setTimeout(resolve, 0)) }
    return answer
  }
  const error = await ai.providerFetch('openai')('https://api.openai.com/v1/models', { signal: controller.signal }).then(() => null, e => e)
  globalThis.__invoke = invoke
  const id = log.fromPage.filter(item => item.command === 'ai_fetch_start').at(-1).args.id
  check('stop: an abort while the start is finishing cancels in Rust and rejects with AbortError', error?.name === 'AbortError' && log.cancelled.includes(id), error && error.name)
}
{
  // The page aborts while the start is still on its way, and that cancel reaches Rust before the
  // request does, so it is lost (the stand-in, unlike Rust, keeps no early-cancel list). When the
  // start answers anyway, the page must cancel again rather than rely on the first one.
  script = () => json({ ok: true })
  const controller = new AbortController()
  let started = false
  const afterStart = []
  globalThis.__invoke = async (command, args) => {
    if (command === 'ai_fetch_cancel' && started) afterStart.push(args.id)
    if (command !== 'ai_fetch_start') return invoke(command, args)
    controller.abort()
    await new Promise(resolve => setTimeout(resolve, 0))
    const answer = await invoke(command, args)
    started = true
    return answer
  }
  const error = await ai.providerFetch('openai')('https://api.openai.com/v1/models', { signal: controller.signal }).then(() => null, e => e)
  globalThis.__invoke = invoke
  const id = log.fromPage.filter(item => item.command === 'ai_fetch_start').at(-1).args.id
  check('stop: a cancel lost before the start reached Rust is sent again once the start answers', error?.name === 'AbortError' && afterStart.includes(id), error && error.name)
}

// ---- What the page holds ------------------------------------------------------------------------

check('keys: the page has no way to read a key', ai.keys.get === undefined && !('ai_key_get' in ai))
{
  const error = await invoke('ai_key_get', { provider: 'anthropic' }).then(() => null, e => e)
  check('keys: there is no ai_key_get command', error && /not found/.test(error.message))
}
{
  const cache = ai.keyCache()
  const saved = await cache.get('openai')
  check('keys: the suggestion cache remembers only whether a key is saved', saved === true)
  cache.stop()
}
{
  const everything = JSON.stringify(log.fromPage) + JSON.stringify(results)
  check('keys: no marker key appears in anything the page sent to Rust', !hasKey(everything))
}
{
  script = () => sse(['data: [DONE]\n\n'])
  const response = await ai.providerFetch('openai')('https://api.openai.com/v1/chat/completions', { method: 'POST', body: '{}' })
  await response.text()
  check('cookies: the page gets the provider\'s headers but never set-cookie', response.headers.get('request-id') === 'req_1' && response.headers.get('set-cookie') === null)
}

// ---- Ollama stays local -------------------------------------------------------------------------

{
  const before = log.fromPage.filter(item => item.command === 'ai_fetch_start').length
  const models = await ai.ollamaModels('http://localhost:11434')
  const text = await ai.suggestCode({ settings: { provider: 'ollama', model: 'qwen2.5-coder', ollamaUrl: 'http://localhost:11434', githubModel: '' }, hasKey: false, path: 'a.py', language: 'python', prefix: 'x = ', suffix: '', signal: new AbortController().signal })
  const after = log.fromPage.filter(item => item.command === 'ai_fetch_start').length
  check('ollama: uses only the local address, not the provider transport', models.includes('qwen2.5-coder') && text === 'ollama-suggestion' && before === after && pluginRequests.every(req => req.url.startsWith('http://localhost:11434/')))
  check('ollama: never gets a key', pluginRequests.every(req => !req.headers.authorization && !hasKey(JSON.stringify(req))))
}
{
  const error = await invoke('ai_fetch_start', { id: 'x', provider: 'ollama', method: 'POST', url: 'http://localhost:11434/api/chat', headers: [], body: '{}' }).then(() => null, e => e)
  check('ollama: the provider transport refuses it', error && /isn't one Still sends keys to/.test(error.message))
}
void CANCELLED

// Pull-request errors (the view's own helper, bundled above) use the same filter.
{
  const tail = 'q' + String(Math.random()).slice(2, 7)
  const message = pr.prError(401, `Bad credentials for token ghp_FAKE${tail}FAKEFAKE (https://api.github.com/repos/o/r?access_token=x${tail})`, true)
  check('secrets: a pull-request error hides a token and the request address', message.startsWith('GitHub refused your signed-in account: Bad credentials') && !message.includes(tail) && !message.includes('ghp_') && !message.includes('https://'), message)
  check('secrets: model names and ordinary words stay readable', ai.safeDetail('model meta/Llama-4-Maverick-17B-128E-Instruct-FP8 is not available') === 'model meta/Llama-4-Maverick-17B-128E-Instruct-FP8 is not available')
}

{
  // Pull requests: an oversized GitHub error is reported as too large, revealing nothing.
  const tail = 'q' + String(Math.random()).slice(2, 7)
  script = () => json({ message: (`MARKER-${tail} ghp_FAKE${tail}FAKEFAKE `).repeat(20_000) }, 500)
  const response = await ai.providerFetch('github-api')('https://api.github.com/repos/o/r/pulls?state=open&per_page=50', { headers: { Accept: 'application/vnd.github+json' } })
  const body = await ai.readErrorBody(response)
  const message = pr.prError(500, 'tooLarge' in body ? 'its error response was too large to show' : 'text' in body ? body.text : '', true)
  check('body limit: an oversized pull-request error is reported as too large and reveals nothing', message === 'GitHub: its error response was too large to show' && !message.includes(tail), message)
}

const passed = results.filter(Boolean).length
console.log(passed + ' / ' + results.length + ' provider-request checks passed')
if (passed !== results.length) process.exit(1)
