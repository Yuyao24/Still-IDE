// The assistant behind the Chat island. Three providers share one set of tools:
// Claude through the official Anthropic SDK (tool runner, streamed), GitHub Models
// (OpenAI, Llama, Mistral, DeepSeek… with a GitHub token) and a local model through
// Ollama. Tools that change anything wait for the person's approval. The same providers
// also power inline code suggestions (ghost text, like Copilot).

import type Anthropic from '@anthropic-ai/sdk'
import { invoke } from '@tauri-apps/api/core'
import { fetch as appFetch } from '@tauri-apps/plugin-http'
import { desktop } from './bridge'
import { sensitiveHint } from './sensitive'

export type Provider = 'anthropic' | 'ollama' | 'github' | 'openai' | 'gemini' | 'deepseek' | 'kimi'
/** Providers that need a saved key or token. */
export type KeyedProvider = Exclude<Provider, 'ollama'>
/** Providers that speak the OpenAI chat-completions API (with tools). */
export type CompatibleProvider = 'github' | 'openai' | 'gemini' | 'deepseek' | 'kimi'
export const compatible: Record<CompatibleProvider, { label: string; base: string; keyName: string; placeholder: string; where: string; models: string[]; fast: string; noTools?: RegExp }> = {
  github: { label: 'GitHub Models', base: 'https://models.github.ai/inference', keyName: 'GitHub token', placeholder: 'github_pat_…', where: 'github.com → Settings → Developer settings → Fine-grained tokens, with the “Models: read” permission.', models: ['openai/gpt-4.1', 'openai/gpt-4.1-mini'], fast: 'openai/gpt-4.1-mini', noTools: /deepseek|llama|codestral|phi-|mistral-small/i },
  openai: { label: 'OpenAI', base: 'https://api.openai.com/v1', keyName: 'OpenAI API key', placeholder: 'sk-…', where: 'platform.openai.com → API keys.', models: ['gpt-6.2-sol', 'gpt-6.1-terra', 'gpt-6-luna', 'gpt-6.3-astra'], fast: 'gpt-6-luna' },
  gemini: { label: 'Gemini', base: 'https://generativelanguage.googleapis.com/v1beta/openai', keyName: 'Gemini API key', placeholder: 'AIza…', where: 'aistudio.google.com → Get API key.', models: ['gemini-4-hydrogen', 'gemini-4-neon', 'gemini-4-carbon', 'gemini-3.5-flash-lite'], fast: 'gemini-3.5-flash-lite' },
  deepseek: { label: 'DeepSeek', base: 'https://api.deepseek.com/v1', keyName: 'DeepSeek API key', placeholder: 'sk-…', where: 'platform.deepseek.com → API keys.', models: ['deepseek-flash', 'deepseek-v4-pro'], fast: 'deepseek-flash' },
  kimi: { label: 'Kimi', base: 'https://api.moonshot.ai/v1', keyName: 'Moonshot (Kimi) API key', placeholder: 'sk-…', where: 'platform.kimi.ai → API keys.', models: ['kimi-k3.1-pro', 'kimi-k3.1-pro-highspeed', 'kimi-k3'], fast: 'kimi-k3.1-pro-highspeed' },
}
export const isCompatible = (provider: Provider): provider is CompatibleProvider => provider in compatible
/** Models Still has offered that their providers ended, what to use instead, and from when if that is still to come. */
const retired: Partial<Record<Provider, { was: RegExp; now: string; from?: string }[]>> = {
  openai: [{ was: /^o4-mini$/, now: 'gpt-6.1-terra' }, { was: /^gpt-4(\.1|o)(-mini)?$/, now: 'gpt-6-luna', from: '2027-01-14' }],
  deepseek: [{ was: /^deepseek-(chat|reasoner)$/, now: 'deepseek-flash' }],
  kimi: [{ was: /^(kimi-k2-(turbo|0905)-preview|moonshot-v1-32k)$/, now: 'kimi-k3.1-pro' }],
}
/** The saved model, or the one that replaced it. */
export const currentModel = (provider: Provider, saved: string | undefined, today = new Date()) =>
  retired[provider]?.find(({ was, from }) => was.test(saved ?? '') && (!from || today >= new Date(from)))?.now ?? saved ?? ''
export type Mode = 'ask' | 'agent'
export const claudeModels = [
  { id: 'claude-opus-5-5', label: 'Claude Opus 5.5' },
  { id: 'claude-sonnet-5-5', label: 'Claude Sonnet 5.5' },
  { id: 'claude-haiku-5-5', label: 'Claude Haiku 5.5' },
]

export interface AiSettings { provider: Provider; model: string; effort: 'low' | 'medium' | 'high'; ollamaUrl: string; ollamaModel: string; githubModel: string; autoApproveEdits: boolean
  /** The chosen model for OpenAI, Gemini, DeepSeek and Kimi. */
  compatModels?: Partial<Record<CompatibleProvider, string>> }

/** What the assistant can do in the open project. The Chat island supplies it.
 *  Every file the assistant touches goes through Rust (agent.rs): Rust says whether a file may hold
 *  secrets, and a sensitive file is only read or changed through an operation the person approved. */
export interface AgentHost {
  root: string
  remote: boolean
  activeFile?: { path: string; text: string; selection?: string; everSensitive: boolean }
  /** `more`: the project has more files than these. */
  listFiles: () => Promise<{ files: string[]; more: boolean }>
  /** Whether a file may hold secrets (Rust). A failed check counts as sensitive. */
  check: (path: string) => Promise<{ sensitive: boolean }>
  /** A file that isn't sensitive. Rust refuses a sensitive one. */
  read: (path: string) => Promise<string>
  /** Searches files that aren't sensitive. */
  search: (query: string) => Promise<string>
  /** Makes the change from `previous` to `contents` in a file that isn't sensitive (Rust refuses a
   *  sensitive one), keeping what the person typed meanwhile; throws when it no longer fits. 'unsaved':
   *  it builds on text the person hasn't saved, so it's in the editor only. */
  write: (path: string, contents: string, previous: string) => Promise<'saved' | 'unsaved'>
  /** Records an operation on a sensitive file for the person to approve (nothing happens yet). */
  prepare: (op: 'read' | 'edit' | 'write', path: string, payload?: { oldText?: string; newText?: string; contents?: string }) => Promise<Prepared>
  /** Carries out an approved operation, once. */
  commit: (id: string) => Promise<{ contents?: string | null }>
  /** Forgets an operation that wasn't approved. */
  drop: (id: string) => Promise<void>
  /** After an approved edit or write: update open tabs and the journal. */
  wrote: (path: string, before: string, after: string) => void
  /** Runs an approved command. When `signal` aborts, it is stopped with everything it started. */
  run: (command: string, signal?: AbortSignal) => Promise<string>
  open: (path: string, line?: number) => void
  approve: (request: Approval) => Promise<boolean>
}
/** The result of `work`, unless `signal` aborts first: then `stop` is called to end it, and it counts as
 *  stopped at once, however long it takes to end. */
export function untilStopped<T>(work: Promise<T>, signal: AbortSignal | undefined, stop: () => void): Promise<T> {
  return new Promise((resolve, reject) => {
    const abort = () => { stop(); reject(new Error('stopped')) }
    signal?.addEventListener('abort', abort, { once: true })
    void work.then(resolve, reject).finally(() => signal?.removeEventListener('abort', abort))
    if (signal?.aborted) abort()
  })
}
/** What Rust returns for a prepared operation. `before`/`after` are for the person's card only. */
export interface Prepared { id: string | null; status: 'ready' | 'not_found' | 'ambiguous'; before: string | null; after: string | null; sensitive: boolean }
export type Approval =
  | { kind: 'read'; path: string }
  | { kind: 'edit'; path: string; before: string; after: string; sensitive?: boolean; status?: Prepared['status'] }
  | { kind: 'command'; command: string; mentionsSensitive?: boolean }

/** Everything the chat shows while a reply is being written. */
export interface Events {
  text: (delta: string) => void
  thinking: (delta: string) => void
  tool: (call: { id: string; name: string; summary: string; state: 'running' | 'done' | 'declined' | 'failed'; detail?: string }) => void
  /** Why the reply ended before it was finished, for the person (the conversation can go on). */
  note: (text: string) => void
}

/** How many times one message may go back to the model with tool results. */
const MAX_STEPS = { claude: 24, others: 16 }
const stepLimitNote = (steps: number) => `The assistant stopped here because it reached its limit of ${steps} steps for one message. Send “continue” to let it go on.`
const cutOffNote = (name: string) => `This reply is incomplete: the connection to ${name} dropped before it was finished. Send “continue”, or ask again.`
const LENGTH_NOTE = 'This reply is incomplete: it reached the model’s length limit. Send “continue” for the rest.'
/** Stands in the history for a reply that was cut off before it said anything. */
const NOTHING_SAID = '(The reply was cut off.)'

const isAbort = (error: unknown) => error instanceof Error && error.name === 'AbortError'
/** A request that never got an answer, in words. The browser's own ("Failed to fetch") name neither
 *  the cause nor the provider. */
function unreachable(name: string, error: unknown) {
  if (isAbort(error)) return error
  const message = error instanceof Error ? error.message : String(error)
  if (error instanceof TypeError || message.startsWith('Couldn\'t reach the provider')) return new Error(`Couldn’t reach ${name}. Check your internet connection and try again.`)
  if (message === 'The provider didn\'t answer in time.') return new Error(`${name} didn’t answer in time. Try again in a moment.`)
  return error
}
/** "OpenAI answered 500", with the provider's own detail if it gave one, and what to do about it. */
function answered(name: string, status: number, suffix = '') {
  const said = `${name} answered ${status}${suffix}`.replace(/\.$/, '')
  if (status >= 500) return new Error(`${said}. That is a problem at ${name}, not in Still. Try again in a moment.`)
  if (status === 404) return new Error(`${said}. The model may not be available to you. Choose another in Settings → AI.`)
  return new Error(suffix ? said : `${said}. It didn’t accept the request. Try a new chat, or another model in Settings → AI.`)
}

/** The lines of a streamed answer, the last one included when no line break follows it. A connection
 *  that drops ends the lines; whoever reads them knows the answer's end mark is missing. */
async function* streamedLines(body: ReadableStream<Uint8Array>, signal: AbortSignal) {
  const reader = body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  try {
    for (;;) {
      let part
      try { part = await reader.read() } catch (error) {
        if (signal.aborted || isAbort(error)) throw error
        break
      }
      if (part.done) break
      buffer += decoder.decode(part.value, { stream: true })
      const lines = buffer.split('\n')
      buffer = lines.pop()!
      for (const line of lines) yield line.trim()
    }
    if (buffer.trim()) yield buffer.trim()
  } finally { void reader.cancel().catch(() => {}) }
}

// The Anthropic SDK is large, so it loads the first time Claude is asked rather than with the app.
let sdk: typeof import('@anthropic-ai/sdk') | null = null
async function anthropicClient() { sdk ??= await import('@anthropic-ai/sdk'); return sdk.default }

/** The page's own fetch (the HTTP plugin on desktop), now only for Ollama on this computer: it never
 *  carries a provider key. Provider requests use `providerFetch`. */
export const fetchForAi: typeof fetch = desktop ? (appFetch as typeof fetch) : fetch.bind(window)

// ---- Provider requests (Step 9) ------------------------------------------------------
// On desktop every request to an AI provider (and GitHub's pull-request API) goes through Rust:
// Rust checks the address, method and headers, follows only allowed redirects, adds the saved key
// itself and streams the answer back. The page never holds a key. What it gets is an ordinary
// `Response`, so the SDK, the stream parsers and every error message work as before.

/** Where a request goes. Rust has a fixed list of hosts (and, for github-api, operations) for each. */
export type RemoteId = 'anthropic' | 'openai' | 'gemini' | 'deepseek' | 'kimi' | 'github-models' | 'github-api'
/** The saved key each remote uses in the browser preview. Pull requests ('github-api') use only the
 *  GitHub account git is signed in to (desktop, read by Rust), never the GitHub Models token. */
const savedKeyOf: Record<RemoteId, KeyedProvider | null> = { anthropic: 'anthropic', openai: 'openai', gemini: 'gemini', deepseek: 'deepseek', kimi: 'kimi', 'github-models': 'github', 'github-api': null }
/** The remote a chat provider talks to (GitHub Models for the "github" provider). */
export const remoteFor = (provider: KeyedProvider): RemoteId => provider === 'github' ? 'github-models' : provider
/** What the Anthropic SDK is given instead of a key: Rust replaces whatever the page sends. */
const KEY_ADDED_BY_STILL = 'key-added-by-still'
/** Rust's answer for a cancelled request; it becomes an AbortError, as fetch does. */
const CANCELLED = 'STILL_REQUEST_CANCELLED'
const abortError = () => new DOMException('The request was cancelled.', 'AbortError')

function requestUrl(input: RequestInfo | URL) { return typeof input === 'string' ? input : input instanceof URL ? input.href : input.url }
/** Request bodies are text (JSON); bytes must be valid UTF-8. */
function requestBody(body: BodyInit | null | undefined): string | null {
  if (body == null) return null
  if (typeof body === 'string') return body
  if (body instanceof URLSearchParams) return body.toString()
  if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return new TextDecoder('utf-8', { fatal: true }).decode(body)
  throw new Error('This kind of request body isn\'t supported.')
}

/** The most of a provider's error response (any status outside 200–299) that Still reads: 32 KiB.
 *  Real error bodies are well under this (a few hundred bytes to a few KB); at most 2 KB of the
 *  message is shown anyway (see safeDetail). Past this, reading stops and the request is cancelled. */
export const MAX_ERROR_BODY = 32 * 1024
const TOO_LARGE = 'ErrorBodyTooLarge'
/** The fixed error for an oversized error body. Its message is safe to show: it quotes nothing. */
function tooLargeError() {
  const error = new Error('The provider\'s error response was too large to show.')
  error.name = TOO_LARGE
  return error
}

/** A `fetch` for one remote. Desktop: through Rust (see above), with the body pulled one chunk at a
 *  time, so the page only gets what it reads; aborting cancels the request in Rust at any stage.
 *  Browser preview: the page's own fetch with the key from session storage, which has none of the
 *  desktop app's protection (it is for trying the interface, not for real keys). */
export function providerFetch(remote: RemoteId): typeof fetch {
  if (!desktop) {
    return (input, init = {}) => {
      const saved = savedKeyOf[remote]
      const key = saved ? sessionStorage.getItem('still.' + saved + '-key') : null
      const headers = new Headers(init.headers)
      headers.delete('authorization'); headers.delete('x-api-key')
      if (key) headers.set('authorization', 'Bearer ' + key)
      return fetch(input, { ...init, headers })
    }
  }
  return async (input, init = {}) => {
    const request = input instanceof Request ? input : null
    const signal = init.signal ?? request?.signal ?? undefined
    if (signal?.aborted) throw abortError()
    const id = crypto.randomUUID()
    let open = true
    const cancel = () => { if (open) { open = false; void invoke('ai_fetch_cancel', { id }).catch(() => {}) } }
    const settled = () => { open = false; signal?.removeEventListener('abort', cancel) }
    signal?.addEventListener('abort', cancel, { once: true })
    const failure = (error: unknown) => signal?.aborted || String(error) === CANCELLED ? abortError() : error instanceof Error ? error : new Error(String(error))
    let head: { status: number; statusText: string; headers: [string, string][] }
    try {
      head = await invoke('ai_fetch_start', {
        id, provider: remote, method: init.method ?? request?.method ?? 'GET', url: requestUrl(input),
        headers: [...new Headers(init.headers ?? request?.headers).entries()], body: requestBody(init.body),
      })
    } catch (error) { settled(); throw failure(error) }
    // Aborted while the start was finishing: the answer arrived anyway, so cancel it in Rust. Sent
    // even if the abort already sent a cancel, which may have reached Rust before the request did.
    if (signal?.aborted) { open = false; void invoke('ai_fetch_cancel', { id }).catch(() => {}); settled(); throw abortError() }
    if ([101, 204, 205, 304].includes(head.status)) {
      cancel(); settled()
      return new Response(null, { status: head.status, statusText: head.statusText, headers: head.headers })
    }
    // An error response (any status outside 200–299) is read only up to MAX_ERROR_BODY bytes, whatever
    // Content-Length says: past it, the request is cancelled in Rust, the chunk that crossed the limit
    // is dropped, and the body fails with a fixed error instead of ending (so nothing parses a cut-off
    // fragment as a whole answer). Successful responses stream as before.
    const limited = head.status < 200 || head.status > 299
    let received = 0
    const body = new ReadableStream<Uint8Array>({
      async pull(controller) {
        try {
          const chunk = new Uint8Array(await invoke<ArrayBuffer>('ai_fetch_read', { id }))
          if (chunk.byteLength === 0) { settled(); controller.close(); return }
          if (limited && (received += chunk.byteLength) > MAX_ERROR_BODY) { cancel(); settled(); controller.error(tooLargeError()); return }
          controller.enqueue(chunk)
        } catch (error) { settled(); controller.error(failure(error)) }
      },
      cancel() { cancel(); settled() },
    })
    return new Response(body, { status: head.status, statusText: head.statusText, headers: head.headers })
  }
}

// ---- Tools ---------------------------------------------------------------------------

/** Paths come from the model, so they are checked: relative, inside the project, no "..". */
function safePath(value: unknown) {
  if (typeof value !== 'string' || !value.trim()) throw new Error('A file path is required.')
  const path = value.trim().replace(/\\/g, '/').replace(/^\.\//, '')
  if (path.startsWith('/') || /^[a-z]:/i.test(path) || path.split('/').some(part => part === '..' || part === '')) throw new Error('Use a path inside the project, like src/app.py.')
  return path
}
const text = (value: unknown, name: string) => { if (typeof value !== 'string') throw new Error(`"${name}" must be text.`); return value }
const lines = (body: string, from?: unknown, to?: unknown) => {
  const all = body.split('\n')
  const start = typeof from === 'number' ? Math.max(1, Math.floor(from)) : 1
  const end = typeof to === 'number' ? Math.min(all.length, Math.floor(to)) : Math.min(all.length, start + 799)
  return all.slice(start - 1, end).map((line, index) => `${start + index}\t${line}`).join('\n') + (end < all.length ? `\n… (${all.length - end} more lines; ask for a later range)` : '')
}

/** Whether Rust says a file may hold secrets. If it can't be asked, the answer is yes. */
async function isSensitive(host: AgentHost, path: string) {
  try { return (await host.check(path)).sensitive } catch { return true }
}

/** The one answer the model gets for a sensitive edit or write that didn't happen, whatever the reason
 *  (the person rejected it, the text didn't match, the file changed): no hint about the contents. */
export const NOT_APPLIED = 'DECLINED: The change was not applied.'
/** A save that may have changed the file but didn't finish cleanly (details go to the person only). */
export const NOT_CLEAN = 'DECLINED: The save didn’t finish cleanly; the person has been told what happened.'
/** What the model is told after an ordinary edit or write. */
const written = (path: string, outcome: 'saved' | 'unsaved') => outcome === 'unsaved'
  ? 'The change to ' + path + ' is in the editor but not saved, because it builds on text the person hasn’t saved yet. The file on disk is unchanged until they save it.'
  : 'Saved ' + path + '.'
/** Always added to search results: never a count, so a search can't reveal what a protected file holds. */
export const PROTECTED_NOTE = '(Protected files, like .env and private keys, are never searched.)'

/** What a tool run knows about its call, and what it reports back to the provider loop. */
export interface ToolContext {
  id: string
  /** Whether the result can be found again later (for removing it from the history). */
  traceable: boolean
  /** Set by an approved sensitive read: the provider loop registers it with the Redactor. */
  approved?: { path: string; contents: string }
  /** A note for the person only (never sent to the model). */
  detail?: string
  /** Set when a save may have changed the file without finishing cleanly. */
  notClean?: boolean
}

interface ToolSpec { name: string; description: string; schema: { type: 'object'; properties: Record<string, object>; required?: string[] }; changes: boolean; run: (input: Record<string, unknown>, host: AgentHost, context: ToolContext) => Promise<string> }

/** An approved operation on a sensitive file: prepare, ask, then carry out once. */
async function approved(host: AgentHost, prepared: Prepared, request: Approval, context: ToolContext) {
  const ok = await host.approve(request)
  if (!ok || !prepared.id || prepared.status !== 'ready') {
    if (prepared.id) await host.drop(prepared.id).catch(() => {})
    return null
  }
  try { return await host.commit(prepared.id) } catch (error) {
    context.detail = error instanceof Error ? error.message : String(error)
    // The contents may already have changed (a save that didn't finish cleanly): don't say "not applied".
    context.notClean = /^The save (didn't finish cleanly|may not have finished)/.test(context.detail)
    return null
  }
}

const toolSpecs: ToolSpec[] = [
  {
    name: 'list_files', changes: false,
    description: 'List every file in the open project (paths relative to the project root). Call this first when you need to find where something lives. In a large project the list is cut and says so: pass a folder to list only what is in it.',
    schema: { type: 'object', properties: { folder: { type: 'string', description: 'Only list files in this folder (path relative to the project root)' } } },
    run: async (input, host) => {
      const { files, more } = await host.listFiles()
      const folder = typeof input.folder === 'string' ? input.folder.replace(/^(\.?\/)+|\/+$/g, '').replace(/^\.$/, '') : ''
      const inside = folder ? files.filter(path => path.startsWith(folder + '/')) : files
      const left = inside.length - 3000
      return [...inside.slice(0, 3000),
        ...(left > 0 ? [`… and ${left} more${more ? ' or above' : ''}. This list is not complete: pass a folder to see the files in it, or use search_project.`]
          : more ? ['… The project has more files than Still lists, so some may be missing here. Use search_project to find others.'] : [])].join('\n')
    },
  },
  {
    name: 'read_file', changes: false,
    description: 'Read a file from the project, with line numbers. Call this before changing a file, and whenever the answer depends on code you have not seen. Optionally pass a line range for long files. Files that may hold secrets (like .env) need the person\'s approval each time.',
    schema: { type: 'object', properties: { path: { type: 'string', description: 'Path relative to the project root' }, start_line: { type: 'integer' }, end_line: { type: 'integer' } }, required: ['path'] },
    run: async (input, host, context) => {
      const path = safePath(input.path)
      if (!await isSensitive(host, path)) return lines(await host.read(path), input.start_line, input.end_line)
      // Approved contents must be removable from the history afterwards, so an untraceable call is refused.
      if (!context.traceable) throw new Error('This file may hold secrets and can’t be read in this step.')
      const prepared = await host.prepare('read', path)
      const done = await approved(host, prepared, { kind: 'read', path }, context)
      if (!done || typeof done.contents !== 'string') return 'DECLINED: The person did not allow reading ' + path + '.'
      context.approved = { path, contents: done.contents }
      return lines(done.contents, input.start_line, input.end_line)
    },
  },
  {
    name: 'search_project', changes: false,
    description: 'Search all project files for text (case-insensitive). Call this to find where a function, class or string is used. Files that may hold secrets are never searched.',
    schema: { type: 'object', properties: { query: { type: 'string' } }, required: ['query'] },
    run: async (input, host) => (await host.search(text(input.query, 'query'))) + '\n' + PROTECTED_NOTE,
  },
  {
    name: 'open_in_editor', changes: false,
    description: 'Open a file in the editor for the person, optionally at a line. Use it to show them the code you are talking about.',
    schema: { type: 'object', properties: { path: { type: 'string' }, line: { type: 'integer' } }, required: ['path'] },
    run: async (input, host) => { host.open(safePath(input.path), typeof input.line === 'number' ? input.line : undefined); return 'Opened.' },
  },
  {
    name: 'edit_file', changes: true,
    description: 'Change part of an existing file by replacing one exact piece of text with new text. old_text must match the file exactly once (read the file first). The person sees the change and approves it before it is saved.',
    schema: { type: 'object', properties: { path: { type: 'string' }, old_text: { type: 'string', description: 'Exact text to replace, unique in the file' }, new_text: { type: 'string' } }, required: ['path', 'old_text', 'new_text'] },
    run: async (input, host, context) => {
      const path = safePath(input.path), oldText = text(input.old_text, 'old_text'), newText = text(input.new_text, 'new_text')
      if (await isSensitive(host, path)) {
        // Rust reads the file and works out the change for the person's card; the model only ever
        // learns "Saved" or NOT_APPLIED, never whether its text matched.
        const prepared = await host.prepare('edit', path, { oldText, newText })
        const before = prepared.before ?? ''
        const done = await approved(host, prepared, { kind: 'edit', path, before, after: prepared.after ?? before, sensitive: true, status: prepared.status }, context)
        if (!done) return context.notClean ? NOT_CLEAN : NOT_APPLIED
        host.wrote(path, before, prepared.after ?? before)
        return 'Saved ' + path + '.'
      }
      const before = await host.read(path)
      const count = before.split(oldText).length - 1
      if (!oldText || count === 0) throw new Error('old_text was not found in ' + path + '. Read the file again and copy the text exactly.')
      if (count > 1) throw new Error('old_text appears ' + count + ' times in ' + path + '. Include more surrounding lines so it is unique.')
      const after = before.replace(oldText, () => newText)
      if (!await host.approve({ kind: 'edit', path, before, after })) return 'DECLINED: The person did not apply this change.'
      return written(path, await host.write(path, after, before))
    },
  },
  {
    name: 'write_file', changes: true,
    description: 'Create a new file, or replace a whole file, with the given contents. Prefer edit_file for small changes to existing files. The person approves it before it is saved.',
    schema: { type: 'object', properties: { path: { type: 'string' }, contents: { type: 'string' } }, required: ['path', 'contents'] },
    run: async (input, host, context) => {
      const path = safePath(input.path), contents = text(input.contents, 'contents')
      if (await isSensitive(host, path)) {
        const prepared = await host.prepare('write', path, { contents })
        const before = prepared.before ?? ''
        const done = await approved(host, prepared, { kind: 'edit', path, before, after: prepared.after ?? contents, sensitive: true, status: prepared.status }, context)
        if (!done) return context.notClean ? NOT_CLEAN : NOT_APPLIED
        host.wrote(path, before, prepared.after ?? contents)
        return 'Saved ' + path + '.'
      }
      const before = await host.read(path).catch(() => '')
      if (!await host.approve({ kind: 'edit', path, before, after: contents })) return 'DECLINED: The person did not save this file.'
      return written(path, await host.write(path, contents, before))
    },
  },
  {
    name: 'run_command', changes: true,
    description: 'Run a shell command in the project folder and get its output, for example to run tests, install a package or check a build. The person approves each command first. Avoid long-running servers.',
    schema: { type: 'object', properties: { command: { type: 'string' } }, required: ['command'] },
    run: async (input, host) => {
      const command = text(input.command, 'command').trim()
      if (!command) throw new Error('The command is empty.')
      // Only a warning on the card (the approval is the gate): does the command name a protected file?
      const mentionsSensitive = command.split(/[\s'"`;|&<>()=]+/).some(word => word && sensitiveHint(word))
      if (!await host.approve({ kind: 'command', command, mentionsSensitive })) return 'DECLINED: The person chose not to run this command.'
      return host.run(command)
    },
  },
]

function summary(name: string, input: Record<string, unknown>) {
  const path = typeof input.path === 'string' ? input.path : ''
  switch (name) {
    case 'list_files': return 'Listed the project files'
    case 'read_file': return 'Read ' + path
    case 'search_project': return 'Searched for “' + String(input.query ?? '') + '”'
    case 'open_in_editor': return 'Opened ' + path
    case 'edit_file': return 'Edit ' + path
    case 'write_file': return 'Write ' + path
    case 'run_command': return 'Run ' + String(input.command ?? '')
    default: return name
  }
}

function systemPrompt(host: AgentHost, mode: Mode) {
  return [
    'You are the assistant inside Still, a calm desktop code editor. You help the person with the project that is open.',
    `The project is at ${host.remote ? 'a folder on a server reached over SSH: ' : ''}${host.root}. Paths you use are relative to it.`,
    mode === 'agent'
      ? 'You can read, search, edit files and run commands with your tools. Read files before changing them, make focused changes, and say briefly what you changed and why. Every edit and command is shown to the person for approval; if they decline, accept it and suggest another way.'
      : 'You can read and search the project but not change it. When a change would help, show it as a short code block and say which file it belongs in.',
    'Files that may hold secrets (like .env and private keys) are protected: reading or changing one needs the person\'s approval each time, and they are never searched. Don\'t repeat secret values back.',
    'Keep answers short and concrete. Use Markdown code blocks with a language for code.',
  ].join('\n')
}

/** The open file, for the next message. Checked through Rust every time it's prepared: anything
 *  sensitive, ever sensitive in this tab, or not verifiable is withheld (name only). */
async function contextNote(host: AgentHost) {
  const file = host.activeFile
  if (!file) return ''
  // Rust is asked every time, even for a tab already known to be sensitive (which stays withheld).
  const sensitiveNow = await isSensitive(host, file.path)
  const withheld = file.everSensitive || sensitiveNow
  if (withheld) return `\n\n(Open file in the editor: ${file.path}. Its contents are withheld because it may hold secrets.)`
  const selected = file.selection ? `\nThe person has selected this part of it:\n\`\`\`\n${file.selection.slice(0, 8000)}\n\`\`\`` : ''
  const body = file.text.length < 24000 ? `\nCurrent contents:\n\`\`\`\n${file.text}\n\`\`\`` : ''
  return `\n\n(Open file in the editor: ${file.path}.${selected}${body})`
}

/** Runs one tool call for any provider, reporting it to the chat. */
async function runTool(spec: ToolSpec, input: Record<string, unknown>, host: AgentHost, events: Events, context: ToolContext) {
  events.tool({ id: context.id, name: spec.name, summary: summary(spec.name, input), state: 'running' })
  try {
    const result = await spec.run(input, host, context)
    events.tool({ id: context.id, name: spec.name, summary: summary(spec.name, input), state: result.startsWith('DECLINED') ? 'declined' : 'done', detail: context.detail })
    return result
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error)
    events.tool({ id: context.id, name: spec.name, summary: summary(spec.name, input), state: 'failed', detail: message })
    return 'Error: ' + message
  }
}

// ---- Keeping approved secrets out of later requests ---------------------------------------
//
// An approved sensitive read is sent to the provider once: in the request right after that tool call
// (a retry of that same request counts as the same delivery). After the provider has answered it,
// every later request has the result replaced by a placeholder, and every text field has exact copies
// of the file's lines (and of values after "=" or ":") of 8 or more characters replaced, raw and
// JSON-escaped. Stored history gets the same treatment. This is a partial mitigation: paraphrases,
// short values, partial quotes and encoded copies can remain, and the provider already received the
// contents once. One exception: while Claude is still in a tool loop, Anthropic requires that loop's
// signed thinking blocks back unchanged, so those go back to Anthropic as Anthropic wrote them, and
// are dropped as soon as the loop ends.

type ResultKey = string | object

export class Redactor {
  private secrets: string[] = []
  private results = new Map<ResultKey, string>()
  private delivered = new Set<ResultKey>()

  /** Remembers an approved sensitive read, identified by its tool call id (or its message, for Ollama). */
  approve(key: ResultKey, path: string, contents: string) {
    this.results.set(key, path)
    const found = new Set(this.secrets)
    for (const raw of contents.split('\n')) {
      const line = raw.trim()
      const candidates = [line]
      const at = line.search(/[=:]/)
      if (at >= 0) candidates.push(line.slice(at + 1).trim().replace(/^(['"])(.*)\1,?$/, '$2'))
      for (const value of candidates) {
        if (value.length < 8) continue
        found.add(value)
        const escaped = JSON.stringify(value).slice(1, -1)
        if (escaped !== value) found.add(escaped)
      }
    }
    this.secrets = [...found].sort((a, b) => b.length - a.length)
  }

  get active() { return this.results.size > 0 }
  has(key: ResultKey) { return this.results.has(key) }
  pending(key: ResultKey) { return this.results.has(key) && !this.delivered.has(key) }
  placeholder(key: ResultKey) { return `[contents of ${this.results.get(key) ?? 'a protected file'} removed after use]` }
  markDelivered(keys: ResultKey[]) { for (const key of keys) this.delivered.add(key) }
  clear() { this.secrets = []; this.results.clear(); this.delivered.clear() }

  scrubText(value: string) {
    let out = value
    for (const secret of this.secrets) if (out.includes(secret)) out = out.split(secret).join('[removed]')
    return out
  }

  /** A copy of `value` with exact copies replaced in every string inside it. */
  scrub<T>(value: T): T {
    if (typeof value === 'string') return this.scrubText(value) as T
    if (Array.isArray(value)) return value.map(item => this.scrub(item)) as T
    if (value && typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, this.scrub(item)])) as T
    return value
  }
}

type ClaudeBlock = { type: string; tool_use_id?: string; [key: string]: unknown }

/** Claude history for a request ('request': results not yet delivered pass through once; the tool loop
 *  in progress keeps its signed thinking unchanged) or for storing ('store': everything removed). */
export function redactClaude(redactor: Redactor, messages: ClaudeHistory, mode: 'request' | 'store') {
  const carried: string[] = []
  if (!redactor.active) return { messages, carried }
  // The tool loop in progress: assistant messages after the last message the person wrote.
  let loopStart = messages.length
  if (mode === 'request') {
    for (let index = messages.length - 1; index >= 0; index--) {
      const message = messages[index]
      const content = message.content as string | ClaudeBlock[]
      if (message.role === 'user' && (typeof content === 'string' || content.some(block => block.type !== 'tool_result'))) { loopStart = index + 1; break }
    }
  }
  const out = messages.map((message, index) => {
    const content = message.content as string | ClaudeBlock[]
    if (typeof content === 'string') return { ...message, content: redactor.scrubText(content) }
    const blocks: ClaudeBlock[] = []
    for (const block of content) {
      if (block.type === 'thinking' || block.type === 'redacted_thinking') {
        if (message.role === 'assistant' && index >= loopStart) blocks.push(block)
        continue
      }
      if (block.type === 'tool_result' && block.tool_use_id && redactor.has(block.tool_use_id)) {
        if (mode === 'request' && redactor.pending(block.tool_use_id)) { blocks.push(block); carried.push(block.tool_use_id) }
        else blocks.push({ ...block, content: redactor.placeholder(block.tool_use_id) })
        continue
      }
      blocks.push(redactor.scrub(block))
    }
    if (!blocks.length) blocks.push({ type: 'text', text: '(removed)' })
    return { ...message, content: blocks }
  }) as ClaudeHistory
  return { messages: out, carried }
}

/** OpenAI-compatible history, the same way (tool results are found by tool_call_id). Thinking that only the
 *  provider can read may repeat what a file held, so it is kept only for the tool loop in progress. */
export function redactCompat(redactor: Redactor, messages: ChatMessage[], mode: 'request' | 'store') {
  const carried: string[] = []
  if (!redactor.active) return { messages, carried }
  const loopStart = mode === 'request' ? messages.map(message => message.role).lastIndexOf('user') : messages.length
  const out = messages.map((message, index) => {
    const key = message.role === 'tool' ? message.tool_call_id : undefined
    if (key && redactor.has(key)) {
      if (mode === 'request' && redactor.pending(key)) { carried.push(key); return message }
      return { ...message, content: redactor.placeholder(key) }
    }
    if (index > loopStart) return redactor.scrub(message)
    return redactor.scrub({ ...message, output: undefined, tool_calls: message.tool_calls?.map(call => ({ ...call, extra_content: undefined })) })
  })
  return { messages: out, carried }
}

/** Ollama history, the same way (tool results are found by their message object). */
export function redactOllama(redactor: Redactor, messages: OllamaMessage[], mode: 'request' | 'store') {
  const carried: object[] = []
  if (!redactor.active) return { messages, carried }
  const out = messages.map(message => {
    if (redactor.has(message)) {
      if (mode === 'request' && redactor.pending(message)) { carried.push(message); return message }
      return { ...message, content: redactor.placeholder(message) }
    }
    return redactor.scrub(message)
  })
  return { messages: out, carried }
}

/** The fetch Claude's SDK uses: every request (tool-loop steps and retries included) is redacted first. */
function redactingFetch(redactor: Redactor, send: typeof fetch): typeof fetch {
  return async (input, init) => {
    if (init && typeof init.body === 'string' && redactor.active) {
      const body = JSON.parse(init.body) as { messages?: ClaudeHistory }
      let carried: string[] = []
      if (Array.isArray(body.messages)) ({ messages: body.messages, carried } = redactClaude(redactor, body.messages, 'request'))
      const headers = new Headers(init.headers)
      headers.delete('content-length')
      const response = await send(input, { ...init, headers, body: JSON.stringify(body) })
      if (response.ok) redactor.markDelivered(carried)
      return response
    }
    return send(input, init)
  }
}

// ---- Claude --------------------------------------------------------------------------

export type ClaudeHistory = Anthropic.Beta.BetaMessageParam[]

/** One reply from Claude, with tools. Returns the updated conversation. */
export async function askClaude(options: { settings: AiSettings; mode: Mode; history: ClaudeHistory; prompt: string; host: AgentHost; events: Events; signal: AbortSignal; redactor: Redactor }): Promise<ClaudeHistory> {
  const { settings, host, events, redactor } = options
  const Client = await anthropicClient()
  const { betaTool } = await import('@anthropic-ai/sdk/helpers/beta/json-schema')
  const client = new Client({ apiKey: KEY_ADDED_BY_STILL, dangerouslyAllowBrowser: true, fetch: redactingFetch(redactor, providerFetch('anthropic')) })
  const specs = toolSpecs.filter(spec => options.mode === 'agent' || !spec.changes)
  const tools = specs.map(spec => betaTool({
    name: spec.name,
    description: spec.description,
    inputSchema: spec.schema,
    eager_input_streaming: true,
    run: async (raw: unknown, context) => {
      const toolUseId = context?.toolUseBlock?.id
      // Inputs stream in eagerly, so they are checked here before anything runs.
      const input = raw && typeof raw === 'object' && !Array.isArray(raw) ? raw as Record<string, unknown> : null
      if (!input || (spec.schema.required ?? []).some(key => !(key in input))) {
        return JSON.stringify({ INVALID_JSON: JSON.stringify(raw) })
      }
      const toolContext: ToolContext = { id: toolUseId ?? crypto.randomUUID(), traceable: Boolean(toolUseId) }
      const result = await runTool(spec, input, host, events, toolContext)
      // Before the SDK sends this result: delivered once, then removed from every later request.
      if (toolContext.approved && toolUseId) redactor.approve(toolUseId, toolContext.approved.path, toolContext.approved.contents)
      return result
    },
  }))
  const messages: ClaudeHistory = [...options.history, { role: 'user', content: options.prompt + await contextNote(host) }]
  const fallback = settings.model === 'claude-haiku-5-5' ? {} : { betas: ['server-side-fallback-2026-07-01'], fallbacks: 'default' as const }
  const runner = client.beta.messages.toolRunner({
    model: settings.model,
    max_tokens: 32000,
    system: [{ type: 'text', text: systemPrompt(host, options.mode), cache_control: { type: 'ephemeral' } }],
    thinking: { type: 'adaptive', display: 'summarized' },
    output_config: { effort: settings.effort },
    tools,
    messages,
    stream: true,
    thread: false,
    max_iterations: MAX_STEPS.claude,
    ...fallback,
  }, { signal: options.signal })

  let last: Anthropic.Beta.BetaMessage | null = null
  let wrote = false
  /** What the history keeps of a reply that ended early. */
  let ending: Anthropic.Beta.BetaContentBlockParam[] | null = null
  for await (const stream of runner) {
    let fresh = true, started = false, finished = false, said = ''
    try {
      for await (const event of stream) {
        started = true
        if (event.type === 'message_stop') finished = true
        if (event.type === 'content_block_delta') {
          // Text from separate steps starts on a new paragraph.
          if (event.delta.type === 'text_delta') { events.text((fresh && wrote ? '\n\n' : '') + event.delta.text); fresh = false; wrote = true; said += event.delta.text }
          else if (event.delta.type === 'thinking_delta') events.thinking(event.delta.thinking)
        }
      }
    } catch (error) {
      // Only a connection that dropped mid-reply is a cut-off; an error Anthropic reported is shown as one.
      if (options.signal.aborted || !started || (error instanceof Client.APIError && !(error instanceof Client.APIConnectionError))) throw error
    }
    if (options.signal.aborted) throw abortError()
    if (started && !finished) {
      // Its tool calls are never run, and neither they nor its unsigned thinking can be sent back.
      events.note(cutOffNote('Anthropic'))
      ending = [{ type: 'text', text: said.trim() ? said : NOTHING_SAID }]
      break
    }
    last = await stream.finalMessage()
    // A cut-off tool call could pass validation, and a refusal can end mid-call: stop instead of running either.
    if (last.stop_reason === 'max_tokens' && last.content.some(block => block.type === 'tool_use')) throw new Error('The reply was cut off in the middle of a tool call. Try asking for a smaller step.')
    if (last.stop_reason === 'max_tokens' || last.stop_reason === 'model_context_window_exceeded') events.note(LENGTH_NOTE)
    if (last.stop_reason === 'refusal') {
      events.text('\n\n(Claude declined to continue with this request.)')
      // A tool call without its result would make the next request fail.
      const kept = last.content.filter(block => block.type !== 'tool_use')
      ending = kept.length ? kept : [{ type: 'text', text: '(Declined.)' }]
      break
    }
  }
  if (!ending && (last?.stop_reason === 'tool_use' || last?.stop_reason === 'pause_turn')) events.note(stepLimitNote(MAX_STEPS.claude))
  const history = [...runner.params.messages] as ClaudeHistory
  if (ending) {
    if (history.at(-1)?.role === 'assistant') history.pop()
    history.push({ role: 'assistant', content: ending })
  }
  // Stored without approved contents, exact copies or this chat's thinking (see Redactor).
  return redactClaude(redactor, history, 'store').messages
}

/** A provider's own error text, made safe to show: some providers echo part of the key (DeepSeek:
 *  "Your api key: ****abcd is invalid"; OpenAI-style: "Incorrect API key provided: sk-…"), or the
 *  request's address, which can carry a key. Anything that looks like a credential, an address, an
 *  email or an opaque id is replaced, and the text is kept short.
 *
 *  The input is cut to MAX_DETAIL_INPUT characters before any pattern runs, and every pattern that
 *  could scan ahead from many starting points is anchored to the start of a run (a boundary
 *  character, captured and put back; no lookbehind, which older WebViews lack), so a huge or
 *  hostile error text can't freeze the page. */
export const MAX_DETAIL_INPUT = 2048
export function safeDetail(text: unknown): string {
  if (typeof text !== 'string') return ''
  let out = text.slice(0, MAX_DETAIL_INPUT).replace(/[\u0000-\u001f\u007f]+/g, ' ')
  const hide = '[hidden]'
  out = out
    .replace(/\bhttps?:\/\/\S+/gi, '[address]')
    .replace(/(^|[^\w.+-])[\w.+-]+@[\w-]+(?:\.[\w-]+)+/g, (_, before: string) => before + '[address]')
    .replace(/\bBearer\s+\S+/gi, 'Bearer ' + hide)
    .replace(/(^|[^\w-])eyJ[\w-]{5,}\.[\w-]{5,}(?:\.[\w-]+)?/g, (_, before: string) => before + hide)
    .replace(/(^|[^\w-])(?:sk|pk|rk)-[\w-]{4,}/gi, (_, before: string) => before + hide)
    .replace(/(^|\W)(?:ghp|gho|ghu|ghs|ghr|github_pat)_\w{4,}/g, (_, before: string) => before + hide)
    .replace(/(^|[^\w-])AIza[\w-]{6,}/g, (_, before: string) => before + hide)
    .replace(/(^|[^\w-])xox[abprs]-[\w-]+/gi, (_, before: string) => before + hide)
    // Masked fragments such as ****abcd or sk-****abcd.
    .replace(/(^|[^\w*-])[\w-]*\*{2,}[\w*-]*/g, (_, before: string) => before + hide)
    // A value after an ellipsis, as in "key ...abcd" or "…abcd" (prose like "wait... then" is kept).
    .replace(/(?:\.{3}|…)[\w-]{2,}/g, '…' + hide)
    // A value after "ending in" / "ends with": "Your API key ending in abcd".
    .replace(/\b(end(?:s|ing)?\s+(?:in|with))\s+["'`]?[^\s"'`,;)]+["'`]?/gi, (_, words: string) => words + ' ' + hide)
    // A quoted value after a word that names a credential: API key "abcd", token 'abcd'.
    .replace(/\b(keys?|tokens?|secrets?|passwords?|credentials?)\s*(["'`])[^"'`]{1,200}\2/gi, (_, word: string, quote: string) => word + ' ' + quote + hide + quote)
    // A value right after a word that names a credential: "api key: X", "token=X", "key provided: X".
    .replace(/\b(api[\s_-]?keys?|keys?|access[\s_-]?tokens?|tokens?|secrets?|passwords?|authorization|credentials?)((?:\s*(?:is|was|provided|given|used|:|=))+)\s*["'`]?(?!\[hidden\]|…\[hidden\])[^\s"'`,;)]+/gi, (_, word: string, joint: string) => word + joint + ' ' + hide)
    // Opaque ids and secrets: UUIDs, long runs without separators (keys, tokens, request ids) and
    // long base64-like strings with a digit. Model names (letters and digits split by - or /) stay readable.
    .replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi, hide)
    .replace(/[A-Za-z0-9_+=]{24,}/g, hide)
    .replace(/(^|[^A-Za-z0-9+/=])([A-Za-z0-9+/=]{40,})/g, (_, before: string, run: string) => before + (/\d/.test(run) ? hide : run))
    .replace(/\s+/g, ' ')
    .trim()
  return out.length > 200 ? out.slice(0, 199) + '…' : out
}

/** A short, readable reason for a failed request. */
export function explain(error: unknown) {
  const A = sdk?.default
  if (A) {
    if (error instanceof A.AuthenticationError) return 'Anthropic rejected the API key. Check it in Settings → AI.'
    if (error instanceof A.PermissionDeniedError) return 'This API key is not allowed to use that model.'
    if (error instanceof A.NotFoundError) return 'That model is not available to this API key.'
    if (error instanceof A.RateLimitError) return 'Rate limit reached. Wait a moment and try again.'
    // The SDK's own message is the status and the whole JSON answer; Anthropic's sentence is inside it.
    const detail = (failure: { error?: unknown; message: string }) => safeDetail((failure.error as { error?: { message?: unknown } } | undefined)?.error?.message) || safeDetail(failure.message)
    if (error instanceof A.APIUserAbortError) return 'Stopped.'
    if (error instanceof A.BadRequestError) return 'The request was not accepted: ' + detail(error)
    if (error instanceof A.APIConnectionError) return 'Couldn’t reach Anthropic. Check your internet connection and try again.'
    // An error in the middle of a reply has no status.
    if (error instanceof A.APIError && (error.status === 529 || error.type === 'overloaded_error')) return 'Anthropic is too busy right now. Wait a moment and try again.'
    if (error instanceof A.APIError) return answered('Anthropic', error.status ?? 500, ': ' + detail(error)).message
  }
  if (isAbort(error)) return 'Stopped.'
  if (error instanceof TypeError && /fetch|load failed|network/i.test(error.message)) return 'Couldn’t reach the AI provider. Check your internet connection and try again.'
  return error instanceof Error ? error.message : String(error)
}

// ---- Ollama --------------------------------------------------------------------------

export interface OllamaMessage { role: 'system' | 'user' | 'assistant' | 'tool'; content: string; tool_calls?: { function: { name: string; arguments: Record<string, unknown> } }[]; tool_name?: string }

export async function ollamaModels(url: string): Promise<string[]> {
  const response = await fetchForAi(url.replace(/\/$/, '') + '/api/tags')
  if (!response.ok) throw new Error('Ollama answered ' + response.status)
  const body = await response.json() as { models?: { name: string }[] }
  return (body.models ?? []).map(model => model.name)
}

/** One reply from a local Ollama model, with the same tools. Returns the updated conversation. */
export async function askOllama(options: { settings: AiSettings; mode: Mode; history: OllamaMessage[]; prompt: string; host: AgentHost; events: Events; signal: AbortSignal; redactor: Redactor }): Promise<OllamaMessage[]> {
  const { settings, host, events, redactor } = options
  if (!settings.ollamaModel) throw new Error('Choose an Ollama model in Settings → AI.')
  const specs = toolSpecs.filter(spec => options.mode === 'agent' || !spec.changes)
  const tools = specs.map(spec => ({ type: 'function', function: { name: spec.name, description: spec.description, parameters: spec.schema } }))
  const messages: OllamaMessage[] = options.history.length ? [...options.history] : [{ role: 'system', content: systemPrompt(host, options.mode) }]
  messages.push({ role: 'user', content: options.prompt + await contextNote(host) })
  for (let round = 0; round < MAX_STEPS.others; round++) {
    const outgoing = redactOllama(redactor, messages, 'request')
    const response = await fetchForAi(settings.ollamaUrl.replace(/\/$/, '') + '/api/chat', {
      method: 'POST', headers: { 'content-type': 'application/json' }, signal: options.signal,
      body: JSON.stringify({ model: settings.ollamaModel, messages: outgoing.messages, tools, stream: true }),
    }).catch(error => {
      if (options.signal.aborted || isAbort(error)) throw error
      throw new Error(`Couldn’t reach Ollama at ${settings.ollamaUrl}. Start Ollama, or check its address in Settings → AI.`)
    })
    if (!response.ok || !response.body) throw await ollamaError(settings.ollamaModel, response)
    redactor.markDelivered(outgoing.carried)
    let content = '', finished = false, tooLong = false
    const calls: NonNullable<OllamaMessage['tool_calls']> = []
    for await (const line of streamedLines(response.body, options.signal)) {
      let chunk: { message?: { content?: string; thinking?: string; tool_calls?: typeof calls }; error?: string; done?: boolean; done_reason?: string }
      try { chunk = JSON.parse(line) } catch { continue }
      if (chunk.error) throw new Error('Ollama reported a problem: ' + safeDetail(chunk.error))
      if (chunk.message?.thinking) events.thinking(chunk.message.thinking)
      if (chunk.message?.content) { events.text((!content && round > 0 ? '\n\n' : '') + chunk.message.content); content += chunk.message.content }
      if (chunk.message?.tool_calls) calls.push(...chunk.message.tool_calls)
      if (chunk.done) { finished = true; tooLong = chunk.done_reason === 'length' }
    }
    if (!finished) {
      // Whatever it was about to do is not done.
      events.note(cutOffNote('Ollama'))
      messages.push({ role: 'assistant', content: content || NOTHING_SAID })
      return redactOllama(redactor, messages, 'store').messages
    }
    if (tooLong && !calls.length) events.note(LENGTH_NOTE)
    messages.push({ role: 'assistant', content, tool_calls: calls.length ? calls : undefined })
    if (!calls.length) return redactOllama(redactor, messages, 'store').messages
    for (const call of calls) {
      const spec = specs.find(item => item.name === call.function.name)
      const input = call.function.arguments ?? {}
      if (!spec) { messages.push({ role: 'tool', tool_name: call.function.name, content: 'Error: no such tool.' }); continue }
      const toolContext: ToolContext = { id: crypto.randomUUID(), traceable: true }
      const result = await runTool(spec, input, host, events, toolContext)
      const message: OllamaMessage = { role: 'tool', tool_name: spec.name, content: result }
      messages.push(message)
      if (toolContext.approved) redactor.approve(message, toolContext.approved.path, toolContext.approved.contents)
    }
  }
  events.note(stepLimitNote(MAX_STEPS.others))
  return redactOllama(redactor, messages, 'store').messages
}

async function ollamaError(model: string, response: Response) {
  if (response.status === 404) {
    await discard(response)
    return new Error(`Ollama doesn’t have the model “${model}”. Get it with “ollama pull ${model}”, or choose another in Settings → AI.`)
  }
  const body = await readErrorBody(response)
  let detail = ''
  try { detail = 'text' in body ? safeDetail((JSON.parse(body.text) as { error?: unknown }).error) : '' } catch { /* not JSON */ }
  if (/does not support tools/i.test(detail)) return new Error(`The model “${model}” can’t use tools, which the assistant needs. Choose another in Settings → AI.`)
  return answered('Ollama', response.status, errorSuffix(body, detail, text => ': ' + text))
}

// ---- GitHub Models -------------------------------------------------------------------
// GitHub's model catalog (the models GitHub Copilot users reach) through its OpenAI-style
// inference API. A GitHub token with the "Models: read" permission is all it needs.

const githubApi = 'https://models.github.ai'
const githubHeaders = () => ({ accept: 'application/vnd.github+json', 'x-github-api-version': '2022-11-28', 'content-type': 'application/json' })

export interface GithubModel { id: string; name: string; publisher: string; tools: boolean }
export const githubFallbackModels: GithubModel[] = [
  { id: 'openai/gpt-4.1', name: 'GPT-4.1', publisher: 'OpenAI', tools: true },
  { id: 'openai/gpt-4.1-mini', name: 'GPT-4.1 mini', publisher: 'OpenAI', tools: true },
  { id: 'openai/gpt-4o', name: 'GPT-4o', publisher: 'OpenAI', tools: true },
  { id: 'openai/o4-mini', name: 'o4-mini', publisher: 'OpenAI', tools: true },
  { id: 'deepseek/DeepSeek-V3-0324', name: 'DeepSeek V3', publisher: 'DeepSeek', tools: false },
  { id: 'meta/Llama-4-Maverick-17B-128E-Instruct-FP8', name: 'Llama 4 Maverick', publisher: 'Meta', tools: false },
  { id: 'mistral-ai/Codestral-2501', name: 'Codestral', publisher: 'Mistral AI', tools: false },
]

/** What reading an error response's body gave: its text, or that it was too large or couldn't be read. */
export type ErrorBody = { text: string } | { tooLarge: true } | { failed: true }

/** Reads an error response's body, at most `limit` bytes, counting bytes as they arrive (never trusting
 *  Content-Length, and the same for chunked bodies). Past the limit it stops at once, cancels the rest
 *  and returns `tooLarge` (no partial text). Invalid UTF-8 becomes U+FFFD; an empty or missing body is
 *  ''. A read failure is `failed`; an abort is rethrown, so the caller stops as for any abort. */
export async function readErrorBody(response: Response, limit = MAX_ERROR_BODY): Promise<ErrorBody> {
  if (!response.body) return { text: '' }
  const reader = response.body.getReader()
  const chunks: Uint8Array[] = []
  let size = 0
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      if (size + value.byteLength > limit) {
        void reader.cancel().catch(() => {})
        return { tooLarge: true }
      }
      chunks.push(value)
      size += value.byteLength
    }
  } catch (error) {
    if (error instanceof Error && error.name === 'AbortError') throw error
    if (error instanceof Error && error.name === TOO_LARGE) return { tooLarge: true }
    return { failed: true }
  }
  const bytes = new Uint8Array(size)
  let at = 0
  for (const chunk of chunks) { bytes.set(chunk, at); at += chunk.byteLength }
  return { text: new TextDecoder('utf-8').decode(bytes) }
}

/** The safe detail of a provider's JSON error ({ error: { message } }, or an array of them). */
function errorDetail(body: ErrorBody): string {
  if (!('text' in body)) return ''
  try {
    const parsed = JSON.parse(body.text) as { error?: { message?: string } } | { error?: { message?: string } }[]
    return safeDetail((Array.isArray(parsed) ? parsed[0] : parsed)?.error?.message)
  } catch { return '' /* not JSON */ }
}

/** What to add to an error message: the provider's safe detail, or a note that its answer was too large. */
function errorSuffix(body: ErrorBody, detail: string, around: (text: string) => string) {
  if (detail) return around(detail)
  return 'tooLarge' in body ? ' (its error response was too large to show)' : ''
}

/** Drops a response body nobody will read, so Rust cancels the request at once. */
export async function discard(response: Response) {
  await response.body?.cancel().catch(() => {})
}

export async function githubModels(): Promise<GithubModel[]> {
  const response = await providerFetch('github-models')(githubApi + '/catalog/models', { headers: githubHeaders() }).catch(error => { throw unreachable('GitHub', error) })
  if (!response.ok) await discard(response)
  if (response.status === 401 || response.status === 403) throw new Error('GitHub rejected the token. It needs the “Models: read” permission.')
  if (!response.ok) throw answered('GitHub', response.status)
  const body = await response.json() as { id: string; name?: string; publisher?: string; capabilities?: string[]; supported_output_modalities?: string[] }[]
  return body.filter(model => !model.supported_output_modalities || model.supported_output_modalities.includes('text'))
    .map(model => ({ id: model.id, name: model.name ?? model.id, publisher: model.publisher ?? '', tools: (model.capabilities ?? []).includes('tool-calling') }))
}

/** The models an OpenAI-compatible provider offers the saved key (GET /models). */
export async function compatModels(provider: CompatibleProvider): Promise<string[]> {
  if (provider === 'github') return (await githubModels()).map(model => model.id)
  const response = await providerFetch(remoteFor(provider))(compatible[provider].base + '/models', { headers: compatHeaders(provider) }).catch(error => { throw unreachable(compatible[provider].label, error) })
  if (!response.ok) await discard(response)
  if (response.status === 401 || response.status === 403) throw new Error(compatible[provider].label + ' rejected the key.')
  if (!response.ok) throw answered(compatible[provider].label, response.status)
  const body = await response.json() as { data?: { id: string }[] }
  return (body.data ?? []).map(model => model.id.replace(/^models\//, '')).filter(id => !/embed|whisper|tts|dall-e|image|audio|moderation|realtime|transcribe|search/i.test(id)).sort()
}
/** No key here: Rust adds it. */
const compatHeaders = (provider: CompatibleProvider) => provider === 'github' ? githubHeaders() : { 'content-type': 'application/json' }
async function compatError(provider: CompatibleProvider, response: Response) {
  if (provider === 'github') return githubError(response)
  const name = compatible[provider].label
  // A rejected key: only our own words (providers' texts for this often quote part of the key), and
  // the body isn't read at all.
  if (response.status === 401 || response.status === 403) {
    await discard(response)
    return new Error(name + ' rejected the key. Check it in Settings → AI.')
  }
  const body = await readErrorBody(response)
  const detail = errorDetail(body)
  const inBrackets = (text: string) => ' (' + text + ')'
  if (response.status === 402) return new Error(name + ': the account has no credit left.' + errorSuffix(body, detail, inBrackets))
  if (response.status === 429) return new Error(name + ' rate limit reached. Wait a moment and try again.' + errorSuffix(body, detail, inBrackets))
  return answered(name, response.status, errorSuffix(body, detail, text => ': ' + text))
}

export interface ChatMessage {
  role: 'system' | 'user' | 'assistant' | 'tool'
  content: string | null
  reasoning_content?: string
  /** `extra_content` holds Gemini's thought signature. */
  tool_calls?: { id: string; type: 'function'; function: { name: string; arguments: string }; extra_content?: unknown }[]
  tool_call_id?: string
  /** OpenAI: everything the model put out, its encrypted thinking too, and the model that can read it. */
  output?: { model: string; items: unknown[] }
}

/** A request for OpenAI's Responses API: its current models can't use tools through chat completions. */
function responsesRequest(model: string, messages: ChatMessage[], specs: typeof toolSpecs) {
  const input = messages.flatMap((message): unknown[] => {
    if (message.role === 'system') return []
    if (message.role === 'tool') return [{ type: 'function_call_output', call_id: message.tool_call_id, output: message.content ?? '' }]
    if (message.output?.model === model) return message.output.items
    return [...(message.content ? [{ role: message.role, content: message.content }] : []),
      ...(message.tool_calls ?? []).map(call => ({ type: 'function_call', call_id: call.id, name: call.function.name, arguments: call.function.arguments }))]
  })
  return {
    model, input, instructions: messages.find(message => message.role === 'system')?.content ?? undefined, stream: true, store: false,
    ...(specs.length ? { tools: specs.map(spec => ({ type: 'function', name: spec.name, description: spec.description, parameters: spec.schema, strict: false })) } : {}),
  }
}

interface ResponsesEvent {
  type?: string
  delta?: string
  message?: string
  item?: { type?: string; status?: string; call_id?: string; name?: string; arguments?: string }
  response?: { error?: { message?: string } | null; incomplete_details?: { reason?: string } | null }
}

async function githubError(response: Response) {
  if (response.status === 401) {
    await discard(response)
    return new Error('GitHub rejected the token. Check it in Settings → AI.')
  }
  const body = await readErrorBody(response)
  const detail = errorDetail(body)
  const inBrackets = (text: string) => ' (' + text + ')'
  if (response.status === 403) return new Error('This GitHub token can’t use GitHub Models. Give it the “Models: read” permission.' + errorSuffix(body, detail, inBrackets))
  if (response.status === 429) return new Error('GitHub Models rate limit reached. Wait a moment, or pick a lighter model.' + errorSuffix(body, detail, inBrackets))
  return answered('GitHub Models', response.status, errorSuffix(body, detail, text => ': ' + text))
}

/** One reply from an OpenAI-compatible model (GitHub Models, OpenAI, Gemini, DeepSeek, Kimi), with tools
 *  when the model supports them. Returns the updated conversation. */
export async function askCompatible(options: { provider: CompatibleProvider; model: string; settings: AiSettings; mode: Mode; history: ChatMessage[]; prompt: string; host: AgentHost; events: Events; signal: AbortSignal; tools: boolean; redactor: Redactor }): Promise<ChatMessage[]> {
  const { host, events, provider, model, redactor } = options
  if (!model) throw new Error('Choose a ' + compatible[provider].label + ' model in Settings → AI.')
  const specs = options.tools ? toolSpecs.filter(spec => options.mode === 'agent' || !spec.changes) : []
  const tools = specs.map(spec => ({ type: 'function', function: { name: spec.name, description: spec.description, parameters: spec.schema } }))
  const messages: ChatMessage[] = options.history.length ? [...options.history] : [{ role: 'system', content: systemPrompt(host, options.mode) }]
  messages.push({ role: 'user', content: options.prompt + await contextNote(host) })
  const label = compatible[provider].label
  const openai = provider === 'openai'
  for (let round = 0; round < MAX_STEPS.others; round++) {
    const outgoing = redactCompat(redactor, messages, 'request')
    const response = await providerFetch(remoteFor(provider))(compatible[provider].base + (openai ? '/responses' : '/chat/completions'), {
      method: 'POST', headers: compatHeaders(provider), signal: options.signal,
      body: JSON.stringify(openai ? responsesRequest(model, outgoing.messages, specs) : { model, messages: outgoing.messages, stream: true, ...(tools.length ? { tools } : {}) }),
    }).catch(error => { throw unreachable(label, error) })
    if (!response.ok || !response.body) throw await compatError(provider, response)
    redactor.markDelivered(outgoing.carried)
    let content = '', reasoning = '', finished = false, tooLong = false
    const calls: { id: string; name: string; arguments: string; extra?: unknown }[] = []
    const items: unknown[] = []
    const failed = (message: string | undefined) => new Error(label + ' reported a problem: ' + (safeDetail(message) || 'it gave no details. Try again in a moment.'))
    const say = (text: string) => { events.text((!content && round > 0 ? '\n\n' : '') + text); content += text }
    for await (const line of streamedLines(response.body, options.signal)) {
      if (!line.startsWith('data:')) continue
      const data = line.slice(5).trim()
      if (data === '[DONE]') { finished = true; break }
      if (openai) {
        let event: ResponsesEvent
        try { event = JSON.parse(data) as ResponsesEvent } catch { continue }
        const { type, item } = event
        if (type === 'error' || type === 'response.failed') throw failed(event.message ?? event.response?.error?.message)
        if ((type === 'response.output_text.delta' || type === 'response.refusal.delta') && event.delta) say(event.delta)
        if (type === 'response.output_item.done' && item) {
          items.push(item)
          if (item.type === 'function_call' && item.status !== 'incomplete') calls.push({ id: item.call_id ?? '', name: item.name ?? '', arguments: item.arguments ?? '' })
        }
        if (type === 'response.completed') { finished = true; break }
        if (type === 'response.incomplete') { finished = true; tooLong = event.response?.incomplete_details?.reason === 'max_output_tokens'; items.length = 0; break }
        continue
      }
      let chunk: { choices?: { finish_reason?: string | null; delta?: { content?: string | null; reasoning_content?: string; tool_calls?: { index: number; id?: string; function?: { name?: string; arguments?: string }; extra_content?: unknown }[] } }[]; error?: { message?: string } }
      try { chunk = JSON.parse(data) } catch { continue }
      if (chunk.error) throw failed(chunk.error.message)
      const choice = chunk.choices?.[0]
      if (choice?.finish_reason) { finished = true; tooLong = choice.finish_reason === 'length' }
      const delta = choice?.delta
      if (!delta) continue
      if (delta.reasoning_content) { events.thinking(delta.reasoning_content); reasoning += delta.reasoning_content }
      if (delta.content) say(delta.content)
      for (const call of delta.tool_calls ?? []) {
        const slot = calls[call.index] ?? (calls[call.index] = { id: call.id ?? crypto.randomUUID(), name: '', arguments: '' })
        if (call.id) slot.id = call.id
        if (call.function?.name) slot.name += call.function.name
        if (call.function?.arguments) slot.arguments += call.function.arguments
        if (call.extra_content) slot.extra = call.extra_content
      }
    }
    // DeepSeek refuses the next request when a reply comes back without the thinking that went with it. Kimi
    // asks for the same. Gemini does so for the signature with a tool call, OpenAI for its encrypted thinking.
    const thought = provider === 'deepseek' || (provider === 'kimi' && reasoning) ? { reasoning_content: reasoning } : {}
    if (!finished) {
      // Whatever it was about to do is not done.
      events.note(cutOffNote(label))
      messages.push({ role: 'assistant', content: content || NOTHING_SAID, ...thought })
      return redactCompat(redactor, messages, 'store').messages
    }
    const made = calls.filter(Boolean)
    messages.push({ role: 'assistant', content: content || null, ...thought, ...(items.length ? { output: { model, items } } : {}), tool_calls: made.length ? made.map(call => ({ id: call.id, type: 'function', function: { name: call.name, arguments: call.arguments }, ...(call.extra ? { extra_content: call.extra } : {}) })) : undefined })
    if (!made.length) {
      if (tooLong) events.note(LENGTH_NOTE)
      return redactCompat(redactor, messages, 'store').messages
    }
    for (const call of made) {
      const spec = specs.find(item => item.name === call.name)
      let input: Record<string, unknown> = {}
      try { input = JSON.parse(call.arguments || '{}') } catch { messages.push({ role: 'tool', tool_call_id: call.id, content: 'Error: the arguments were not valid JSON.' }); continue }
      if (!spec) { messages.push({ role: 'tool', tool_call_id: call.id, content: 'Error: no such tool.' }); continue }
      const toolContext: ToolContext = { id: call.id, traceable: true }
      const result = await runTool(spec, input, host, events, toolContext)
      messages.push({ role: 'tool', tool_call_id: call.id, content: result })
      if (toolContext.approved) redactor.approve(call.id, toolContext.approved.path, toolContext.approved.contents)
    }
  }
  events.note(stepLimitNote(MAX_STEPS.others))
  return redactCompat(redactor, messages, 'store').messages
}

/** GitHub Models (kept for callers that still use the older name). */
export const askGithub = (options: { settings: AiSettings; mode: Mode; history: ChatMessage[]; prompt: string; host: AgentHost; events: Events; signal: AbortSignal; tools: boolean; redactor: Redactor }) =>
  askCompatible({ ...options, provider: 'github', model: options.settings.githubModel })

// ---- Inline suggestions (ghost text) -----------------------------------------------------

export interface CompleteSettings { provider: Provider; model: string; ollamaUrl: string; githubModel: string }

const completeSystem = 'You are the code completion engine inside a code editor. You are given a file with a <CURSOR> marker. Reply with ONLY the exact text to insert at the cursor: no explanation, no Markdown fences, and never repeat code that is already before or after the cursor. Continue naturally from where the person is typing; when they have just written a function or class signature, write the complete body. Match the file\'s indentation and style. If nothing useful fits, reply with an empty message.'

/** Cleans a model's suggestion: no fences, no echo of the text around the cursor. */
function tidySuggestion(raw: string, prefix: string, suffix: string) {
  let text = raw.replace(/^```[\w+-]*\n?/, '').replace(/\n?```\s*$/, '')
  text = text.replace(/<\/?CURSOR>/g, '')
  // Drop a repeated copy of the current line's start, which models sometimes include.
  const lineStart = prefix.slice(prefix.lastIndexOf('\n') + 1)
  if (lineStart.trim() && text.startsWith(lineStart)) text = text.slice(lineStart.length)
  // The editor has already indented the new line; don't indent the first line twice.
  else if (!lineStart.trim() && lineStart) { const lead = /^[ \t]*/.exec(text)![0]; text = text.slice(Math.min(lead.length, lineStart.length)) }
  // Stop where the suggestion runs into the code that already follows the cursor.
  const next = suffix.split('\n').find(line => line.trim())?.trim()
  if (next && next.length > 3) { const at = text.indexOf(next); if (at > 0) text = text.slice(0, at) }
  return text.replace(/\s+$/, '')
}

/** How long a suggestion may get, and as little thinking as the model allows. Thinking counts towards the limit. */
function suggestionLimits(provider: CompatibleProvider, model: string) {
  if (provider === 'openai') return { max_completion_tokens: 4000, ...(/^gpt-6.*-(luna|terra)/.test(model) ? { reasoning_effort: 'none' } : /^(gpt-[5-9]|o\d)/.test(model) ? { reasoning_effort: 'low' } : {}) }
  if (provider === 'gemini') return { max_tokens: 4000, reasoning_effort: /^gemini-2\.5-flash/.test(model) ? 'none' : 'low' }
  if (provider === 'kimi') return { max_completion_tokens: 4000, ...(/^kimi-k3/.test(model) ? { reasoning_effort: 'low' } : {}) }
  return { max_tokens: 400 }
}

/** Asks the chosen provider what to insert at the cursor. Returns '' when there's nothing to suggest. */
export async function suggestCode(options: { settings: CompleteSettings; hasKey: boolean; path: string; language: string; prefix: string; suffix: string; signal: AbortSignal }): Promise<string> {
  const { settings, prefix, suffix } = options
  const prompt = `File: ${options.path} (${options.language})\n<file>\n${prefix}<CURSOR>${suffix}\n</file>`
  if (settings.provider === 'ollama') {
    if (!settings.model) return ''
    // Fill-in-the-middle: coding models (qwen2.5-coder, codellama, starcoder2…) take the code after the cursor as `suffix`.
    const response = await fetchForAi(settings.ollamaUrl.replace(/\/$/, '') + '/api/generate', {
      method: 'POST', headers: { 'content-type': 'application/json' }, signal: options.signal,
      body: JSON.stringify({ model: settings.model, prompt: prefix, suffix, stream: false, options: { num_predict: 256, temperature: 0.2 } }),
    })
    if (!response.ok) return ''
    const body = await response.json() as { response?: string }
    return tidySuggestion(body.response ?? '', prefix, suffix)
  }
  if (!options.hasKey) return ''
  // DeepSeek can fill in the middle: the code after the caret goes along as `suffix`.
  if (settings.provider === 'deepseek') {
    const response = await providerFetch('deepseek')('https://api.deepseek.com/beta/completions', {
      method: 'POST', headers: compatHeaders('deepseek'), signal: options.signal,
      body: JSON.stringify({ model: currentModel('deepseek', settings.model) || compatible.deepseek.fast, prompt: prefix.slice(-12000), suffix: suffix.slice(0, 4000), max_tokens: 256, temperature: 0.2 }),
    })
    if (!response.ok) throw await compatError('deepseek', response)
    const body = await response.json() as { choices?: { text?: string }[] }
    return tidySuggestion(body.choices?.[0]?.text ?? '', prefix, suffix)
  }
  if (isCompatible(settings.provider)) {
    const provider = settings.provider
    const model = (provider === 'github' ? settings.githubModel : '') || currentModel(provider, settings.model) || compatible[provider].fast
    const response = await providerFetch(remoteFor(provider))(compatible[provider].base + '/chat/completions', {
      method: 'POST', headers: compatHeaders(provider), signal: options.signal,
      body: JSON.stringify({ model, ...suggestionLimits(provider, model), messages: [{ role: 'system', content: completeSystem }, { role: 'user', content: prompt }] }),
    })
    if (!response.ok) throw await compatError(provider, response)
    const body = await response.json() as { choices?: { message?: { content?: string } }[] }
    return tidySuggestion(body.choices?.[0]?.message?.content ?? '', prefix, suffix)
  }
  const Client = await anthropicClient()
  const client = new Client({ apiKey: KEY_ADDED_BY_STILL, dangerouslyAllowBrowser: true, fetch: providerFetch('anthropic'), maxRetries: 0 })
  const haiku = settings.model.startsWith('claude-haiku')
  const message = await client.beta.messages.create({
    model: settings.model,
    max_tokens: 1024,
    system: [{ type: 'text', text: completeSystem, cache_control: { type: 'ephemeral' } }],
    messages: [{ role: 'user', content: prompt }],
    output_config: { effort: 'low' },
    // Haiku can skip thinking entirely at low effort, which keeps suggestions quick.
    ...(haiku ? { thinking: { type: 'disabled' as const } } : { betas: ['server-side-fallback-2026-07-01'], fallbacks: 'default' as const }),
  }, { signal: options.signal })
  if (message.stop_reason === 'refusal') return ''
  const text = message.content.map(block => block.type === 'text' ? block.text : '').join('')
  return tidySuggestion(text, prefix, suffix)
}

// ---- Keys ----------------------------------------------------------------------------

/** Told after every attempt to save or remove a provider's key (successful or not), so anything that
 *  remembers whether a key is saved (inline suggestions) asks again. */
const keyListeners = new Set<(provider: KeyedProvider) => void>()
export function onKeyChange(listener: (provider: KeyedProvider) => void) {
  keyListeners.add(listener)
  return () => { keyListeners.delete(listener) }
}

/** Saved keys (Anthropic, GitHub, OpenAI, Gemini, DeepSeek, Kimi), in the system keychain. The page can
 *  save, remove and ask whether one is saved, but never read one back: Rust adds keys to requests. */
export const keys = {
  status: async (provider: KeyedProvider = 'anthropic') => desktop ? invoke<boolean>('ai_key_status', { provider }) : Boolean(sessionStorage.getItem('still.' + provider + '-key')),
  set: async (key: string | null, provider: KeyedProvider = 'anthropic') => {
    try {
      if (desktop) await invoke('ai_key_set', { provider, key })
      else if (key) sessionStorage.setItem('still.' + provider + '-key', key); else sessionStorage.removeItem('still.' + provider + '-key')
    } finally {
      // Also after a failed write: what's stored may have changed, so copies must be read again.
      for (const listener of keyListeners) { try { listener(provider) } catch { /* a listener's own problem */ } }
    }
  },
}

/** Whether one provider has a saved key, remembered (inline suggestions ask on every keystroke pause).
 *  Never the key itself: the page can't read keys. Saving or removing that provider's key drops the
 *  answer and calls `changed`. A key change while a check is under way (for any provider) makes that
 *  check count for nothing: `get` returns undefined and the next call asks again, so an old answer is
 *  never put back. Call `stop` when done. */
export function keyCache(changed: () => void = () => {}, read: (provider: KeyedProvider) => Promise<boolean> = provider => keys.status(provider)) {
  let cached: { provider: KeyedProvider; saved: boolean } | null = null
  let generation = 0
  const stop = onKeyChange(provider => {
    generation++
    if (cached && cached.provider !== provider) return
    cached = null
    changed()
  })
  return {
    async get(provider: KeyedProvider): Promise<boolean | undefined> {
      if (cached?.provider === provider) return cached.saved
      const started = generation
      const saved = await read(provider).catch(() => false)
      if (started !== generation) return undefined
      cached = { provider, saved }
      return saved
    },
    stop,
  }
}
