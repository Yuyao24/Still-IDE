// Checks the page side of run variables (src/runEnv.ts) and the launch paths in Ide.tsx:
// separate local/remote argument keys; old shared settings read fresh and removed one path at a time,
// only when Rust allows it; the tag matches Rust's (shared vectors); a pending or unreadable forget
// record fails closed; the forget handshake runs in Rust's order and cancels when the trash step fails;
// reconciliation finishes what Rust or the page knows about; fixed wording; no logging; and every
// variable-taking launch goes through a Rust ticket. Rust itself is tested in src-tauri/src/run_env/.
// Run: npm run test:run-env
import { build } from 'esbuild'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('..', import.meta.url))
const bundled = await build({ entryPoints: [root + 'src/runEnv.ts'], bundle: true, write: false, format: 'esm', platform: 'node', logLevel: 'silent' })
const m = await import('data:text/javascript;base64,' + Buffer.from(bundled.outputFiles[0].text).toString('base64'))

const printed = []
for (const name of ['log', 'info', 'warn', 'error', 'debug']) console[name] = (...args) => printed.push(name + ': ' + args.join(' '))
const out = text => process.stdout.write(text + '\n')

class Store {
  constructor(items = {}) { this.items = { ...items }; this.failWrites = false; this.throwReads = false }
  getItem(key) { if (this.throwReads) throw new Error('blocked'); return key in this.items ? this.items[key] : null }
  setItem(key, value) { if (this.failWrites) throw new Error('quota'); this.items[key] = String(value) }
  removeItem(key) { if (this.failWrites) throw new Error('quota'); delete this.items[key] }
  key(index) { return Object.keys(this.items)[index] ?? null }
  get length() { return Object.keys(this.items).length }
}
function fake(reply) {
  const calls = []
  const invoke = async (command, args) => { calls.push({ command, args }); return reply(command, args) }
  invoke.calls = calls
  return invoke
}
let passed = 0
const failures = []
async function check(name, body) { try { await body(); passed++ } catch (error) { failures.push(name + ': ' + (error?.message ?? error)) } }
function assert(condition, message) { if (!condition) throw new Error(message) }
const SECRET = 'TOKEN=marker-value-not-to-appear'
const local = { root: '/home/me/app' }, remote = { root: '/home/me/app', hostId: 'host-1' }

await check('argument keys keep local and remote projects apart, unambiguously', () => {
  assert(m.argsKey(local) !== m.argsKey(remote), 'shared key')
  assert(m.argsKey({ root: 'b:/x', hostId: 'a' }) !== m.argsKey({ root: '/x', hostId: 'a:b' }), 'collision')
  assert(m.argsKey(local) !== m.legacyKey(local.root), 'v2 key equals the old shared key')
  const storage = new Store()
  assert(m.writeArgs(storage, local, { 'a.py': '-v' }), 'write')
  assert(m.readArgs(storage, local)['a.py'] === '-v' && !m.readArgs(storage, remote)['a.py'], 'remote reads local args')
})

await check('old shared settings are read per path and removed one path at a time', () => {
  const storage = new Store({ [m.legacyKey('/r')]: JSON.stringify({ args: { 'a.py': '--x', 'b.py': '--y' }, env: { 'a.py': SECRET, 'b.py': 'B=1' } }) })
  const a = m.readLegacy(storage, '/r', 'a.py')
  assert(a && a.env === SECRET && a.args === '--x', 'read')
  assert(m.readLegacy(storage, '/r', 'c.py') === null, 'absent path')
  assert(m.removeLegacyPath(storage, '/r', 'a.py'), 'remove')
  assert(m.readLegacy(storage, '/r', 'a.py') === null && m.readLegacy(storage, '/r', 'b.py').env === 'B=1', 'other path untouched')
  assert(m.removeLegacyPath(storage, '/r', 'b.py') && storage.getItem(m.legacyKey('/r')) === null, 'empty key removed')
  const failing = new Store({ [m.legacyKey('/r')]: JSON.stringify({ env: { 'a.py': SECRET } }) })
  failing.failWrites = true
  assert(!m.removeLegacyPath(failing, '/r', 'a.py') && m.readLegacy(failing, '/r', 'a.py'), 'a failed removal is reported and nothing is lost')
})

await check('the tag matches Rust on the shared vectors', async () => {
  const vectors = JSON.parse(readFileSync(root + 'src-tauri/src/run_env/tag_vectors.json', 'utf8'))
  assert(vectors.vectors.length >= 6, 'vectors present')
  for (const vector of vectors.vectors) {
    const tag = await m.legacyTag(vector.salt, vector.args, vector.env)
    assert(tag === vector.tag, 'mismatch for ' + JSON.stringify(vector.args))
  }
  // A lone surrogate becomes U+FFFD here; Rust's IPC refuses it, so such data never matches.
  const lone = await m.legacyTag('00'.repeat(32), null, '\ud800')
  const replaced = await m.legacyTag('00'.repeat(32), null, '\ufffd')
  assert(lone === replaced, 'TextEncoder replaces lone surrogates')
})

await check('the proof is computed from storage read at that moment', async () => {
  const storage = new Store({ [m.legacyKey('/r')]: JSON.stringify({ env: { 'a.py': 'A=1' } }) })
  const salt = 'ab'.repeat(32)
  const first = await m.legacyProof(storage, '/r', 'a.py', salt)
  storage.setItem(m.legacyKey('/r'), JSON.stringify({ env: { 'a.py': 'A=2' } }))
  const second = await m.legacyProof(storage, '/r', 'a.py', salt)
  assert(first !== second, 'a changed value gives a different proof')
  storage.removeItem(m.legacyKey('/r'))
  assert(await m.legacyProof(storage, '/r', 'a.py', salt) === await m.legacyTag(salt, null, null), 'a removed value proves absence')
})

await check('a pending, malformed or unreadable forget record fails closed', () => {
  assert(m.forgetPendingState(new Store(), local) === 'none', 'none')
  assert(m.forgetPendingState(new Store({ [m.pendingKey(local)]: JSON.stringify({ opId: 'x' }) }), local) === 'pending', 'pending')
  assert(m.forgetPendingState(new Store({ [m.pendingKey(local)]: '{bad' }), local) === 'unreadable', 'malformed')
  assert(m.forgetPendingState(new Store({ [m.pendingKey(local)]: '{}' }), local) === 'unreadable', 'partial')
  const blocked = new Store(); blocked.throwReads = true
  assert(m.forgetPendingState(blocked, local) === 'unreadable', 'storage exception')
  assert(m.forgetPendingState(new Store({ [m.pendingKey(local)]: JSON.stringify({ opId: 'x' }) }), remote) === 'none', 'remote project is separate')
})

await check('refusal codes come from the error and only ticket problems are retried', () => {
  assert(m.refusalCode('Not started: RUNENV:ticket-expired') === 'ticket-expired', 'code')
  assert(m.refusalCode('Python 3 was not found') === null, 'no code')
  for (const code of ['ticket-missing', 'ticket-expired', 'settings-changed']) assert(m.RETRY_ONCE.includes(code), code)
  for (const code of ['binding-mismatch', 'stale-state', 'credential-changed', 'forget-pending', 'container-unknown', 'destination-changed']) assert(!m.RETRY_ONCE.includes(code), code)
})

await check('resolving sends the old settings read fresh, and records the revision in this window’s key', async () => {
  const storage = new Store({ [m.legacyKey(local.root)]: JSON.stringify({ env: { 'a.py': SECRET } }) })
  const invoke = fake(() => ({ state: 'legacy-unclaimed', block: { code: 'legacy-unclaimed' }, revision: { lineage: 'L1', seq: 12, sum: 'x', predecessors: [] } }))
  const resolved = await m.resolveLaunch(invoke, storage, local, 'a.py', { kind: 'run', target: 'local' })
  assert(resolved.state === 'legacy-unclaimed' && !resolved.token, 'blocked')
  assert(invoke.calls[0].command === 'run_env_resolve' && invoke.calls[0].args.legacy.env === SECRET, 'legacy sent')
  const keys = m.evidence(storage).keys
  assert(keys.length === 1 && keys[0].lineage === 'L1' && keys[0].seq === 12, 'key ' + JSON.stringify(keys))
  const ev = m.evidence(new Store({ [m.SEQ_KEY]: '9', [m.argsKey(local)]: '{}' }))
  assert(ev.highWater === 9 && ev.priorUse, 'an earlier build’s mark is still evidence')
  const unread = new Store(); unread.throwReads = true
  assert(m.evidence(unread).highWater === null && m.evidence(unread).keys.length === 0, 'an unreadable mark is no evidence')
  assert(!m.evidence(new Store()).priorUse, 'fresh install')
  assert(m.evidence(new Store({ [m.HW_PREFIX + 'w']: '{broken' })).priorUse, 'a mark that can’t be read may have been about a real record')
})

await check('a new installation that never saved variables has no evidence of earlier use (F-133)', () => {
  const storage = new Store()
  // Opening any project writes its (empty) program arguments, and Rust's first answer is about a record
  // that is only in memory.
  m.writeArgs(storage, local, {})
  m.rememberRevision(storage, { lineage: 'L0', seq: 0, sum: 'e', predecessors: [] })
  let ev = m.evidence(storage)
  assert(!ev.priorUse && ev.keys.length === 0 && ev.highWater === null, 'nothing remembered: ' + JSON.stringify(ev))
  // What versions up to 0.9.46 left behind.
  storage.setItem(m.HW_PREFIX + 'old', JSON.stringify({ lineage: 'L0', seq: 0, sum: 'e', retired: [], at: 1 }))
  ev = m.evidence(storage)
  assert(!ev.priorUse && ev.keys.length === 0, 'an old key for an unwritten record is ignored: ' + JSON.stringify(ev))
  // A record that was written still counts.
  m.rememberRevision(storage, { lineage: 'L1', seq: 1, sum: 's', predecessors: [] })
  ev = m.evidence(storage)
  assert(ev.priorUse && ev.keys.length === 1 && ev.keys[0].lineage === 'L1', 'a written record is evidence')
})

await check('the shared revision vectors: remembered revisions give exactly the expected key', () => {
  const vectors = JSON.parse(readFileSync(root + 'src-tauri/src/run_env/revision_vectors.json', 'utf8'))
  assert(vectors.cases.length >= 6, 'vectors present')
  for (const vector of vectors.cases) {
    const storage = new Store()
    for (const revision of vector.remember) m.rememberRevision(storage, revision)
    const keys = m.evidence(storage).keys
    assert(keys.length === 1, vector.name + ': one key per window')
    const got = keys[0]
    assert(got.lineage === vector.key.lineage && got.seq === vector.key.seq && got.sum === vector.key.sum && JSON.stringify(got.retired) === JSON.stringify(vector.key.retired), vector.name + ': ' + JSON.stringify(got))
  }
})

await check('other windows’ keys are kept (at most a few) and never overwritten', () => {
  const storage = new Store()
  for (let n = 0; n < 12; n++) storage.setItem(m.HW_PREFIX + 'other' + n, JSON.stringify({ lineage: 'L' + n, seq: n + 1, sum: 's', retired: [], at: n }))
  m.rememberRevision(storage, { lineage: 'Lmine', seq: 3, sum: 'm', predecessors: [] })
  const keys = m.evidence(storage).keys
  assert(keys.some(key => key.lineage === 'Lmine'), 'mine written')
  assert(keys.length <= 8, 'pruned to the newest few: ' + keys.length)
  assert(keys.some(key => key.lineage === 'L11') && !keys.some(key => key.lineage === 'L0'), 'the oldest dropped first')
})

await check('a choice is sent with the basis the person saw and the record they picked', async () => {
  const storage = new Store()
  const seen = { status: 'index-lineage-conflict', basis: 'b1', candidates: [{ where: 'bak', lineage: 'L2', seq: 4, sum: 'q', projects: 2 }] }
  const invoke = fake(() => ({ applied: false, state: { status: 'index-lineage-conflict', basis: 'b2', candidates: [] } }))
  const outcome = await m.chooseIndex(invoke, storage, seen, 'use', seen.candidates[0])
  const args = invoke.calls[0].args.args
  assert(invoke.calls[0].command === 'run_env_index_choose' && args.basis === 'b1' && args.choice === 'use', 'basis and choice')
  assert(args.target.lineage === 'L2' && args.target.seq === 4 && args.target.sum === 'q' && !('projects' in args.target), 'target')
  assert(Array.isArray(args.evidence.keys), 'evidence sent')
  assert(!outcome.applied && outcome.state.basis === 'b2', 'a stale basis returns the new state to show')
})

await check('a claim is finished only through Rust: check, then remove one path, then finish', async () => {
  const storage = new Store({ [m.legacyKey(local.root)]: JSON.stringify({ args: { 'a.py': '--v' }, env: { 'a.py': SECRET, 'b.py': 'B=1' } }) })
  const invoke = fake((command, args) => command === 'run_env_legacy' ? (args.action === 'check' ? true : 'claimed') : null)
  assert(await m.finishClaim(invoke, storage, local, 'a.py', 'op1'), 'finished')
  assert(invoke.calls.map(call => call.args.action).join(',') === 'check,finish', 'order')
  assert(m.readArgs(storage, local)['a.py'] === '--v', 'arguments moved to the project')
  assert(m.readLegacy(storage, local.root, 'a.py') === null && m.readLegacy(storage, local.root, 'b.py'), 'only that path removed')
  const refused = new Store({ [m.legacyKey(local.root)]: JSON.stringify({ env: { 'a.py': SECRET } }) })
  const no = fake((command, args) => args.action === 'check' ? false : null)
  assert(!(await m.removeThenFinish(no, refused, local, 'a.py', 'op1')), 'refused')
  assert(m.readLegacy(refused, local.root, 'a.py'), 'nothing removed without Rust’s permission')
  assert(!no.calls.some(call => call.args.action === 'finish'), 'not finished')
})

function opStatus(args, variables, extra = {}) {
  return { op: args.opId, root: args.root, hostId: args.hostId, kind: args.kind, retry: !!args.retry, variables, folder: args.kind === 'delete' ? { outcome: 'pending', path: args.root, ack: [] } : null, attention: [], revision: { lineage: 'L', seq: 1, sum: 's', predecessors: [] }, ...extra }
}
function forgetRust({ failIsolate = false, join = null, queued = false, trashFirst = false } = {}) {
  const log = []
  const invoke = fake((command, { args, opIds }) => {
    log.push(command + (args?.value ? ':' + args.value : '') + (args?.onBehalfOf ? ':for:' + args.onBehalfOf : '') + (command === 'run_env_forget_isolate' || command === 'run_env_forget_confirm' ? ':' + args.opId : ''))
    if (command === 'run_env_forget_request') return opStatus(args, join ? { state: 'joined', phase: 'requested', target: join } : { state: 'active', phase: 'requested' })
    if (command === 'run_env_forget_folder') return opStatus(args, { state: 'active', phase: 'requested' }, { folder: { outcome: args.value, path: args.root, ack: [] } })
    if (command === 'run_env_forget_isolate') {
      if (failIsolate) throw { code: 'index-unwritable' }
      if (queued) throw { code: 'forget-queued' }
      if (trashFirst) throw { code: 'trash-first' }
      return opStatus(args, { state: 'active', phase: 'isolated', isolatedBy: 'rotated:1' })
    }
    if (command === 'run_env_forget_confirm') return opStatus(args, { state: 'settled', outcome: 'done' })
    if (command === 'run_env_forget_cancel') return opStatus(args, { state: 'settled', outcome: 'cancelled' })
    if (command === 'run_env_forget_status') return { ops: [], attention: [], forgottenLegacy: [], projects: [], done: [] }
    return null
  })
  return { invoke, log }
}

await check('forget, first-attempt delete: request, trash, report, isolate, page record, clean-up, confirm', async () => {
  const storage = new Store({ [m.argsKey(local)]: JSON.stringify({ args: { 'a.py': '-v' } }), [m.argsKey(remote)]: '{}', [m.legacyKey(local.root)]: JSON.stringify({ env: { 'a.py': SECRET } }) })
  const { invoke, log } = forgetRust()
  let pendingAtTrash = 'x'
  const note = await m.forgetProject(invoke, storage, local, 'delete', async () => { log.push('trash'); pendingAtTrash = storage.getItem(m.pendingKey(local)) })
  const order = log.filter(item => !item.startsWith('run_env_forget_status'))
  assert(order.slice(0, 4).join(',').replace(/:[0-9a-f]{32}/g, '') === 'run_env_forget_request,trash,run_env_forget_folder:trashed,run_env_forget_isolate', 'order ' + order.join(','))
  assert(pendingAtTrash === null, 'the page record is not the block: written only after Rust isolated')
  assert(order.at(-1).startsWith('run_env_forget_confirm'), 'confirmed last')
  assert(storage.getItem(m.pendingKey(local)) === null, 'record removed')
  assert(storage.getItem(m.argsKey(local)) === null, 'this project’s settings removed')
  assert(storage.getItem(m.argsKey(remote)) !== null, 'the remote project at the same path untouched')
  assert(m.readLegacy(storage, local.root, 'a.py'), 'old shared settings kept unless the person ticked W2')
  assert(note === null, 'nothing left: ' + note)
  const requestArgs = invoke.calls[0].args.args
  assert(requestArgs.kind === 'delete' && requestArgs.retry === false && requestArgs.folderPath === local.root, 'request args')
})

await check('forget, remove: request, isolate, clean-up, confirm (no folder steps)', async () => {
  const { invoke, log } = forgetRust()
  await m.forgetProject(invoke, new Store(), local, 'remove')
  const order = log.filter(item => !item.startsWith('run_env_forget_status')).map(item => item.replace(/:[0-9a-f]{32}/g, ''))
  assert(order.join(',') === 'run_env_forget_request,run_env_forget_isolate,run_env_forget_confirm', order.join(','))
})

await check('forget, retry: request, isolate, then trash and report, then confirm', async () => {
  const { invoke, log } = forgetRust()
  await m.forgetProject(invoke, new Store(), local, 'delete', async () => { log.push('trash') }, false, true)
  const order = log.filter(item => !item.startsWith('run_env_forget_status')).map(item => item.replace(/:[0-9a-f]{32}/g, ''))
  assert(order.join(',') === 'run_env_forget_request,run_env_forget_isolate,trash,run_env_forget_folder:trashed,run_env_forget_confirm', order.join(','))
})

await check('forget: a joined request finishes the operation it joined, isolating on its own behalf', async () => {
  const { invoke, log } = forgetRust({ join: 'first-op' })
  await m.forgetProject(invoke, new Store(), local, 'remove', undefined, false, true)
  assert(log.some(item => item.startsWith('run_env_forget_isolate') && item.includes(':for:') && item.endsWith(':first-op')), 'isolate the target on behalf ' + log.join(','))
  assert(log.some(item => item.startsWith('run_env_forget_confirm') && item.endsWith(':first-op')), 'confirm the target')
})

await check('forget: a request queued behind an isolated operation is left for the attention list', async () => {
  const storage = new Store()
  const { invoke, log } = forgetRust({ queued: true })
  const note = await m.forgetProject(invoke, storage, local, 'remove')
  assert(note === m.QUEUED_NOTE, 'queued note')
  assert(!log.some(item => item.startsWith('run_env_forget_confirm')), 'not confirmed')
  assert(storage.getItem(m.pendingKey(local)) !== null, 'the page remembers it')
})

await check('forget: a failed trash step reports the folder, cancels the request and loses nothing', async () => {
  const storage = new Store({ [m.argsKey(local)]: JSON.stringify({ args: { 'a.py': '-v' } }) })
  const { invoke, log } = forgetRust()
  let thrown = null
  try { await m.forgetProject(invoke, storage, local, 'delete', async () => { throw new Error('trash failed') }) } catch (error) { thrown = error }
  assert(thrown, 'reported')
  assert(log.includes('run_env_forget_folder:notTrashed'), 'folder reported not trashed')
  assert(log.includes('run_env_forget_cancel') && !log.some(item => item.startsWith('run_env_forget_isolate')), 'cancelled, not isolated')
  assert(storage.getItem(m.argsKey(local)) !== null, 'settings kept')
})

await check('forget: an isolation failure is thrown, never reported as done', async () => {
  const { invoke } = forgetRust({ failIsolate: true })
  let thrown = null
  try { await m.forgetProject(invoke, new Store(), local, 'remove') } catch (error) { thrown = error }
  assert(thrown && thrown.code === 'index-unwritable', 'thrown')
})

await check('reconciliation finishes head operations in order, and the page’s records without Rust', async () => {
  const storage = new Store({ [m.pendingKey(remote)]: JSON.stringify({ opId: 'page-op' }), [m.pendingKey({ root: '/done' })]: JSON.stringify({ opId: 'done-op' }), ['still.runenv.forgetPending.not-json']: 'x' })
  const log = []
  const invoke = fake((command, { args, opIds }) => {
    log.push(command + ':' + (args?.opId ?? '') + (args?.retry ? ':retry' : ''))
    if (command === 'run_env_forget_status') return { ops: [], attention: [], projects: [
      { root: '/rust-only', hostId: null, ops: [{ op: 'rust-op', phase: 'isolated', kind: 'remove', retry: false, head: true }, { op: 'queued-op', phase: 'requested', kind: 'remove', retry: false, head: false }], joiners: [] },
      { root: '/half-deleted', hostId: null, ops: [{ op: 'del-op', phase: 'requested', kind: 'delete', retry: false, head: true }], joiners: [] },
    ], done: (opIds ?? []).includes('done-op') ? [{ op: 'done-op', cancelled: false }] : [], forgottenLegacy: [] }
    if (command === 'run_env_forget_request') return opStatus(args, { state: 'active', phase: 'requested' })
    if (command === 'run_env_forget_isolate') { if (args.opId === 'del-op') throw { code: 'trash-first' }; return opStatus(args, { state: 'active', phase: 'isolated' }) }
    if (command === 'run_env_forget_confirm') return opStatus(args, { state: 'settled', outcome: 'done' })
    return null
  })
  const notes = await m.reconcile(invoke, storage)
  assert(log.includes('run_env_forget_confirm:rust-op'), 'head finished')
  assert(!log.some(item => item.includes('queued-op')), 'a queued operation waits for the head')
  assert(!log.some(item => item.startsWith('run_env_forget_confirm:del-op')), 'an unknown folder outcome is left for the person (the attention list offers the choices)')
  assert(!notes.some(note => note.includes('/half-deleted')), 'no duplicate note for what the attention list shows')
  assert(log.includes('run_env_forget_request:page-op:retry'), 'a page record unknown to Rust is requested again as a retry')
  assert(storage.getItem(m.pendingKey({ root: '/done' })) === null, 'a done operation’s record removed')
  assert(storage.getItem('still.runenv.forgetPending.not-json') === null, 'a malformed record removed (Rust decides)')
})

await check('attention wording: a gone folder never says trash or moved; acknowledgements are sent as such', async () => {
  const base = { op: 'o', root: '/p', hostId: null, kind: 'delete', retry: false, variables: { state: 'settled', outcome: 'done' }, attention: ['folder'] }
  const gone = m.folderMessage({ ...base, folder: { outcome: 'gone', path: '/p', ack: [] } })
  assert(!/trash|moved/i.test(gone), gone)
  const kept = m.folderMessage({ ...base, folder: { outcome: 'notTrashed', path: '/p', ack: [] } })
  assert(/couldn’t be moved to the trash/.test(kept), kept)
  const unknown = m.folderMessage({ ...base, folder: { outcome: 'pending', path: '/p', ack: [], check: 'unavailable', reason: 'permission' } })
  assert(/doesn’t know/.test(unknown) && /permission/.test(unknown), unknown)
  const invoke = fake((command, { args }) => opStatus(args, { state: 'settled', outcome: 'done' }))
  await m.acknowledgeFolder(invoke, new Store(), { ...base, folder: { outcome: 'notTrashed', path: '/p', ack: [] } }, 'keep-folder')
  assert(invoke.calls[0].command === 'run_env_forget_acknowledge' && invoke.calls[0].args.args.value === 'keep-folder' && invoke.calls[0].args.args.opId === 'o', 'acknowledged')
})

await check('attention polling: 2 s while unfinished, 15 s otherwise, backing off after errors; single flight; Later hides until changed', async () => {
  const active = [{ op: 'a', attention: ['variables'] }], idle = [{ op: 'b', attention: ['folder'] }]
  assert(m.AttentionPoller.delay(active, 0) === 2000 && m.AttentionPoller.delay(idle, 0) === 15000 && m.AttentionPoller.delay([], 0) === 15000, 'intervals')
  assert(m.AttentionPoller.delay([], 1) === 4000 && m.AttentionPoller.delay([], 6) === 120000, 'back-off capped')
  let inFlight = 0, most = 0, calls = 0
  let release
  const gate = new Promise(resolve => { release = resolve })
  const item = { op: 'x', root: '/p', kind: 'delete', retry: false, variables: { state: 'settled', outcome: 'done' }, folder: { outcome: 'notTrashed', path: '/p', ack: [] }, attention: ['folder'] }
  const invoke = async () => { calls++; inFlight++; most = Math.max(most, inFlight); await gate; inFlight--; return { attention: [item], ops: [], projects: [], done: [], forgottenLegacy: [] } }
  let shown = []
  const poller = new m.AttentionPoller(invoke, new Store(), items => { shown = items })
  poller.start(); poller.refresh(); poller.refresh()
  release(); await new Promise(resolve => setTimeout(resolve, 20))
  assert(most === 1, 'one request at a time')
  assert(calls === 2, 'refreshes during a poll coalesce into one more: ' + calls)
  assert(shown.length === 1, 'shown')
  poller.dismiss(item)
  assert(shown.length === 0, 'Later hides it')
  poller.stop()
})

/** A fake Rust that models the folder guard: a first-attempt delete is isolated only once its folder
 *  was reported trashed (or for an override). `failReports` makes the first N folder reports fail. */
function folderRust({ failReports = 0, headOp = null } = {}) {
  const log = []
  const state = { reported: new Set(), failReports, cancelled: new Set(), confirmed: new Set() }
  const invoke = fake((command, { args, opIds }) => {
    log.push(command + (args?.value ? ':' + args.value : '') + (args?.userOverride ? ':override' : '') + (args?.onBehalfOf ? ':for:' + args.onBehalfOf : ''))
    if (command === 'run_env_forget_request') return opStatus(args, { state: 'active', phase: 'requested' })
    if (command === 'run_env_forget_folder') {
      if (state.failReports > 0) { state.failReports--; throw { code: 'index-busy' } }
      if (args.value === 'trashed') state.reported.add(args.opId)
      return opStatus(args, { state: 'active', phase: 'requested' }, { folder: { outcome: args.value, path: args.root, ack: [] } })
    }
    if (command === 'run_env_forget_isolate') {
      const helper = args.onBehalfOf && state.reported.has(args.onBehalfOf)
      if (args.kind === 'delete' && !args.retry && !args.userOverride && !state.reported.has(args.opId) && !helper) throw { code: 'trash-first' }
      return opStatus(args, { state: 'active', phase: 'isolated' })
    }
    if (command === 'run_env_forget_confirm') { state.confirmed.add(args.opId); return opStatus(args, { state: 'settled', outcome: 'done' }) }
    if (command === 'run_env_forget_cancel') { state.cancelled.add(args.opId); return opStatus(args, { state: 'settled', outcome: 'cancelled' }) }
    if (command === 'run_env_forget_status') {
      const op = headOp ?? state.lastOp
      const projects = op && !state.confirmed.has(op) && !state.cancelled.has(op) ? [{ root: local.root, hostId: null, ops: [{ op, phase: 'requested', kind: 'delete', retry: false, head: true }], joiners: [] }] : []
      return { ops: [], attention: [], projects, done: [], forgottenLegacy: [] }
    }
    return null
  })
  const original = invoke
  const wrapped = async (command, args) => { if (command === 'run_env_forget_request') state.lastOp = args.args.opId; return original(command, args) }
  wrapped.calls = original.calls
  return { invoke: wrapped, log, state }
}

await check('D3: once the folder has moved, a failed report never cancels; the move is remembered and reconciliation finishes the forget', async () => {
  const storage = new Store({ [m.argsKey(local)]: JSON.stringify({ args: { 'a.py': '-v' } }) })
  const rust = folderRust({ failReports: 99 })
  const note = await m.forgetProject(rust.invoke, storage, local, 'delete', async () => { rust.log.push('TRASHED') })
  assert(note === m.REPORT_PENDING_NOTE, 'the person is told: ' + note)
  assert(!rust.log.includes('run_env_forget_cancel'), 'never cancelled after the move: ' + rust.log.join(','))
  assert(rust.log.filter(item => item === 'run_env_forget_folder:trashed').length === 3, 'the report was retried')
  const pending = JSON.parse(storage.getItem(m.pendingKey(local)))
  assert(pending.trashed === true && typeof pending.opId === 'string', 'the move is remembered')
  // A restart: a new page with the same storage reconciles once Rust can record the report.
  const restarted = new Store(storage.items)
  rust.state.failReports = 0
  rust.log.length = 0
  const notes = await m.reconcile(rust.invoke, restarted)
  assert(rust.log.includes('run_env_forget_folder:trashed'), 'the report is made again: ' + rust.log.join(','))
  assert(rust.log.includes('run_env_forget_isolate') && rust.log.includes('run_env_forget_confirm'), 'then isolated and confirmed')
  assert(restarted.getItem(m.pendingKey(local)) === null && restarted.getItem(m.argsKey(local)) === null, 'cleaned up')
  assert(notes.length === 0, 'nothing left: ' + notes.join(' | '))
})

await check('D3: a report that fails once is retried and the forget completes in one go', async () => {
  const storage = new Store()
  const rust = folderRust({ failReports: 1 })
  const note = await m.forgetProject(rust.invoke, storage, local, 'delete', async () => {})
  assert(note === null, 'finished: ' + note)
  assert(rust.log.includes('run_env_forget_confirm') && !rust.log.includes('run_env_forget_cancel'), rust.log.join(','))
})

await check('D3: a failed move (the folder is still there) reports it and cancels; nothing is lost', async () => {
  const storage = new Store({ [m.argsKey(local)]: '{"args":{}}' })
  const rust = folderRust()
  let thrown = null
  try { await m.forgetProject(rust.invoke, storage, local, 'delete', async () => { throw new Error('trash failed') }) } catch (error) { thrown = error }
  assert(thrown && rust.log.includes('run_env_forget_folder:notTrashed') && rust.log.includes('run_env_forget_cancel'), rust.log.join(','))
  assert(storage.getItem(m.argsKey(local)) !== null && storage.getItem(m.pendingKey(local)) === null, 'nothing removed, nothing remembered')
})

function attentionItem(variables, extra = {}) {
  return { op: 'op1', root: local.root, hostId: null, kind: 'delete', retry: false, variables, folder: { outcome: 'pending', path: local.root, ack: [] }, attention: ['variables'], ...extra }
}

await check('D6: the attention list offers only actions Rust will accept', () => {
  const same = (got, want) => JSON.stringify(got) === JSON.stringify(want)
  assert(same(m.attentionActions(attentionItem({ state: 'active', phase: 'requested' })), ['retry', 'cancel', 'override']), 'head first-attempt delete')
  assert(same(m.attentionActions(attentionItem({ state: 'active', phase: 'requested' }, { kind: 'remove' })), ['retry', 'cancel']), 'remove: no override')
  assert(same(m.attentionActions(attentionItem({ state: 'active', phase: 'requested' }, { retry: true })), ['retry', 'cancel']), 'retry: no override')
  assert(same(m.attentionActions(attentionItem({ state: 'active', phase: 'isolated' })), ['retry']), 'isolated: no cancel, no override')
  assert(same(m.attentionActions(attentionItem({ state: 'queued', phase: 'requested' })), ['cancel']), 'queued: only cancel (it waits for the head)')
  assert(same(m.attentionActions(attentionItem({ state: 'joined', phase: 'requested', target: 'head' })), ['retry']), 'joiner: never cancel or override')
  assert(same(m.attentionActions({ ...attentionItem({ state: 'settled', outcome: 'done' }), attention: ['folder'] }), ['keep-folder', 'stop-checking']), 'folder decision')
  assert(!m.attentionMessage(attentionItem({ state: 'active', phase: 'requested' })).includes('open it to cancel'), 'no impossible instruction')
})

await check('F1: once the folder is recorded as moved or gone, Cancel (and the override) are never offered, and the message says so', async () => {
  const same = (got, want) => JSON.stringify(got) === JSON.stringify(want)
  for (const outcome of ['trashed', 'gone']) {
    const item = attentionItem({ state: 'active', phase: 'requested' }, { folder: { outcome, path: local.root, ack: [] } })
    assert(same(m.attentionActions(item), ['retry']), outcome + ': ' + JSON.stringify(m.attentionActions(item)))
    assert(same(m.attentionActions({ ...item, variables: { state: 'queued', phase: 'requested' } }), []), outcome + ': queued')
    const text = m.attentionMessage(item)
    assert(/hasn’t finished yet/.test(text) && !/can’t confirm/.test(text), outcome + ': ' + text)
    if (outcome === 'gone') assert(!/trash|moved/i.test(text), 'gone never says trash or moved: ' + text)
    else assert(/moved to the trash/.test(text), text)
    let thrown = null
    const invoke = fake(() => { throw new Error('nothing may be sent') })
    try { await m.runAttentionAction(invoke, new Store(), item, 'cancel') } catch (error) { thrown = error }
    assert(thrown && thrown.code === 'action-not-available' && invoke.calls.length === 0, outcome + ': cancel refused before reaching Rust')
  }
  // Unknown and not-trashed: Cancel stays available (Rust accepts it).
  for (const outcome of ['pending', 'notTrashed']) {
    const item = attentionItem({ state: 'active', phase: 'requested' }, { folder: { outcome, path: local.root, ack: [] } })
    assert(m.attentionActions(item).includes('cancel'), outcome)
    assert(/can’t confirm/.test(m.attentionMessage(item)), outcome + ': ' + m.attentionMessage(item))
  }
})

await check('F1: after a restart, reconciliation finishes a forget whose folder was recorded as moved (and never cancels it)', async () => {
  const log = []
  const invoke = fake((command, { args }) => {
    log.push(command + ':' + (args?.opId ?? ''))
    if (command === 'run_env_forget_status') return { ops: [], attention: [], projects: [{ root: local.root, hostId: null, ops: [{ op: 'del', phase: 'requested', kind: 'delete', retry: false, head: true }], joiners: [] }], done: [], forgottenLegacy: [] }
    if (command === 'run_env_forget_isolate') return opStatus(args, { state: 'active', phase: 'isolated' })
    if (command === 'run_env_forget_confirm') return opStatus(args, { state: 'settled', outcome: 'done' })
    return null
  })
  const storage = new Store({ [m.pendingKey(local)]: JSON.stringify({ opId: 'del', trashed: true }) })
  const notes = await m.reconcile(invoke, storage)
  assert(log.includes('run_env_forget_isolate:del') && log.includes('run_env_forget_confirm:del'), log.join(','))
  assert(!log.some(item => item.startsWith('run_env_forget_cancel')), 'never cancelled')
  assert(notes.length === 0 && storage.getItem(m.pendingKey(local)) === null, 'finished')
})

await check('D6: retry, cancel and the confirmed override send exactly what Rust needs', async () => {
  const storage = new Store()
  let rust = folderRust({ headOp: 'op1' })
  let thrown = null
  try { await m.runAttentionAction(rust.invoke, storage, attentionItem({ state: 'joined', phase: 'requested', target: 'head' }), 'cancel') } catch (error) { thrown = error }
  assert(thrown && thrown.code === 'action-not-available' && rust.log.length === 0, 'an unavailable action sends nothing')
  await m.runAttentionAction(rust.invoke, storage, attentionItem({ state: 'active', phase: 'requested' }), 'cancel')
  assert(rust.log.join(',') === 'run_env_forget_cancel', 'cancel: ' + rust.log.join(','))
  rust = folderRust({ headOp: 'op1' })
  await m.runAttentionAction(rust.invoke, storage, attentionItem({ state: 'active', phase: 'requested' }), 'override')
  assert(rust.log.includes('run_env_forget_isolate:override') && rust.log.includes('run_env_forget_confirm'), 'override: ' + rust.log.join(','))
  rust = folderRust({ headOp: 'head' })
  await m.runAttentionAction(rust.invoke, storage, attentionItem({ state: 'joined', phase: 'requested', target: 'head' }, { retry: true, kind: 'remove' }), 'retry')
  assert(rust.log.includes('run_env_forget_isolate:for:op1'), 'a joiner finishes the operation it joined, on its own behalf: ' + rust.log.join(','))
  // A retry that Rust still refuses (folder outcome unknown) is reported, not hidden.
  rust = folderRust({ headOp: 'op1' })
  thrown = null
  try { await m.runAttentionAction(rust.invoke, storage, attentionItem({ state: 'active', phase: 'requested' }), 'retry') } catch (error) { thrown = error }
  assert(thrown && thrown.code === 'trash-first', 'refusal surfaced')
})

await check('D6: reconciliation runs on attention refreshes, one at a time, at most every few seconds, each note once', async () => {
  let calls = 0, release
  const gate = new Promise(resolve => { release = resolve })
  const invoke = async command => {
    if (command === 'run_env_forget_status') { calls++; await gate; return { ops: [], attention: [], projects: [{ root: '/x', hostId: null, ops: [{ op: 'o', phase: 'requested', kind: 'delete', retry: false, head: true }], joiners: [] }], done: [], forgottenLegacy: [] } }
    if (command === 'run_env_forget_isolate') throw { code: 'index-busy' }
    return null
  }
  const shown = []
  const run = m.makeReconciler(invoke, new Store(), notes => shown.push(...notes), 0)
  const first = run(); const second = run()
  release(); await first; await second
  assert(calls === 1, 'single flight: ' + calls)
  await run()
  assert(calls === 2 && shown.length === 1, 'the same note is shown once: ' + shown.length)
  const slow = m.makeReconciler(invoke, new Store(), () => {}, 60000)
  await slow(); await slow()
  assert(calls === 3, 'at most once per interval')
})

await check('every blocking state has fixed wording without values', () => {
  const codes = ['forget-pending', 'forget-conflict', 'credential-busy', 'cleanup-in-progress', 'index-lineage-conflict', 'index-outcome-unknown', 'lineage-changed', 'destination-changed', 'destination-unknown', 'container-unknown', 'settings-invalid', 'legacy-unclaimed', 'legacy-settled-elsewhere', 'legacy-in-progress', 'legacy-changed', 'legacy-conflict', 'legacy-forgotten', 'deletion-pending', 'missing', 'session-ended', 'stale', 'unreadable', 'unavailable', 'index-lost', 'index-damaged', 'index-regressed', 'index-busy', 'index-unwritable', 'unsupported-launch', 'stale-state', 'binding-mismatch', 'credential-changed', 'legacy-proof-missing', 'legacy-proof-unexpected']
  for (const code of codes) {
    const text = m.blockMessage({ code, reason: 'a fixed reason', detail: { old: 'alice@db1:22', new: 'bob@db2:2222' } }, 'run.py')
    assert(text.startsWith('Not started') && !text.includes('(' + code + ')'), code + ': ' + text)
  }
})

await check('W1 and W2 say the old format shared by path and Still can’t tell the owner', () => {
  const w1 = m.warningUse(remote, 'bob@db2:2222', 'run.py')
  assert(/kept run settings by folder path only/.test(w1) && /can’t tell whether these settings belonged to this project/.test(w1) && /didn’t record which project/.test(w1), w1)
  assert(w1.includes('bob@db2:2222 · /home/me/app · run.py'), 'names the project')
  const w2 = m.warningDelete(local, 'run.py')
  assert(/can’t tell who they belong to/.test(w2) && /every project with this path/.test(w2) && /can’t be undone/.test(w2), w2)
  assert(/stay available, unchanged, for another project/.test(m.DECLINE_NOTE), 'decline note')
  assert(m.variableNames('A=1\n# B=2\nexport C=x=y').join(',') === 'A,C', 'names only')
  for (const state of ['claimed-local', 'session', 'preview']) {
    const text = m.envWarning(state, 'run.py', 'r')
    assert(/plain text/.test(text) && /not equivalent to the system credential store/.test(text), state)
  }
})

await check('every variable-taking launch in Ide.tsx goes through a Rust ticket', () => {
  const ide = readFileSync(root + 'src/Ide.tsx', 'utf8')
  for (const command of ['run_file', 'container_run', 'ssh_run', 'debug_start', 'ssh_debug_start', 'profile_start']) {
    const uses = [...ide.matchAll(new RegExp(`'${command}'`, 'g'))]
    assert(uses.length >= 1, command + ' found')
    for (const use of uses) {
      const line = ide.slice(ide.lastIndexOf('\n', use.index), ide.indexOf('\n', use.index))
      assert(line.includes('launchWithEnv('), command + ' launched outside launchWithEnv: ' + line.trim().slice(0, 80))
    }
  }
  assert(!/\benv: vars\.env|dotenv: settings\.loadDotEnv, memory|envToken: [^e]/.test(ide), 'no raw variables or .env flag passed to a launch')
  const helper = ide.slice(ide.indexOf('async function launchWithEnv('), ide.indexOf('async function launchWithEnv(') + 2500)
  assert(helper.includes('forgetPendingState(localStorage') && helper.includes('legacyProof(localStorage'), 'pending check and fresh proof in launchWithEnv')
  const launch = ide.slice(ide.indexOf('async function launch('), ide.indexOf('async function launch(') + 1800)
  assert(/const fresh = prepare \? await prepare\(\) : \{\}\s*\n\s*await invoke\(command, \{ \.\.\.args, \.\.\.fresh/.test(launch), 'the proof is read immediately before the invoke')
})

await check('D-A: a move this page made but couldn’t report is never cancellable, and the cancel handler re-reports it instead', async () => {
  const same = (got, want) => JSON.stringify(got) === JSON.stringify(want)
  // Request, move the folder (succeeds), every report attempt fails.
  const rust = folderRust({ failReports: 99 })
  const storage = new Store()
  let moved = false
  const note = await m.forgetProject(rust.invoke, storage, local, 'delete', async () => { moved = true })
  assert(moved && note === m.REPORT_PENDING_NOTE, 'the report failed: ' + note)
  assert(!rust.log.some(item => item.startsWith('run_env_forget_cancel')), 'nothing cancelled')
  const opId = rust.state.lastOp
  // Rust still says the outcome is unknown, and its folder check can't tell either.
  const item = attentionItem({ state: 'active', phase: 'requested' }, { op: opId, folder: { outcome: 'pending', path: local.root, ack: [], check: 'unavailable' } })
  assert(same(m.attentionActions(item, storage), ['retry']), 'neither Cancel nor the override: ' + JSON.stringify(m.attentionActions(item, storage)))
  const text = m.attentionMessage(item, storage)
  assert(/moved to the trash/.test(text) && /hasn’t finished yet/.test(text) && !/can’t confirm/.test(text), text)
  // Another operation (not this page's move) is unaffected.
  assert(m.attentionActions({ ...item, op: 'someone-else' }, storage).includes('cancel'), 'only the remembered operation')
  // The cancel handler: re-reports the move (still failing here) and never sends the cancel.
  const before = rust.log.length
  let thrown = null
  try { await m.runAttentionAction(rust.invoke, storage, item, 'cancel') } catch (error) { thrown = error }
  const sent = rust.log.slice(before)
  assert(thrown && thrown.code === 'action-not-available', 'refused')
  assert(sent.length > 0 && sent.every(entry => entry === 'run_env_forget_folder:trashed'), 're-reported first, nothing else: ' + sent.join(','))
  // Once a report gets through, Rust records it; still never a cancel.
  rust.state.failReports = 0
  try { await m.runAttentionAction(rust.invoke, storage, item, 'cancel') } catch { /* refused */ }
  assert(rust.state.reported.has(opId) && rust.state.cancelled.size === 0, 'recorded as moved, never cancelled')
  // Restart: reconciliation finishes the forget (isolate, confirm), never cancelling it.
  const logged = rust.log.length
  const notes = await m.reconcile(rust.invoke, storage)
  const after = rust.log.slice(logged)
  assert(after.includes('run_env_forget_isolate') && after.includes('run_env_forget_confirm') && !after.some(entry => entry.startsWith('run_env_forget_cancel')), after.join(','))
  assert(notes.length === 0 && storage.getItem(m.pendingKey(local)) === null, 'finished')
})

await check('T1: when moving the folder throws, the page reports “not moved” but Rust decides; a cancel Rust refuses leaves the forget in place', async () => {
  const log = []
  const invoke = fake((command, { args }) => {
    log.push(command + (args?.value ? ':' + args.value : ''))
    if (command === 'run_env_forget_request') return opStatus(args, { state: 'active', phase: 'requested' })
    // Rust's fresh check found the folder gone: recorded `gone`, whatever was reported.
    if (command === 'run_env_forget_folder') return opStatus(args, { state: 'active', phase: 'requested' }, { folder: { outcome: 'gone', path: args.root, ack: [] } })
    if (command === 'run_env_forget_cancel') throw { code: 'cancel-not-allowed' }
    return null
  })
  const storage = new Store()
  let thrown = null
  try { await m.forgetProject(invoke, storage, local, 'delete', async () => { throw new Error('trash failed late') }) } catch (error) { thrown = error }
  assert(thrown?.message === 'trash failed late', 'the move error is reported')
  assert(log.join(',') === 'run_env_forget_request,run_env_forget_folder:notTrashed,run_env_forget_cancel', log.join(','))
  // The page claims nothing about the folder; Rust's status (gone) drives the attention list.
  const item = attentionItem({ state: 'active', phase: 'requested' }, { folder: { outcome: 'gone', path: local.root, ack: [] } })
  assert(!m.attentionActions(item, storage).includes('cancel'), 'no cancel once Rust found it gone')
})

await check('M2: a forget the kept variables never saw waits for the person: only “Forget them”, no cancel or retry, and the message says why', async () => {
  const same = (got, want) => JSON.stringify(got) === JSON.stringify(want)
  const item = attentionItem({ state: 'active', phase: 'requested', decision: true }, { kind: 'delete', folder: { outcome: 'trashed', path: local.root, ack: [] } })
  assert(same(m.attentionActions(item, new Store()), ['override']), JSON.stringify(m.attentionActions(item, new Store())))
  const text = m.attentionMessage(item, new Store())
  assert(/blocked/.test(text) && /saved later/.test(text) && /won’t delete them on its own/.test(text) && /Forget them/.test(text), text)
  assert(/can’t be recovered/.test(m.DECISION_CONFIRM(local.root)) && /saved later/.test(m.DECISION_CONFIRM(local.root)), 'the confirmation says what is lost')
  // Cancel and retry are refused before reaching Rust.
  for (const action of ['cancel', 'retry']) {
    const invoke = fake(() => { throw new Error('nothing may be sent') })
    let thrown = null
    try { await m.runAttentionAction(invoke, new Store(), item, action) } catch (error) { thrown = error }
    assert(thrown?.code === 'action-not-available' && invoke.calls.length === 0, action)
  }
  // The confirmed decision isolates with the person's override, then confirms.
  const rust = folderRust({ headOp: 'op1' })
  await m.runAttentionAction(rust.invoke, new Store(), item, 'override')
  assert(rust.log.includes('run_env_forget_isolate:override') && rust.log.includes('run_env_forget_confirm'), rust.log.join(','))
  // Reconciliation never isolates it on its own.
  const log = []
  const invoke = fake((command, { args }) => {
    log.push(command)
    if (command === 'run_env_forget_status') return { ops: [], attention: [], projects: [{ root: local.root, hostId: null, ops: [{ op: 'op1', phase: 'requested', kind: 'delete', retry: false, head: true }], joiners: [] }], done: [], forgottenLegacy: [] }
    if (command === 'run_env_forget_isolate') throw { code: args.userOverride ? 'unexpected' : 'decision-needed' }
    return null
  })
  const notes = await m.reconcile(invoke, new Store())
  assert(notes.length === 0 && !log.includes('run_env_forget_confirm') && !log.includes('run_env_forget_cancel'), log.join(','))
  assert(/asks you before deleting them/.test(m.indexMessage('index-lineage-conflict')), 'the record choice says so')
})

await check('F-4: New Project’s automatic cleanup never decides a waiting forget; “Remove all” and “Delete project” are explicit', async () => {
  const sent = []
  const invoke = fake((command, { args }) => {
    sent.push({ command, args })
    if (command === 'run_env_forget_request') return opStatus(args, { state: 'joined', phase: 'requested', target: 'carried' })
    if (command === 'run_env_forget_isolate') throw { code: 'decision-needed' }
    return null
  })
  // New Project's cleanup (explicit = false): the decision note, no error, nothing confirmed.
  const note = await m.forgetProject(invoke, new Store(), local, 'remove', undefined, false, false, null, false)
  assert(note === m.DECISION_NOTE, 'the decision note: ' + note)
  assert(sent[0].args.explicit === false, 'sent as automatic')
  assert(!sent.some(item => item.command === 'run_env_forget_confirm' || item.command === 'run_env_forget_cancel'), sent.map(item => item.command).join(','))
  assert(/won’t delete them unless you choose Forget them/.test(m.DECISION_NOTE), m.DECISION_NOTE)
  // "Remove all" (the default): explicit.
  sent.length = 0
  await m.forgetProject(invoke, new Store(), local, 'remove')
  assert(sent[0].args.explicit === true, 'Remove all is explicit')
  // Home: the New Project path passes explicit: false; Delete project keeps the default (explicit).
  const home = readFileSync(new URL('../src/Home.tsx', import.meta.url), 'utf8')
  assert(/forgetProject\(workspace\.root, \{ kind: 'remove', explicit: false \}\)/.test(home), 'New Project cleanup is automatic')
  assert(/forgetProject\(project\.path, \{ kind: 'delete', between/.test(home) && !/kind: 'delete'[^}]*explicit: false/.test(home), 'Delete project stays explicit')
  // The banner names every way the variables can be deleted.
  const text = m.attentionMessage(attentionItem({ state: 'active', phase: 'requested', decision: true }), new Store())
  assert(/until you choose Forget them \(or remove all of this project’s saved variables, or delete the project, yourself\)/.test(text), text)
})

await check('G-1: the retained banner also covers variables held from two differing copies, and says nothing is lost without a decision', () => {
  const text = m.retainedMessage(2)
  assert(/2 saved sets/.test(text) && /couldn’t reconcile/.test(text) && /unusable/.test(text), text)
  assert(/can’t be restored: enter those variables again/.test(text), 'K-4: says they can’t be used again: ' + text)
  assert(/“Delete them” is global: it deletes all 2 saved sets, across every project/.test(text), 'N-3: the deletion scope is global: ' + text)
  assert(/set-aside records stop being choices/.test(text), 'N-3: deleting also removes set-aside records as choices: ' + text)
  assert(/1 saved set of run variables is kept/.test(m.retainedMessage(1)), m.retainedMessage(1))
})

await check('R-1: an interrupted explicit “Remove all” is re-requested as explicit after a restart; an automatic cleanup stays automatic', async () => {
  // First run: request and isolation go through, confirming is interrupted.
  const first = (failConfirm) => fake((command, { args }) => {
    if (command === 'run_env_forget_request') return opStatus(args, { state: 'active', phase: 'requested' })
    if (command === 'run_env_forget_isolate') return opStatus(args, { state: 'active', phase: 'isolated' })
    if (command === 'run_env_forget_confirm') { if (failConfirm) throw { code: 'index-unwritable' }; return opStatus(args, { state: 'settled', outcome: 'done' }) }
    return null
  })
  // After the restart Rust no longer has the operation (its record was replaced).
  const restarted = () => {
    const sent = []
    const invoke = fake((command, { args }) => {
      sent.push({ command, args })
      if (command === 'run_env_forget_status') return { ops: [], attention: [], projects: [], done: [], forgottenLegacy: [] }
      if (command === 'run_env_forget_request') return opStatus(args, { state: 'active', phase: 'requested' })
      if (command === 'run_env_forget_isolate') return opStatus(args, { state: 'active', phase: 'isolated' })
      if (command === 'run_env_forget_confirm') return opStatus(args, { state: 'settled', outcome: 'done' })
      return null
    })
    return { invoke, sent }
  }
  for (const [explicit, label] of [[true, 'Remove all'], [false, 'New Project cleanup']]) {
    const storage = new Store()
    let thrown = null
    try { await m.forgetProject(first(true), storage, local, 'remove', undefined, false, false, null, explicit) } catch (error) { thrown = error }
    assert(thrown, label + ': interrupted')
    const saved = JSON.parse(storage.getItem(m.pendingKey(local)))
    assert(saved.explicit === explicit && typeof saved.opId === 'string', label + ': remembered: ' + JSON.stringify(saved))
    const { invoke, sent } = restarted()
    const notes = await m.reconcile(invoke, storage)
    const request = sent.find(item => item.command === 'run_env_forget_request')
    assert(request && request.args.opId === saved.opId, label + ': the same operation is re-requested')
    assert(request.args.explicit === explicit, label + ': explicitness kept: ' + JSON.stringify(request.args))
    assert(sent.some(item => item.command === 'run_env_forget_confirm') && notes.length === 0 && storage.getItem(m.pendingKey(local)) === null, label + ': finished')
  }
  // A pending record from before this change (no flag) is re-requested as automatic.
  const legacy = new Store({ [m.pendingKey(local)]: JSON.stringify({ opId: 'old-op' }) })
  const { invoke, sent } = restarted()
  await m.reconcile(invoke, legacy)
  assert(sent.find(item => item.command === 'run_env_forget_request').args.explicit === false, 'no flag: automatic')
})

await check('nothing was printed', () => { assert(printed.length === 0, printed.join('; ')) })

for (const failure of failures) out('FAIL ' + failure)
out(`${passed} / ${passed + failures.length} run-env checks pass`)
process.exit(failures.length ? 1 : 0)
