// Run configurations: program arguments (kept here, per project) and environment variables (kept by
// Rust in the system credential store; see src-tauri/src/run_env.rs). Rust decides everything
// about the variables: where they are, whether a launch may use them, and when. The page only:
//   - keeps the arguments under a v2 key (local and remote projects at the same path apart),
//   - reads the old shared settings (`still.runconfig.<root>`, from earlier versions) fresh and
//     hands them to Rust, and removes a path from them only when Rust's record allows it,
//   - asks Rust for a launch ticket right before each launch, and passes only the ticket (plus, for
//     old plain text claimed by this project, a tag proving the value is unchanged),
//   - runs the forget handshake and reconciles it at start-up.
// Nothing here logs: no values, no tokens, no error text that might carry a value.

export interface Project { root: string; hostId?: string | null }
export interface FileRef { root: string; hostId: string | null; path: string }
export interface LegacyIn { root: string; args: string | null; env: string | null }
export interface Block { code: string; reason?: string | null; detail?: Record<string, unknown> | null }
export interface LegacyView {
  state: string; round: number; tag: string; salt: string; byKind?: string | null
  mine: boolean; declined: boolean; acknowledged: boolean; op?: string | null
  action?: 'remove' | 'finish-claim' | 'finish-delete' | null; candidates: string[]
}
/** Rust's record revision: its lineage (a record's identity), sequence, checksum and the lineages it replaced. */
export interface Revision { lineage: string; seq: number; sum: string; predecessors: string[] }
export interface Resolved { state: string; block?: Block | null; token?: string | null; proofSalt?: string | null; legacy?: LegacyView | null; revision?: Revision | null }
export interface Inspect { state: string; block?: Block | null; text?: string | null; rev: number; dotenv: boolean; destination?: string | null; legacy?: LegacyView | null; revision?: Revision | null }
export interface LaunchRequest { kind: 'run' | 'build' | 'debug' | 'profile'; target: 'local' | 'container' | 'ssh'; memory?: boolean }
type Invoke = <T>(command: string, args: Record<string, unknown>) => Promise<T>
type Storage = Pick<globalThis.Storage, 'getItem' | 'setItem' | 'removeItem'> & { key?: (index: number) => string | null; length?: number }

/** States in which a launch may go ahead (with a warning for `session` and `claimed-local`). */
export const RUN_ALLOWED = ['secure', 'session', 'claimed-local', 'none']

// ---- keys ----

export function argsKey({ root, hostId }: Project): string {
  return hostId ? 'still.runconfig.v2.ssh.' + JSON.stringify([hostId, root]) : 'still.runconfig.v2.local.' + JSON.stringify([root])
}
export function legacyKey(root: string): string {
  return 'still.runconfig.' + root
}
export function pendingKey({ root, hostId }: Project): string {
  return 'still.runenv.forgetPending.' + JSON.stringify([hostId ? 'remote' : 'local', root, hostId ?? null])
}
/** The plain-number mark from earlier builds: still read as evidence of earlier use and a floor. */
export const SEQ_KEY = 'still.runenv.indexSeq'
/** Per-window high-water keys (one per page instance, so windows never overwrite each other). */
export const HW_PREFIX = 'still.runenv.hw.'
const INSTANCE = (() => { try { return Array.from(crypto.getRandomValues(new Uint8Array(8)), byte => byte.toString(16).padStart(2, '0')).join('') } catch { return String(Date.now()) } })()
const HW_KEEP = 8

export function fileRef(project: Project, path: string): FileRef {
  return { root: project.root, hostId: project.hostId ?? null, path }
}

/** Reads, changes and writes one key, then reads it back; false when the change didn't stick. */
function update(storage: Storage, key: string, change: (value: Record<string, unknown>) => Record<string, unknown> | null): boolean {
  try {
    const raw = storage.getItem(key)
    let value: Record<string, unknown> = {}
    if (raw) { const parsed = JSON.parse(raw); if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) value = parsed }
    const next = change(value)
    if (next === null) { storage.removeItem(key); return storage.getItem(key) === null }
    const text = JSON.stringify(next)
    storage.setItem(key, text)
    return storage.getItem(key) === text
  } catch { return false }
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {}
}

// ---- program arguments ----

export function readArgs(storage: Storage, project: Project): Record<string, string> {
  try {
    const value = record(JSON.parse(storage.getItem(argsKey(project)) ?? '{}'))
    return Object.fromEntries(Object.entries(record(value.args)).filter(([, args]) => typeof args === 'string')) as Record<string, string>
  } catch { return {} }
}
export function writeArgs(storage: Storage, project: Project, args: Record<string, string>): boolean {
  return update(storage, argsKey(project), value => ({ ...value, args }))
}

// ---- old shared settings ----

/** The old shared settings for one path, read fresh; null when there are none. */
export function readLegacy(storage: Storage, root: string, path: string): LegacyIn | null {
  let raw: string | null
  try { raw = storage.getItem(legacyKey(root)) } catch { return null }
  if (!raw) return null
  try {
    const value = record(JSON.parse(raw))
    const args = record(value.args)[path], env = record(value.env)[path]
    const pick = (item: unknown) => typeof item === 'string' && item.trim() ? item : null
    if (pick(args) === null && pick(env) === null) return null
    return { root, args: typeof args === 'string' ? args : null, env: typeof env === 'string' ? env : null }
  } catch { return null }
}

/** Removes exactly one path from the old shared settings (one write, read back). */
export function removeLegacyPath(storage: Storage, root: string, path: string): boolean {
  const done = update(storage, legacyKey(root), value => {
    const args = { ...record(value.args) }, env = { ...record(value.env) }
    delete args[path]; delete env[path]
    const rest = { ...value, args, env }
    return Object.keys(args).length || Object.keys(env).length || Object.keys(value).some(key => key !== 'args' && key !== 'env') ? rest : null
  })
  return done && readLegacy(storage, root, path) === null
}

/** The tag Rust compares: SHA-256(salt ‖ enc(args) ‖ enc(env)), enc = u64 LE length + UTF-8. */
export async function legacyTag(saltHex: string, args: string | null, env: string | null): Promise<string> {
  const parts: Uint8Array[] = [Uint8Array.from((saltHex.match(/../g) ?? []).map(byte => parseInt(byte, 16)))]
  for (const part of [args, env]) {
    const length = new Uint8Array(8)
    if (part === null) { length.fill(0xff); parts.push(length); continue }
    const bytes = new TextEncoder().encode(part)
    new DataView(length.buffer).setBigUint64(0, BigInt(bytes.length), true)
    parts.push(length, bytes)
  }
  const all = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0))
  let at = 0
  for (const part of parts) { all.set(part, at); at += part.length }
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', all))
  return Array.from(digest, byte => byte.toString(16).padStart(2, '0')).join('')
}

/** The proof for a plain-text launch, computed from local storage read just now. */
export async function legacyProof(storage: Storage, root: string, path: string, salt: string): Promise<string> {
  const now = readLegacy(storage, root, path)
  return legacyTag(salt, now?.args ?? null, now?.env ?? null)
}

// ---- the record's high-water keys ----

export interface HighWater { lineage: string; seq: number; sum: string; retired: string[] }

function readKeys(storage: Storage): { key: string; value: HighWater; at: number }[] {
  const out: { key: string; value: HighWater; at: number }[] = []
  try {
    const count = storage.length ?? 0
    for (let index = 0; index < count; index++) {
      const key = storage.key?.(index) ?? ''
      if (!key.startsWith(HW_PREFIX)) continue
      try {
        const value = record(JSON.parse(storage.getItem(key) ?? ''))
        if (typeof value.lineage !== 'string' || !Number.isSafeInteger(value.seq) || typeof value.sum !== 'string') continue
        const retired = Array.isArray(value.retired) ? value.retired.filter((item): item is string => typeof item === 'string') : []
        out.push({ key, value: { lineage: value.lineage, seq: value.seq as number, sum: value.sum, retired }, at: Number(value.at) || 0 })
      } catch { /* unreadable: ignored */ }
    }
  } catch { /* storage unavailable */ }
  return out
}

/** Records the revision Rust reported in this window's key: the lineage followed, the highest
 *  sequence seen in it, and every lineage it replaced (never accepted again). Older keys of other
 *  windows are kept, at most a few, newest first. Only a hint: Rust decides. */
export function rememberRevision(storage: Storage, revision: Revision | null | undefined) {
  // Number 0 is the empty record of a new installation, which was never written.
  if (!revision || !revision.lineage || !revision.seq) return
  try {
    const key = HW_PREFIX + INSTANCE
    const all = readKeys(storage)
    const mine = all.find(item => item.key === key)?.value
    const retired = new Set([...(mine?.retired ?? []), ...revision.predecessors])
    if (mine && mine.lineage !== revision.lineage && revision.predecessors.includes(mine.lineage)) retired.add(mine.lineage)
    const keep = mine && mine.lineage === revision.lineage && mine.seq >= revision.seq ? mine : { lineage: revision.lineage, seq: revision.seq, sum: revision.sum, retired: [] }
    storage.setItem(key, JSON.stringify({ ...keep, retired: [...retired].slice(-32), at: Date.now() }))
    const others = all.filter(item => item.key !== key).sort((a, b) => b.at - a.at)
    for (const item of others.slice(HW_KEEP - 1)) storage.removeItem(item.key)
  } catch { /* only a hint */ }
}

/** What the page remembers that shows Still kept a record here before (sent to Rust at start-up
 *  and with each choice). Program arguments show nothing: they're written for every opened project,
 *  whether or not it ever had variables. */
export function evidence(storage: Storage): { highWater: number | null; priorUse: boolean; keys: HighWater[] } {
  let highWater: number | null = null
  try { const raw = storage.getItem(SEQ_KEY); const value = Number(raw); highWater = raw && Number.isSafeInteger(value) && value > 0 ? value : null } catch { /* unreadable: no hint */ }
  let priorUse = false, marks = 0
  try {
    const count = storage.length ?? 0
    for (let index = 0; index < count; index++) {
      const key = storage.key?.(index) ?? ''
      if (key.startsWith('still.runenv.forgetPending.')) { priorUse = true; break }
      if (key.startsWith(HW_PREFIX)) marks++
    }
  } catch { /* unreadable */ }
  // A key for number 0 (kept by versions up to 0.9.46) is a record that was never written.
  const read = readKeys(storage)
  if (marks > read.length) priorUse = true // One can't be read: it may have been about a real record.
  const keys = read.map(item => item.value).filter(key => key.seq > 0 || key.retired.length)
  return { highWater, priorUse: priorUse || highWater !== null || keys.length > 0, keys }
}

// ---- the record's state and the person's choice ----

export interface Candidate { where: string; lineage: string; seq: number; sum: string; projects: number }
/** `retained`: saved variable sets that only set-aside records refer to (kept, unusable, until the person deletes them). */
export interface IndexState { status: string; revision?: Revision | null; notice?: string | null; basis: string; candidates: Candidate[]; retained?: number }

export async function openIndex(invoke: Invoke, storage: Storage): Promise<IndexState> {
  const state = await invoke<IndexState>('run_env_index_open', { evidence: evidence(storage) })
  rememberRevision(storage, state.revision)
  return state
}

/** The person's choice, against the state they saw (`basis`). When the record changed meanwhile,
 *  nothing is written and the fresh state comes back to be shown again. */
export async function chooseIndex(invoke: Invoke, storage: Storage, seen: IndexState, choice: 'new' | 'use' | 'retry', target?: Candidate): Promise<{ applied: boolean; state: IndexState }> {
  const outcome = await invoke<{ applied: boolean; state: IndexState }>('run_env_index_choose', {
    args: { choice, basis: seen.basis, target: target ? { lineage: target.lineage, seq: target.seq, sum: target.sum } : null, evidence: evidence(storage) },
  })
  rememberRevision(storage, outcome.state.revision)
  return outcome
}

// ---- launches ----

/** Asks Rust for a launch ticket. The old shared settings for the path go along, read just now. */
export async function resolveLaunch(invoke: Invoke, storage: Storage, project: Project, path: string, launch: LaunchRequest): Promise<Resolved> {
  const legacy = readLegacy(storage, project.root, path)
  const resolved = await invoke<Resolved>('run_env_resolve', { file: fileRef(project, path), launch, legacy: legacy ?? (await hasLegacyRecord(storage, project.root)) })
  rememberRevision(storage, resolved.revision)
  return resolved
}

/** Old data gone but a record may exist: Rust still needs the root to find it. */
async function hasLegacyRecord(_storage: Storage, root: string): Promise<LegacyIn> {
  return { root, args: null, env: null }
}

/** Fails closed: 'pending' or 'unreadable' means don't launch. Only defence in depth; Rust decides. */
export function forgetPendingState(storage: Storage, project: Project): 'none' | 'pending' | 'unreadable' {
  try {
    const raw = storage.getItem(pendingKey(project))
    if (raw === null) return 'none'
    const value = record(JSON.parse(raw))
    return typeof value.opId === 'string' ? 'pending' : 'unreadable'
  } catch { return 'unreadable' }
}

/** The code inside a refused launch's error message ("Not started: RUNENV:<code>"). */
export function refusalCode(error: unknown): string | null {
  const text = typeof error === 'string' ? error : error instanceof Error ? error.message : String(error)
  return /RUNENV:([a-z-]+)/.exec(text)?.[1] ?? null
}
/** Refusals that only need a fresh ticket (retried once, visibly). */
export const RETRY_ONCE = ['ticket-missing', 'ticket-expired', 'settings-changed']

// ---- the dialog ----

export async function inspect(invoke: Invoke, storage: Storage, project: Project, path: string): Promise<Inspect> {
  const legacy = readLegacy(storage, project.root, path) ?? { root: project.root, args: null, env: null }
  const result = await invoke<Inspect>('run_env_inspect', { file: fileRef(project, path), legacy })
  rememberRevision(storage, result.revision)
  return result
}

export async function save(invoke: Invoke, storage: Storage, project: Project, path: string, text: string, expectedRev: number, replaceToken?: string | null) {
  const legacy = readLegacy(storage, project.root, path) ?? { root: project.root, args: null, env: null }
  return invoke<{ state: string; rev: number; reason?: string | null }>('run_env_save', { file: fileRef(project, path), legacy, text, expectedRev, replaceToken: replaceToken ?? null })
}

export function newOpId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16))
  return Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('')
}

/** One explicit action on a path's old shared settings. */
export async function legacyAction(invoke: Invoke, storage: Storage, project: Project, path: string, action: string, extra: Record<string, unknown> = {}) {
  const legacy = readLegacy(storage, project.root, path) ?? { root: project.root, args: null, env: null }
  return invoke<unknown>('run_env_legacy', { action, args: { file: fileRef(project, path), legacy, ...extra } })
}

/** After Rust verified a claim (`migrated`): arguments into this project's settings, the path out of
 *  the old key (only if Rust allows it), then the record finished. Each step is idempotent. */
export async function finishClaim(invoke: Invoke, storage: Storage, project: Project, path: string, opId: string): Promise<boolean> {
  const old = readLegacy(storage, project.root, path)
  if (old?.args) { const args = readArgs(storage, project); if (args[path] === undefined) writeArgs(storage, project, { ...args, [path]: old.args }) }
  return removeThenFinish(invoke, storage, project, path, opId)
}

export async function removeThenFinish(invoke: Invoke, storage: Storage, project: Project, path: string, opId: string): Promise<boolean> {
  const allowed = await legacyAction(invoke, storage, project, path, 'check', { opId })
  if (allowed !== true) return false
  if (readLegacy(storage, project.root, path) !== null && !removeLegacyPath(storage, project.root, path)) return false
  await legacyAction(invoke, storage, project, path, 'finish', { opId })
  return true
}

/** The person's explicit decision to delete the variables kept for set-aside records. */
export async function discardRetained(invoke: Invoke, storage: Storage): Promise<IndexState> {
  const state = await invoke<IndexState>('run_env_index_discard_retained', {})
  rememberRevision(storage, state.revision)
  return state
}

/** Fixed wording for the record dialog (no values). Every statement is what Rust actually does. */
export function indexMessage(status: string): string {
  switch (status) {
    case 'index-lost': return 'Still’s record of saved run variables is missing (its app data may have been deleted). Still can’t tell which files had variables, and can’t find, use or delete them; they may still be in the system credential store under “dev.still.editor”. Files that had variables will run without them until you enter them again.'
    case 'index-damaged': return 'Still’s record of saved run variables can’t be read. Starting a new record keeps the damaged files for inspection. Variables saved earlier become unusable and stay in the system credential store, where Still can’t find or delete them.'
    case 'index-lineage-conflict': return 'Still found two different records of saved run variables and can’t tell which one is current. Choose the record to keep. The other one is set aside: Still never uses it on its own. Variables saved only in it stay in the system credential store, unusable, so it can still be chosen if Still asks again; you can delete them afterwards. Writes that hadn’t finished in it are cleaned up. If the other record was forgetting a project’s variables, that project’s variables in the kept record are blocked, not deleted: Still asks you before deleting them.'
    default: return 'Still’s record of saved run variables is older than expected (it may have been restored from a backup). Using it loses changes made after that point: a project forgotten after that point can get its variables back if their deletion hadn’t finished, so forget it again if needed. Starting a new record sets the current one aside: its variables stay in the system credential store, unusable, until you delete them.'
  }
}

export function candidateLabel(candidate: Candidate): string {
  const where = candidate.where === 'main' ? 'main record' : candidate.where === 'backup' ? 'backup record' : 'record set aside earlier'
  return `Use the ${where} (${candidate.projects} project${candidate.projects === 1 ? '' : 's'})`
}

export function retainedMessage(count: number): string {
  const sets = `${count} saved set${count === 1 ? '' : 's'}`
  return `${sets} of run variables ${count === 1 ? 'is' : 'are'} kept, unusable, in the system credential store. Sets from a record that was set aside can come back if you choose that record when Still asks. Sets from two copies Still couldn’t reconcile can’t be restored: enter those variables again. “Delete them” is global: it deletes all ${sets}, across every project, and set-aside records stop being choices.`
}

// ---- forget ----

export interface OpVariables { state: 'active' | 'queued' | 'joined' | 'settled' | 'unknown'; phase?: 'requested' | 'isolated' | null; target?: string | null; outcome?: 'done' | 'done-via' | 'cancelled' | null; via?: string | null; isolatedBy?: string | null; decision?: boolean }
export interface OpFolder { outcome: 'pending' | 'trashed' | 'notTrashed' | 'gone'; path: string; ack: string[]; check?: 'present' | 'absent' | 'unavailable' | null; reason?: string | null }
/** Every forget command answers with the operation's full status. */
export interface OpStatus { op: string; root: string; hostId?: string | null; kind: 'remove' | 'delete'; retry: boolean; variables: OpVariables; folder?: OpFolder | null; attention: ('variables' | 'folder')[]; revision?: Revision | null }
export interface ForgetStatus {
  ops: OpStatus[]; attention: OpStatus[]; done: { op: string; cancelled: boolean }[]
  projects: { root: string; hostId: string | null; ops: { op: string; phase: string; kind: string; retry: boolean; head: boolean }[]; joiners: { op: string; target: string; kind: string }[] }[]
  forgottenLegacy: { root: string; path: string; op: string | null }[]; revision?: Revision | null
}
interface ForgetArgs { root: string; hostId: string | null; opId: string; kind: 'remove' | 'delete'; retry: boolean; folderPath: string | null; onBehalfOf?: string | null; userOverride?: boolean; value?: string | null; explicit?: boolean }

/** The code of a refusal from Rust (a `Block`), or null. */
export function blockCode(error: unknown): string | null {
  return error && typeof error === 'object' && typeof (error as Block).code === 'string' ? (error as Block).code : refusalCode(error)
}

async function forgetCall(invoke: Invoke, storage: Storage, command: string, args: ForgetArgs): Promise<OpStatus> {
  const status = await invoke<OpStatus>(command, { args })
  rememberRevision(storage, status.revision)
  return status
}

/** F-4: an automatic request (New Project cleaning up its path) joined a forget that waits for the
 *  person's decision: it doesn't decide it. */
export const DECISION_NOTE = 'Saved run variables left at this path are blocked: another copy of Still’s record was forgetting them, and some may have been saved later. Still won’t delete them unless you choose Forget them in the message about them.'
export const QUEUED_NOTE = 'Another forget operation for this project is being finished first; this one continues after it.'
export const REPORT_PENDING_NOTE = 'The folder was moved to the trash, but Still couldn’t record that yet. Its saved run variables stay blocked; Still finishes forgetting them as soon as it can, or you can choose what to do in the message about it.'

/** What the page remembers about its own forget: the operation, and whether it already moved the
 *  folder to the trash (so a report that failed can be made again). */
function readPending(storage: Storage, project: Project): { opId: string | null; trashed: boolean } {
  try {
    const value = record(JSON.parse(storage.getItem(pendingKey(project)) ?? 'null'))
    return { opId: typeof value.opId === 'string' ? value.opId : null, trashed: value.trashed === true }
  } catch { return { opId: null, trashed: false } }
}

/** Reports the folder outcome, retrying a few times; true once Rust has recorded it. */
async function reportFolder(invoke: Invoke, storage: Storage, args: ForgetArgs, value: 'trashed' | 'notTrashed', attempts = 3): Promise<boolean> {
  for (let attempt = 0; attempt < attempts; attempt++) {
    try { await forgetCall(invoke, storage, 'run_env_forget_folder', { ...args, value }); return true } catch {
      if (attempt + 1 < attempts) await new Promise(resolve => setTimeout(resolve, 200 * (attempt + 1)))
    }
  }
  return false
}

/** The forget handshake (B3).
 *  - remove: request → isolate → clean up → confirm.
 *  - delete, first attempt: request → `between` (move the folder to the trash) → report → isolate →
 *    clean up → confirm. Moving the folder and reporting it are separate steps: if the move fails,
 *    the folder is reported not trashed and the request cancelled (nothing lost) and the error is
 *    thrown; once the folder has moved the request is never cancelled. A report that keeps failing
 *    is remembered (`trashed`) and made again by reconciliation, which then finishes the forget.
 *  - retry (`retry`): request or join → isolate → `between` → report → clean up → confirm.
 *  A request made while another one for the project is still `requested` joins it: the page then
 *  finishes that operation (isolating it on its own behalf when allowed). A request queued behind an
 *  operation that is already isolated returns QUEUED_NOTE and is finished from the attention list.
 *  `deleteLegacy` also deletes the old shared settings for this folder (W2, ticked by the person). */
export async function forgetProject(invoke: Invoke, storage: Storage, project: Project, kind: 'delete' | 'remove', between?: () => Promise<void>, deleteLegacy = false, retry = false, folderPath?: string | null, explicit = true): Promise<string | null> {
  const opId = newOpId()
  // `explicit`: the person asked for this forget ("Remove all", "Delete project"). Only such a
  // request decides a forget that waits for their decision (F-4); New Project's cleanup passes false.
  const own: ForgetArgs = { root: project.root, hostId: project.hostId ?? null, opId, kind, retry, folderPath: kind === 'delete' ? (folderPath ?? project.root) : null, explicit }
  const requested = await forgetCall(invoke, storage, 'run_env_forget_request', own)
  const joined = requested.variables.state === 'joined'
  const target: ForgetArgs = joined ? { ...own, opId: requested.variables.target ?? opId, onBehalfOf: opId } : own
  if (kind === 'delete' && !retry && between) {
    try { await between() } catch (error) {
      // The folder didn't move: nothing is lost by cancelling (a joiner can't be cancelled; the
      // operation it joined continues on its own).
      await reportFolder(invoke, storage, own, 'notTrashed', 1)
      if (!joined) await invoke('run_env_forget_cancel', { args: own }).catch(() => {})
      throw error
    }
    // The folder is in the trash: from here on the request is never cancelled.
    update(storage, pendingKey(project), () => ({ opId, trashed: true, explicit }))
    if (!(await reportFolder(invoke, storage, own, 'trashed'))) return REPORT_PENDING_NOTE
  }
  try { await forgetCall(invoke, storage, 'run_env_forget_isolate', target) } catch (error) {
    if (blockCode(error) === 'forget-queued') { update(storage, pendingKey(project), value => ({ ...value, opId, explicit })); return QUEUED_NOTE }
    if (blockCode(error) === 'decision-needed') return DECISION_NOTE
    throw error
  }
  // Only now a reminder for the page (unless the move was already remembered): Rust blocks this project.
  // R-1: whether this was the person's own request is remembered with it, so a re-request after
  // Rust lost the operation keeps it (and an automatic one stays automatic).
  update(storage, pendingKey(project), value => ({ ...value, opId, explicit }))
  if (kind === 'delete' && retry && between) {
    try { await between(); await reportFolder(invoke, storage, own, 'trashed') } catch { await reportFolder(invoke, storage, own, 'notTrashed', 1) }
  }
  return finishIsolated(invoke, storage, project, target, deleteLegacy)
}

async function finishIsolated(invoke: Invoke, storage: Storage, project: Project, target: ForgetArgs, deleteLegacy: boolean): Promise<string | null> {
  await cleanUp(invoke, storage, project, deleteLegacy)
  const done = await forgetCall(invoke, storage, 'run_env_forget_confirm', target)
  try { storage.removeItem(pendingKey(project)) } catch { /* reconciled later */ }
  return done.attention.includes('folder') ? folderMessage(done) : null
}

/** FE-1: this project's own settings, the old paths whose plain-text owner was forgotten, and (if
 *  the person asked) the folder's old shared settings. Idempotent. */
async function cleanUp(invoke: Invoke, storage: Storage, project: Project, deleteLegacy: boolean) {
  try { storage.removeItem(argsKey(project)) } catch { /* retried by reconciliation */ }
  const status = await invoke<ForgetStatus>('run_env_forget_status', { opIds: [] })
  for (const item of status.forgottenLegacy ?? []) {
    if (item.root !== project.root || !item.op) continue
    await removeThenFinish(invoke, storage, { root: item.root, hostId: project.hostId }, item.path, item.op).catch(() => false)
  }
  if (deleteLegacy) {
    let paths: string[] = []
    try { const value = record(JSON.parse(storage.getItem(legacyKey(project.root)) ?? '{}')); paths = [...new Set([...Object.keys(record(value.args)), ...Object.keys(record(value.env))])] } catch { paths = [] }
    for (const path of paths) {
      try {
        const view = await legacyAction(invoke, storage, project, path, 'status') as LegacyView | null
        if (!view || view.state !== 'open') continue
        const opId = newOpId()
        await legacyAction(invoke, storage, project, path, 'begin', { op: 'delete', round: view.round, tag: view.tag, opId })
        await removeThenFinish(invoke, storage, project, path, opId)
      } catch { /* left for the person to decide */ }
    }
  }
}

/** Start-up and before opening a root: finish every forget the record or the page knows about.
 *  Head operations are finished in order (a first-attempt delete whose folder outcome is unknown
 *  is left for the person); the page's own records are cleaned up when done, or requested again as
 *  a retry when Rust doesn't know them. */
export async function reconcile(invoke: Invoke, storage: Storage): Promise<string[]> {
  const pending: { key: string; project: Project; opId: string | null; explicit: boolean }[] = []
  try {
    const count = storage.length ?? 0
    for (let index = 0; index < count; index++) {
      const key = storage.key?.(index) ?? ''
      if (!key.startsWith('still.runenv.forgetPending.')) continue
      let project: Project | null = null, opId: string | null = null, explicit = false
      try { const [, root, hostId] = JSON.parse(key.slice('still.runenv.forgetPending.'.length)); project = { root, hostId } } catch { project = null }
      try { const value = record(JSON.parse(storage.getItem(key) ?? '')); opId = typeof value.opId === 'string' ? value.opId : null; explicit = value.explicit === true } catch { opId = null }
      if (project) pending.push({ key, project, opId, explicit })
      else try { storage.removeItem(key) } catch { /* unreadable */ }
    }
  } catch { /* storage unavailable: Rust's state still blocks */ }
  const status = await invoke<ForgetStatus>('run_env_forget_status', { opIds: pending.flatMap(item => item.opId ? [item.opId] : []) })
  rememberRevision(storage, status.revision)
  const notes: string[] = []
  for (const item of status.projects) {
    const project = { root: item.root, hostId: item.hostId }
    const head = item.ops.find(op => op.head)
    if (!head) continue
    const args: ForgetArgs = { root: item.root, hostId: item.hostId, opId: head.op, kind: head.kind === 'delete' ? 'delete' : 'remove', retry: head.retry, folderPath: null }
    try {
      if (head.phase === 'requested') {
        // This page moved the folder but couldn't report it: report it now (for its own
        // operation, which is the head or one of its joiners).
        const mine = readPending(storage, project)
        let onBehalfOf: string | null = null
        if (mine.trashed && mine.opId) {
          const ownArgs: ForgetArgs = { ...args, opId: mine.opId, kind: 'delete', retry: false }
          if (await reportFolder(invoke, storage, ownArgs, 'trashed') && mine.opId !== head.op) onBehalfOf = mine.opId
        }
        try { await forgetCall(invoke, storage, 'run_env_forget_isolate', { ...args, onBehalfOf }) } catch (error) {
          // Shown with its actions in the attention list; no separate note.
          if (blockCode(error) === 'trash-first' || blockCode(error) === 'decision-needed') continue
          throw error
        }
      }
      await finishIsolated(invoke, storage, project, args, false)
    } catch { notes.push(`Forgetting the saved run variables for ${item.root} didn’t finish; Still will try again.`) }
  }
  for (const item of pending) {
    const done = status.done.find(entry => entry.op === item.opId)
    const active = status.projects.some(entry => entry.root === item.project.root && (entry.hostId ?? null) === (item.project.hostId ?? null))
    if (done) { if (!done.cancelled) await cleanUp(invoke, storage, item.project, false).catch(() => {}); try { storage.removeItem(item.key) } catch { /* next time */ } }
    else if (!active && item.opId) {
      try {
        // R-1: the re-request is explicit only if the page's original request was (never by default).
        const args: ForgetArgs = { root: item.project.root, hostId: item.project.hostId ?? null, opId: item.opId, kind: 'remove', retry: true, folderPath: null, explicit: item.explicit }
        const requested = await forgetCall(invoke, storage, 'run_env_forget_request', args)
        const target = requested.variables.state === 'joined' ? { ...args, opId: requested.variables.target ?? item.opId, onBehalfOf: item.opId } : args
        await forgetCall(invoke, storage, 'run_env_forget_isolate', target)
        await finishIsolated(invoke, storage, item.project, target, false)
      } catch { notes.push(`Forgetting the saved run variables for ${item.project.root} didn’t finish; Still will try again.`) }
    }
  }
  return notes
}

// ---- the attention list ----

/** One line for an operation that needs the person (fixed text, no values). A folder that is gone
 *  is never described as trashed or moved: Still only knows it is no longer there. */
export function folderMessage(status: OpStatus): string {
  const folder = status.folder
  if (!folder) return `Forgetting the saved run variables for ${status.root} hasn’t finished.`
  const unknown = folder.check === 'unavailable' ? ` Still couldn’t check the folder${folder.reason ? ` (${folder.reason})` : ''}.` : ''
  switch (folder.outcome) {
    case 'notTrashed': return `The saved run variables for ${status.root} were forgotten, but its folder couldn’t be moved to the trash. It may still be at ${folder.path}.${unknown}`
    case 'pending': return `The saved run variables for ${status.root} were forgotten. Still doesn’t know whether its folder at ${folder.path} was moved to the trash.${unknown}`
    case 'gone': return `The folder of ${status.root} is no longer at ${folder.path}.`
    default: return `The project at ${status.root} was moved to the trash.`
  }
}

/** The folder is recorded as moved to the trash, or found gone: the forget can no longer be cancelled. */
export function folderMoved(status: OpStatus): boolean {
  return status.folder?.outcome === 'trashed' || status.folder?.outcome === 'gone'
}

/** This page moved the folder of this operation to the trash but Rust hasn't recorded it yet (the
 *  report failed). The page's knowledge counts as much as Rust's: never cancellable. */
export function movedByThisPage(storage: Storage | undefined, status: OpStatus): boolean {
  if (!storage) return false
  const mine = readPending(storage, { root: status.root, hostId: status.hostId ?? null })
  return mine.trashed && mine.opId === status.op
}

/** M2: a forget that the record holding this project's variables never saw. */
export const DECISION_CONFIRM = (root: string) => `Forget the saved run variables for ${root}? Another copy of Still’s record had started forgetting them. Some of them may have been saved later; they are deleted from the system credential store either way and can’t be recovered.`

export function attentionMessage(status: OpStatus, storage?: Storage): string {
  if (status.attention.includes('variables') && status.variables.decision) {
    return `The saved run variables for ${status.root} are blocked: another copy of Still’s record of saved variables was forgetting them, and this copy didn’t know. Some of them may have been saved later, so Still won’t delete them on its own. They stay blocked until you choose Forget them (or remove all of this project’s saved variables, or delete the project, yourself).`
  }
  if (status.attention.includes('variables')) {
    if (status.variables.state === 'queued') return `Forgetting the saved run variables for ${status.root} is waiting for another operation on the same project.`
    const byPage = !folderMoved(status) && movedByThisPage(storage, status)
    if (status.kind === 'delete' && status.variables.phase === 'requested' && (folderMoved(status) || byPage)) {
      // Folder moved (or gone), isolation still pending: Still finishes it; it can't be cancelled.
      const where = status.folder?.outcome === 'trashed' || byPage ? 'was moved to the trash' : `is no longer at ${status.folder?.path ?? status.root}`
      return `The folder of ${status.root} ${where}, but forgetting its saved run variables hasn’t finished yet. They stay blocked until it does; Still finishes it automatically, or choose Try again.`
    }
    if (status.kind === 'delete' && !status.retry && status.variables.phase === 'requested') return `Deleting the project at ${status.root} didn’t finish: Still can’t confirm its folder was moved to the trash, so its saved run variables are blocked but not yet forgotten.`
    return `Forgetting the saved run variables for ${status.root} hasn’t finished; Still is finishing it.`
  }
  return folderMessage(status)
}

export type AttentionAction = 'retry' | 'cancel' | 'override' | 'keep-folder' | 'stop-checking'

/** The actions an attention item offers: only ones Rust will actually accept in its current state.
 *  - retry: finish an operation that can make progress (not one queued behind another);
 *  - cancel: only an operation of its own (not a joiner) that is still `requested` and whose folder
 *    isn't recorded as moved or gone;
 *  - override: only the head first-attempt delete whose folder outcome is still unknown;
 *  - keep-folder / stop-checking: only for a folder that needs attention once the variables are done. */
export function attentionActions(status: OpStatus, storage?: Storage): AttentionAction[] {
  const actions: AttentionAction[] = []
  const v = status.variables
  // M2: only the explicit decision (no retry: Rust refuses it; no cancel: it would make variables
  // a forget never covered usable again).
  if (status.attention.includes('variables') && v.decision) return v.state === 'active' && v.phase === 'requested' ? ['override'] : []
  if (status.attention.includes('variables')) {
    if (v.state !== 'queued') actions.push('retry')
    // Once the folder is recorded as moved or gone, Rust refuses cancellation (and no override is
    // needed: the forget can finish on its own). A move this page made but couldn't report counts
    // the same (D-A).
    const moved = folderMoved(status) || movedByThisPage(storage, status)
    if ((v.state === 'active' || v.state === 'queued') && v.phase === 'requested' && !moved) actions.push('cancel')
    if (v.state === 'active' && v.phase === 'requested' && status.kind === 'delete' && !status.retry && !moved) actions.push('override')
  } else if (status.attention.includes('folder')) {
    actions.push('keep-folder', 'stop-checking')
  }
  return actions
}

/** Runs one attention action. `override` must only be called after the person confirmed it. */
export async function runAttentionAction(invoke: Invoke, storage: Storage, status: OpStatus, action: AttentionAction): Promise<string | null> {
  const project = { root: status.root, hostId: status.hostId ?? null }
  const args: ForgetArgs = { root: status.root, hostId: status.hostId ?? null, opId: status.op, kind: status.kind, retry: status.retry, folderPath: null }
  if (action === 'cancel' && movedByThisPage(storage, status)) {
    // This page moved the folder: report that first (Rust then refuses any cancel), and never send
    // the cancel itself, whether or not the report gets through.
    await reportFolder(invoke, storage, args, 'trashed')
    throw { code: 'action-not-available' }
  }
  if (!attentionActions(status, storage).includes(action)) throw { code: 'action-not-available' }
  if (action === 'keep-folder' || action === 'stop-checking') { await acknowledgeFolder(invoke, storage, status, action); return null }
  if (action === 'cancel') {
    await forgetCall(invoke, storage, 'run_env_forget_cancel', args)
    if (readPending(storage, project).opId === status.op) { try { storage.removeItem(pendingKey(project)) } catch { /* reconciled */ } }
    return null
  }
  // A joiner finishes the operation it joined, on its own behalf.
  const target: ForgetArgs = status.variables.state === 'joined' && status.variables.target ? { ...args, opId: status.variables.target, onBehalfOf: status.op } : args
  if (status.variables.phase !== 'isolated') {
    const mine = readPending(storage, project)
    if (mine.trashed && mine.opId === status.op) await reportFolder(invoke, storage, args, 'trashed')
    await forgetCall(invoke, storage, 'run_env_forget_isolate', action === 'override' ? { ...target, userOverride: true } : target)
  }
  return finishIsolated(invoke, storage, project, target, false)
}

/** Reconciles at most once at a time and at most every `gap` ms (attention refreshes call it). */
export function makeReconciler(invoke: Invoke, storage: Storage, onNotes: (notes: string[]) => void, gap = 5000): () => Promise<void> {
  let running = false, last = 0
  const shown = new Set<string>()
  return async () => {
    if (running || Date.now() - last < gap) return
    running = true
    try {
      // Each note once: a refresh that finds the same unfinished operation stays quiet.
      const fresh = (await reconcile(invoke, storage)).filter(note => !shown.has(note))
      fresh.forEach(note => shown.add(note))
      if (fresh.length) onNotes(fresh)
    } catch { /* the next refresh tries again */ } finally { running = false; last = Date.now() }
  }
}

/** The person's decision about a folder ("keep-folder" or "stop-checking"). Changes nothing else. */
export async function acknowledgeFolder(invoke: Invoke, storage: Storage, status: OpStatus, value: 'keep-folder' | 'stop-checking'): Promise<OpStatus> {
  return forgetCall(invoke, storage, 'run_env_forget_acknowledge', { root: status.root, hostId: status.hostId ?? null, opId: status.op, kind: status.kind, retry: status.retry, folderPath: null, value })
}

/** Polls the attention list: every 2 s while an operation is unfinished, every 15 s otherwise,
 *  backing off (doubling, at most 2 minutes) after errors; one request at a time; at once when Rust
 *  says a forget changed. "Later" hides an item until its status changes. */
export class AttentionPoller {
  private timer: ReturnType<typeof setTimeout> | null = null
  private running = false
  private again = false
  private failures = 0
  private stopped = false
  private later = new Map<string, string>()
  private last: OpStatus[] = []
  constructor(private invoke: Invoke, private storage: Storage, private onChange: (items: OpStatus[]) => void) {}
  start() { this.stopped = false; void this.poll() }
  stop() { this.stopped = true; if (this.timer) clearTimeout(this.timer); this.timer = null }
  /** Rust's `run-env-forget-changed` event, or the page after an action. */
  refresh() { void this.poll() }
  dismiss(status: OpStatus) { this.later.set(status.op, JSON.stringify([status.variables, status.folder, status.attention])); this.publish() }
  static delay(items: OpStatus[], failures: number): number {
    if (failures > 0) return Math.min(120_000, 2_000 * 2 ** failures)
    return items.some(item => item.attention.includes('variables')) ? 2_000 : 15_000
  }
  private publish() {
    this.onChange(this.last.filter(item => this.later.get(item.op) !== JSON.stringify([item.variables, item.folder, item.attention])))
  }
  private async poll() {
    if (this.stopped) return
    if (this.running) { this.again = true; return }
    this.running = true
    if (this.timer) { clearTimeout(this.timer); this.timer = null }
    try {
      const status = await this.invoke<ForgetStatus>('run_env_forget_status', { opIds: [] })
      rememberRevision(this.storage, status.revision)
      this.last = status.attention ?? []
      this.failures = 0
      this.publish()
    } catch { this.failures = Math.min(this.failures + 1, 6) }
    this.running = false
    if (this.stopped) return
    if (this.again) { this.again = false; void this.poll(); return }
    this.timer = setTimeout(() => { void this.poll() }, AttentionPoller.delay(this.last, this.failures))
  }
}

// ---- wording ----

export function envWarning(state: string, file: string, reason?: string | null): string | null {
  const why = reason ? ' (' + reason + ')' : ''
  if (state === 'claimed-local') return `Not in secure storage: the environment variables for ${file} are still kept in plain text in Still’s browser storage on this computer${why}. This is not equivalent to the system credential store.`
  if (state === 'session') return `Not in secure storage: the environment variables for ${file} are kept only in this session’s memory, in plain text${why}. They are lost when Still closes. This is not equivalent to the system credential store.`
  if (state === 'preview') return 'In the browser preview, environment variables are kept only in this tab’s memory, in plain text, and are lost when it closes. This is not equivalent to the system credential store.'
  return null
}

/** One line per state that stops a launch. Fixed text; no values. */
export function blockMessage(block: Block, file: string): string {
  const reason = block.reason ? ` (${block.reason})` : ''
  const detail = block.detail ?? {}
  switch (block.code) {
    case 'forget-pending': return 'Not started: this project’s saved variables are being forgotten.'
    case 'forget-conflict': return 'Not started: two forget operations are recorded for this project; Still is finishing them.'
    case 'credential-busy': return 'Not started: another Still window is changing these saved variables right now; try again.'
    case 'cleanup-in-progress': return 'Not started: Still is cleaning up earlier variables for this file; try again in a moment.'
    case 'index-lineage-conflict': return 'Not started: Still found two different records of saved run variables (see the message at the top).'
    case 'index-outcome-unknown': return 'Not started: Still couldn’t confirm that its record of saved run variables was saved; try again.'
    case 'lineage-changed': return 'Not started: Still’s record of saved run variables was replaced while this was prepared. Try again.'
    case 'destination-changed': return `Not started: this server now connects to ${String(detail.new ?? 'a different destination')}, not ${String(detail.old ?? 'the one the variables were saved for')}. Choose what to do in Run configuration.`
    case 'destination-unknown': return 'Not started: couldn’t work out where this server connects (check the SSH settings).'
    case 'container-unknown': return 'Not started: couldn’t confirm which Docker daemon the dev container is on.'
    case 'settings-invalid': return 'Not started: the “Load the project’s .env file” setting can’t be read.'
    case 'legacy-unclaimed': return `Not started: settings from an earlier version of Still were found for ${file}. Choose in Run configuration whether this project uses them.`
    case 'legacy-settled-elsewhere': return `Not started: the earlier-version settings for ${file} were claimed or deleted by another project. Continue in Run configuration.`
    case 'legacy-in-progress': return `Not started: another project started claiming or deleting the earlier-version settings for ${file} and hasn’t finished.`
    case 'legacy-changed': return `Not started: the earlier-version settings for ${file} changed since Still recorded them. Review them in Run configuration.`
    case 'legacy-conflict': return `Not started: two different decisions were recorded for the earlier-version settings of ${file}. Choose in Run configuration.`
    case 'legacy-forgotten': return `Not started: the earlier-version settings for ${file} belonged to a deleted project and are being removed.`
    case 'deletion-pending': return 'Not started: earlier variables for this file are still being deleted from the system credential store.'
    case 'missing': return `Not started: the saved variables for ${file} are no longer in the system credential store${reason}. Enter them again.`
    case 'session-ended': return `Not started: the variables for ${file} were kept only for a session that has ended. Enter them again.`
    case 'stale': return `Not started: the copy in the system credential store is older than the last one Still saved for ${file}. Choose in Run configuration.`
    case 'unreadable': return `Not started: the saved variables for ${file} can’t be read${reason}. Replace or delete them in Run configuration.`
    case 'unavailable': return `Not started: the environment variables for ${file} couldn’t be read${reason}.`
    case 'index-lost': case 'index-damaged': case 'index-regressed': return 'Not started: Still’s record of saved run variables needs attention (see the message at the top).'
    case 'index-busy': return 'Not started: Still’s record of saved run variables is busy; try again.'
    case 'index-unwritable': return 'Not started: Still couldn’t save its record of saved run variables; try again.'
    case 'unsupported-launch': return 'Not started: this kind of launch isn’t supported for this file.'
    case 'stale-state': case 'binding-mismatch': case 'credential-changed': return 'Not started: the run settings changed since they were prepared. Try again.'
    case 'legacy-proof-missing': case 'legacy-proof-unexpected': return 'Not started: the earlier-version settings couldn’t be confirmed. Try again.'
    default: return `Not started (${block.code}).`
  }
}

// ---- W1 / W2 (fixed wording) ----

export function warningUse(project: Project, destination: string | null, file: string): string {
  const where = project.hostId ? (destination ?? 'this server') : 'this computer'
  return `Earlier versions of Still kept run settings by folder path only. Every project with the path ${project.root} shared them, on this computer and on any server, and the old format didn’t record which project they were meant for. Still can’t tell whether these settings belonged to this project or to a project with the same path on ${project.hostId ? 'this computer' : 'a server'}. Only continue if you know they’re meant for this project: ${where} · ${project.root} · ${file}. They’ll be moved into the system credential store for this project only, and removed from the shared old settings, so no other project can use them.`
}
export function warningDelete(project: Project, file: string): string {
  return `These settings for ${file} come from an earlier version of Still, which shared them by folder path between this computer and servers, without recording which project they were meant for. Still can’t tell who they belong to. Deleting them removes them for every project with this path, including a project on ${project.hostId ? 'this computer' : 'a server'} that may still need them. This can’t be undone.`
}
export const DECLINE_NOTE = 'This project will run without these settings. They stay available, unchanged, for another project with the same path to claim or delete.'

/** The variable names in a run configuration text (never the values). */
export function variableNames(text: string | null): string[] {
  return (text ?? '').split('\n').map(line => line.trim()).filter(line => line && !line.startsWith('#')).map(line => line.replace(/^export\s+/, '').split('=')[0].trim()).filter(Boolean)
}
