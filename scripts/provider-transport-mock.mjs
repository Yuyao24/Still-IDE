// A stand-in for Still's Rust provider transport (src-tauri/src/ai_http.rs), for the Node checks. It
// applies the same policy file as Rust (hosts and exact headers per provider), drops anything else the
// page sends (credentials included) and adds the saved key itself, then hands the request to a
// simulated provider. Redirect handling, cancellation on the wire and timeouts are tested in Rust;
// here the point is what the page sends and receives.
import { readFileSync } from 'node:fs'

export const CANCELLED = 'STILL_REQUEST_CANCELLED'

/** `keys`: saved keys by credential entry (anthropic, github, openai, …), plus "github-account" for
 *  the GitHub account git is signed in to (pull requests only; Rust reads it from git). Each provider
 *  reads only its own entry, after the request has passed every check, and never falls back to
 *  another. `provider(url, init)`: the simulated provider, returning a Response. Returns `invoke` for
 *  '@tauri-apps/api/core' and a log. */
export function transport({ root, keys, provider }) {
  const policy = JSON.parse(readFileSync(root + 'src-tauri/src/ai_http_policy.json', 'utf8')).providers
  const live = new Map()
  const log = { fromPage: [], toProvider: [], cancelled: [], keyReads: [] }
  async function invoke(command, args = {}) {
    log.fromPage.push({ command, args: JSON.parse(JSON.stringify(args)) })
    switch (command) {
      case 'ai_key_status': return Boolean(keys[args.provider])
      case 'ai_key_set': if (args.key) keys[args.provider] = args.key; else delete keys[args.provider]; return null
      case 'github_account_signed_in': return Boolean(keys['github-account'])
      case 'ai_fetch_start': {
        const spec = policy[args.provider]
        if (!spec) throw new Error('Still didn\'t send this request: that provider isn\'t one Still sends keys to.')
        const url = new URL(args.url)
        if (url.protocol !== 'https:' || !spec.hosts.includes(url.hostname) || url.port || url.username) throw new Error('Still didn\'t send this request: that host isn\'t on this provider\'s list.')
        const headers = new Headers()
        for (const [name, value] of args.headers) if (spec.headers.includes(name.toLowerCase())) headers.set(name, value)
        log.keyReads.push(spec.key)
        const key = keys[spec.key]
        if (spec.keyRequired && !key) throw new Error('No key is saved for this provider. Add one in Settings → AI.')
        if (key) headers.set('authorization', 'Bearer ' + key)
        if (args.body == null) headers.delete('content-type')
        const controller = new AbortController()
        const entry = { controller, reader: null, cancelled: false }
        live.set(args.id, entry)
        log.toProvider.push({ provider: args.provider, method: args.method, url: args.url, headers: Object.fromEntries(headers), body: args.body })
        let response
        try {
          response = await provider(args.url, { method: args.method, headers, body: args.body ?? undefined, signal: controller.signal })
        } catch (error) {
          live.delete(args.id)
          if (entry.cancelled) throw CANCELLED
          throw new Error('Couldn\'t reach the provider (the request failed).')
        }
        if (entry.cancelled) { live.delete(args.id); throw CANCELLED }
        entry.reader = response.body ? response.body.getReader() : null
        return { status: response.status, statusText: response.statusText, headers: [...response.headers].filter(([name]) => !['set-cookie', 'www-authenticate'].includes(name)) }
      }
      case 'ai_fetch_read': {
        const entry = live.get(args.id)
        if (!entry || entry.cancelled) throw CANCELLED
        if (!entry.reader) { live.delete(args.id); return new ArrayBuffer(0) }
        const cancelled = new Promise((_, reject) => entry.controller.signal.addEventListener('abort', () => reject(CANCELLED), { once: true }))
        const next = await Promise.race([entry.reader.read(), cancelled])
        if (next.done) { live.delete(args.id); return new ArrayBuffer(0) }
        return next.value.buffer.slice(next.value.byteOffset, next.value.byteOffset + next.value.byteLength)
      }
      case 'ai_fetch_cancel': {
        log.cancelled.push(args.id)
        const entry = live.get(args.id)
        if (entry) { entry.cancelled = true; entry.controller.abort(); live.delete(args.id) }
        return null
      }
      default: throw new Error('Command ' + command + ' not found')
    }
  }
  return { invoke, log }
}
