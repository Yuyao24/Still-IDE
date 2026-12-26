import { invoke, isTauri } from '@tauri-apps/api/core'
import { open } from '@tauri-apps/plugin-dialog'
import appSource from '../src-tauri/sample/app.py?raw'
import javaSource from '../src-tauri/sample/Main.java?raw'
import readme from '../src-tauri/sample/README.md?raw'
import orbitTest from '../src-tauri/sample/test_orbit.py?raw'
import requirements from '../src-tauri/sample/requirements.txt?raw'
import gitignore from '../src-tauri/sample/gitignore.txt?raw'
import { sensitiveHint } from './sensitive'
import { argsKey, forgetProject as forgetRunEnv, legacyKey } from './runEnv'

export interface Workspace { root: string; name: string; sample?: boolean; remote?: string; hostName?: string; /** A single file opened on its own (relative to root). */ file?: string }
export interface Entry { name: string; path: string; directory: boolean }
export interface Runtimes { python: string | null; pythonVenv: boolean; java: string | null; node?: string | null; git?: string | null; ssh?: string | null; shell: string }
export interface ProjectSummary {
  name: string; path: string; location: 'library' | 'external'; lastOpened: number | null; modified: number | null
  languages: string[]; branch: string | null; description: string | null; pinned: boolean; missing: boolean
}
export interface HomeState { projectsRoot: string | null; suggestedRoot: string; projects: ProjectSummary[] }
export interface SshHost {
  id: string; name: string; host: string; address?: string | null; user?: string | null; port?: number | null
  identityFile?: string | null; jump?: string | null; forwards: string[]; remotePath?: string | null; lastUsed?: number | null; source: 'saved' | 'config'
}
export interface SshOverview { saved: SshHost[]; imported: SshHost[]; client: string | null }
/** 20,000 */
export const count = (value: number) => value.toLocaleString('en-US')

export interface SearchMatch { path: string; line: number; column: number; preview: string; /** Characters of the line before the preview. */ skipped?: number }
export interface SearchResult {
  matches: SearchMatch[]; files: number; truncated: boolean
  /** How many files it went through; not known for a server. */
  scanned?: number
  /** Where to go on, if it stopped before the end of the project. */
  rest?: unknown
  /** Text files left out because of their size. */
  large?: string[]
}
/** Goes on where a search stopped, or searches only these files, whatever their size. */
export type SearchMore = { rest: unknown } | { only: string[] }
/** Part of the project's files, and where to go on for the others. */
export interface Walked { files: string[]; rest: unknown }
export interface SearchOptions { regex: boolean; caseSensitive: boolean; wholeWord: boolean; /** Only in this folder of the project. */ folder?: string }
export interface Branches { current: string | null; local: string[]; remote: string[] }
export interface Commit { hash: string; subject: string; author: string; when: string }
export interface PlanItem { action: 'remove' | 'keep' | 'package' | 'rescue' | 'nothing' | 'skip'; detail: string }
export interface AppPaths { config: string; directories: string[]; home: string; version: string; platform: string }
export interface ShellOption { name: string; path: string }
export interface Change { path: string; index: string; worktree: string; original?: string | null }
export interface GitStatus { branch: string | null; changes: Change[] }
export interface Diff { before: string; after: string }
export interface Dependency { name: string; version: string }
export interface PackageMatch extends Dependency { summary: string | null }
export interface Packages { manifests: string[]; installed: Dependency[]; environment: string | null; warning: string | null }
export interface Diagnostic { path: string; line: number; column: number; severity: 'error' | 'warning'; message: string }
export interface JobEvent {
  id: string
  kind: 'command' | 'stdout' | 'stderr' | 'exit'
  text: string
  code: number | null
  diagnostics: Diagnostic[]
}

export const desktop = isTauri()
export const mod = /Mac|iPhone|iPad/.test(navigator.platform) ? '⌘' : 'Ctrl'
export const fileName = (path: string) => path.split('/').at(-1) || path
export const parentPath = (path: string) => path.split('/').slice(0, -1).join('/')
export const normalize = (text: string) => text.replace(/\r\n?/g, '\n')
/** A short fingerprint of a text (FNV-1a), to notice when a file changed. */
export function textHash(text: string) {
  let hash = 0x811c9dc5
  for (let index = 0; index < text.length; index++) { hash ^= text.charCodeAt(index); hash = Math.imul(hash, 0x01000193) }
  return (hash >>> 0).toString(16) + ':' + text.length
}

/** Unsaved edits kept outside the project, so closing Still or a crash loses nothing. */
/** `everSensitive`: the tab was judged as possibly holding secrets at some point (missing in backups from
 *  released versions). `unverified` (only on read): Rust couldn't check it, so it's restored only after
 *  Rust's own check of the file succeeds. `theirs`: a notebook's other versions waiting for a choice
 *  (checked on the way back in; see conflicts.ts keptVersions). */
export interface BackupEntry { path: string; contents: string; base: string; time: number; everSensitive?: boolean; unverified?: boolean; theirs?: unknown }
/** What a backup write did: entries not kept (`protected`: may hold secrets; `unreadable`) and paths kept
 *  without a check (project folder unavailable, or a check that couldn't run). */
export interface BackupReport { dropped: { path: string; reason: 'protected' | 'unreadable' }[]; unverified: string[] }
export const backups = {
  /** `settled`: unverified entries the editor has dealt with after Rust checked them, no longer carried. */
  write: (key: string, entries: BackupEntry[], settled: string[] = []): Promise<BackupReport> => desktop ? invoke<BackupReport>('backup_write', { key, entries: JSON.stringify(entries), settled }) : Promise.resolve({ dropped: [], unverified: [] }),
  /** Removes a project's backup completely, unverified entries included (the project is forgotten). */
  forget: (key: string) => desktop ? invoke<void>('backup_forget', { key }) : Promise.resolve(),
  read: async (key: string): Promise<BackupEntry[]> => {
    if (!desktop) return []
    try { const list = JSON.parse(await invoke<string>('backup_read', { key })); return Array.isArray(list) ? list.filter(item => item && typeof item.path === 'string' && typeof item.contents === 'string') : [] } catch { return [] }
  },
}

/** The folder or file Still was started with (`still .`, Open with Still), once. */
export const launcher = {
  target: () => desktop ? invoke<{ path: string; directory: boolean } | null>('launch_target').catch(() => null) : Promise.resolve(null),
  installCli: () => invoke<string>('install_cli'),
  explorerMenu: (enable: boolean) => invoke<string>('explorer_menu', { enable }),
  shellIntegration: (enable: boolean) => invoke<string>('shell_integration', { enable }),
  writeText: (path: string, contents: string) => invoke<void>('write_text_file', { path, contents }),
  readText: (path: string) => invoke<string>('read_text_file', { path }),
}
export const demo: Workspace = { root: 'orbit-lab', name: 'Orbit Lab', sample: true }

/** Forgets what Still remembered for a project folder on this computer (breakpoints, watches, run
 *  settings, its run variables in the credential store, open files, canvas layout), so a new project
 *  created in the same place starts clean. The run variables go through Rust's forget handshake:
 *  Rust records the request first (from then on no launch of this project can start, in any Still
 *  window), then `between` runs (moving the folder to the trash; if it fails the request is
 *  cancelled and nothing is lost), then the project is isolated and cleaned up. Throws when that
 *  can't be completed. Returns a message for deletions the credential store still owes.
 *  `deleteLegacy`: the person also chose to delete the folder's old shared settings (W2). */
export async function forgetProject(root: string, options: { kind?: 'delete' | 'remove'; between?: () => Promise<void>; deleteLegacy?: boolean; retry?: boolean; explicit?: boolean } = {}): Promise<string | null> {
  let warning: string | null = null
  if (desktop) warning = await forgetRunEnv(invoke, localStorage, { root }, options.kind ?? 'remove', options.between, options.deleteLegacy ?? false, options.retry ?? false, root, options.explicit ?? true)
  else {
    if (options.between) await options.between()
    try { localStorage.removeItem(argsKey({ root })); if (options.deleteLegacy) localStorage.removeItem(legacyKey(root)) } catch { /* storage unavailable */ }
  }
  const prefixes = ['still.breakpoints.', 'still.breakpointOptions.', 'still.watches.', 'still.session.', 'still.canvas.', 'still.container.use.', 'still.container.seen.', 'still.db.']
  try {
    for (const prefix of prefixes) localStorage.removeItem(prefix + root)
    for (const key of Object.keys(localStorage)) if (key.startsWith('still.db.sql.' + root + '.')) localStorage.removeItem(key)
  } catch { /* storage unavailable */ }
  // Unsaved edits kept for an old project in the same place mustn't come back into the new one.
  await backups.forget('|' + root).catch(() => {})
  return warning
}
const demoContents: Record<string, string> = {
  'src/app.py': appSource, 'src/Main.java': javaSource, 'tests/test_orbit.py': orbitTest,
  '.gitignore': gitignore, 'README.md': readme, 'requirements.txt': requirements,
}
const key = 'still.preview.files'
const disk = (): Record<string, string> => ({ ...demoContents, ...JSON.parse(localStorage.getItem(key) ?? '{}') })
const baseline = new Map(Object.entries({ ...demoContents,
  'src/app.py': appSource.replace('Calculate the orbital period of a body around Earth.', 'Calculate orbital periods around Earth.'),
}))
baseline.delete('tests/test_orbit.py')
const staged = new Map<string, string>()
const previewPackages: PackageMatch[] = [
  { name: 'numpy', version: '2.x', summary: 'Arrays and numerical computing.' },
  { name: 'requests', version: '2.x', summary: 'An HTTP client for Python.' },
  { name: 'pytest', version: '9.x', summary: 'A framework for Python tests.' },
  { name: 'ruff', version: '0.x', summary: 'A Python linter and formatter.' },
]

function demoTree(path: string): Entry[] {
  const prefix = path ? path + '/' : ''
  const entries = new Map<string, Entry>()
  for (const file of Object.keys(disk())) {
    if (!file.startsWith(prefix)) continue
    const [name, child] = file.slice(prefix.length).split('/')
    entries.set(name, { name, path: prefix + name, directory: child !== undefined })
  }
  return [...entries.values()].sort((a, b) => Number(b.directory) - Number(a.directory) || a.name.localeCompare(b.name))
}

function demoGit(): GitStatus {
  const files = disk()
  const changes: Change[] = []
  for (const [path, content] of Object.entries(files)) {
    if (staged.has(path)) {
      const index = !baseline.has(path) ? 'A' : baseline.get(path) === staged.get(path) ? ' ' : 'M'
      const worktree = staged.get(path) === content ? ' ' : 'M'
      if (index !== ' ' || worktree !== ' ') changes.push({ path, index, worktree })
    } else if (!baseline.has(path)) {
      changes.push({ path, index: '?', worktree: '?' })
    } else if (content !== baseline.get(path)) {
      changes.push({ path, index: ' ', worktree: 'M' })
    }
  }
  return { branch: 'main', changes }
}

export async function pickFile(title: string): Promise<string | null> {
  if (!desktop) throw new Error('Choosing files is available in the Still desktop app.')
  const path = await open({ directory: false, multiple: false, title })
  return !path || Array.isArray(path) ? null : path
}

/** Single files opened on their own, newest first (kept on this computer). */
export interface RecentFile { path: string; time: number }
export const recentFiles = {
  list: (): RecentFile[] => { try { return (JSON.parse(localStorage.getItem('still.recentFiles') || '[]') as RecentFile[]).filter(item => typeof item.path === 'string') } catch { return [] } },
  add: (path: string) => { try { localStorage.setItem('still.recentFiles', JSON.stringify([{ path, time: Date.now() }, ...recentFiles.list().filter(item => item.path !== path)].slice(0, 12))) } catch { /* storage unavailable */ } },
  remove: (path: string) => { try { localStorage.setItem('still.recentFiles', JSON.stringify(recentFiles.list().filter(item => item.path !== path))) } catch { /* storage unavailable */ } },
}

export async function pickFolder(title: string): Promise<string | null> {
  if (!desktop) throw new Error('Choosing folders is available in the Still desktop app.')
  const path = await open({ directory: true, multiple: false, title })
  return !path || Array.isArray(path) ? null : path
}

/** Sent when another projects folder was chosen. */
export const rootChanged = 'still:projects-folder'

const demoHome = (): HomeState => ({
  projectsRoot: '~/Projects', suggestedRoot: '~/Projects',
  projects: [{
    name: 'Orbit Lab', path: 'orbit-lab', location: 'library', lastOpened: Date.now() - 36e5, modified: Date.now() - 864e5,
    languages: ['Python', 'Java'], branch: 'main', description: readme.split('\n').find(line => line && !line.startsWith('#')) ?? null, pinned: false, missing: false,
  }],
})

export const home = {
  state: async (): Promise<HomeState> => desktop ? invoke('home_state') : demoHome(),
  /** Chooses the projects folder, and makes it if it isn't there. Home shows the change at once, also when it was made elsewhere. */
  setRoot: async (path: string) => {
    const root = await invoke<string>('set_projects_root', { path })
    dispatchEvent(new Event(rootChanged))
    return root
  },
  /** How many folders in it would show on Home as projects; null when it doesn't exist yet. */
  countFolders: (path: string) => invoke<number | null>('count_project_folders', { path }),
  open: async (path: string): Promise<Workspace> => desktop ? invoke('open_project', { path }) : demo,
  /** A single file on its own, without making its folder a project. */
  openFile: async (path: string): Promise<Workspace> => {
    const loose = await invoke<{ root: string; name: string; file: string }>('open_loose_file', { path })
    recentFiles.add(path)
    return loose
  },
  forget: (path: string) => invoke<void>('forget_project', { path }),
  /** Moves the project folder to the system trash and takes it off Home. */
  remove: (path: string) => invoke<void>('delete_project', { path }),
  pin: (path: string, pinned: boolean) => invoke<void>('pin_project', { path, pinned }),
  create: (name: string, templateKind: string, parent: string | null, git: boolean, readme = true, requirements = true) => invoke<Workspace>('create_project', { name, templateKind, parent, git, readme, requirements }),
  clone: (id: string, url: string, name: string | null, parent: string | null) => invoke<string>('clone_project', { id, url, name, parent }),
  reveal: (path: string) => invoke<void>('reveal_path', { path }),
  paths: () => invoke<AppPaths>('app_paths'),
  shells: async (): Promise<ShellOption[]> => desktop ? invoke('detect_shells') : [],
  uninstallPlan: () => invoke<PlanItem[]>('uninstall_plan'),
  uninstall: (confirm: string) => invoke<void>('uninstall_start', { confirm }),
}

// ---- Trusted folders ------------------------------------------------------------
/** `new`: not asked yet, which Rust treats as restricted. */
export interface TrustCheck { state: 'trusted' | 'restricted' | 'new'; parent: string | null; found: { name: string; when: string; what: string }[] }
export interface TrustedFolder { path: string; host: string | null; since: number; inside: boolean }
/** Tells the open project that its folder may have become trusted, or stopped being. */
const trustChanged = () => { dispatchEvent(new Event('still-trust')) }
export const trust = {
  check: (workspace: Workspace): Promise<TrustCheck> => desktop
    ? invoke('trust_check', { rootPath: workspace.root, host: workspace.remote ?? null })
    : Promise.resolve({ state: 'trusted', parent: null, found: [] }),
  answer: async (workspace: Workspace, trusted: boolean, parent = false) => {
    await invoke<void>('trust_answer', { rootPath: workspace.root, host: workspace.remote ?? null, trusted, parent, project: !workspace.file })
    trustChanged()
  },
  list: () => invoke<TrustedFolder[]>('trust_list'),
  add: async (path: string) => { await invoke<void>('trust_add', { path }); trustChanged() },
  remove: async (folder: TrustedFolder) => { await invoke<void>('trust_remove', { path: folder.path, host: folder.host }); trustChanged() },
}

// ---- Passwords for remote files ------------------------------------------------
// When a server needs a password, the app shows one prompt (registered by App),
// sends the answer to the backend's in-memory store and retries the call.
type PasswordPrompt = (host: string, retry: boolean) => Promise<string | null>
let prompt: PasswordPrompt | null = null
const pending = new Map<string, Promise<boolean>>()
const hostNames = new Map<string, string>()
export function setPasswordPrompt(value: PasswordPrompt | null) { prompt = value }
export function nameHost(id: string, name: string) { hostNames.set(id, name) }
export const hostName = (id: string) => hostNames.get(id) ?? id

async function askFor(id: string, retry: boolean): Promise<boolean> {
  const running = pending.get(id)
  if (running) return running
  const task = (async () => {
    const answer = prompt ? await prompt(hostNames.get(id) ?? id, retry) : null
    if (answer === null) return false
    await invoke('ssh_set_password', { id, password: answer })
    return true
  })().finally(() => pending.delete(id))
  pending.set(id, task)
  return task
}

/** Runs an SSH call; if the server wants a password, asks for it (up to three tries) and runs it again. */
export async function withPassword<T>(id: string, call: () => Promise<T>): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    try { return await call() } catch (error) {
      const message = String(error)
      if (!message.startsWith('PASSWORD:') || attempt >= 3) throw message.replace(/^PASSWORD:\s*/, '')
      if (!await askFor(id, attempt > 0 || message.includes("didn't work"))) throw 'This server needs a password to open files.'
    }
  }
}

export interface RemoteListing { path: string; home: string; entries: Entry[] }
export interface ForwardedPort { id: string; hostId: string; hostName: string; remotePort: number; localPort: number }
export interface ListeningPort { port: number; process: string }

export const ssh = {
  hosts: async (): Promise<SshOverview> => desktop ? invoke('ssh_hosts') : { saved: [], imported: [], client: null },
  save: (host: SshHost) => invoke<SshHost>('ssh_save_host', { host }),
  remove: (id: string) => invoke<void>('ssh_delete_host', { id }),
  test: (id: string) => withPassword(id, () => invoke<string>('ssh_test', { id })),
  /** Forwards a port on the server to localhost here; the local port is the same when it's free. */
  forward: (hostId: string, remotePort: number, localPort?: number) => withPassword(hostId, () => invoke<ForwardedPort>('ssh_forward_start', { hostId, remotePort, localPort: localPort ?? null })),
  unforward: (id: string) => invoke<void>('ssh_forward_stop', { id }),
  forwards: () => desktop ? invoke<ForwardedPort[]>('ssh_forward_list') : Promise.resolve([] as ForwardedPort[]),
  listening: (id: string) => withPassword(id, () => invoke<ListeningPort[]>('ssh_listening_ports', { id })),
  resolve: (id: string, path: string) => withPassword(id, () => invoke<string>('ssh_resolve', { id, path })),
  browse: (id: string, path: string) => withPassword(id, () => invoke<RemoteListing>('ssh_browse', { id, path })),
}

export const hostLabel = (host: SshHost) => (host.user ? host.user + '@' : '') + (host.address || host.host) + (host.port && host.port !== 22 ? ':' + host.port : '')

/** File operations for a workspace, whether local, remote over SSH, or the browser preview. */
/** A quick look at a file on disk. `unknown`: couldn't tell, so nothing may be concluded. */
export interface FileStamp { state: 'file' | 'missing' | 'unknown'; modified: number | null; size: number }

export interface FileSystem {
  list: (path?: string) => Promise<Entry[]>
  files: () => Promise<Entry[]>
  read: (path: string) => Promise<string>
  /** A file for an editor tab, with Rust's verdict on whether it may hold secrets, taken from the same
   *  open file (by name for remote files until Step 3a). */
  readChecked: (path: string) => Promise<{ contents: string; sensitive: boolean }>
  /** A binary file (PDF, image) as base64. */
  readBinary: (path: string) => Promise<string>
  /** Refused if the file no longer holds `previous`, or is gone. */
  save: (path: string, contents: string, previous: string) => Promise<void>
  /** Looks at files without reading them. Never asks for a server's password. */
  stamps: (paths: string[]) => Promise<FileStamp[]>
  /** These three also make the folders in the path that don't exist yet. */
  create: (path: string) => Promise<void>
  createFolder: (path: string) => Promise<void>
  rename: (from: string, to: string) => Promise<void>
  /** Copies a file or folder; never overwrites. */
  copy: (from: string, to: string) => Promise<void>
  remove: (path: string) => Promise<void>
  search: (query: string, options: SearchOptions, more?: SearchMore) => Promise<SearchResult>
  /** The project's files a part at a time, on from an earlier part's `rest` (null: from the start). */
  find: (rest: unknown, limit: number) => Promise<Walked>
  /** How many to ask for at once, where asking often is slow. */
  findPage?: number
}

/** The assistant's file access, all decided in Rust (agent.rs). Not available in the browser preview. */
export function agentFiles(workspace: Workspace) {
  const target = { root: workspace.root, remote: workspace.remote ?? null }
  const call = <T>(command: string, args: object) => workspace.remote ? withPassword(workspace.remote, () => invoke<T>(command, { target, ...args })) : invoke<T>(command, { target, ...args })
  return {
    check: (path: string) => call<{ sensitive: boolean; matched: string }>('agent_check', { path }),
    read: (path: string) => call<string>('agent_read', { path }),
    write: (path: string, contents: string, previous: string | null) => call<void>('agent_write', { path, contents, previous }),
    search: (query: string) => call<{ matches: { path: string; line: number; preview: string }[]; truncated: boolean }>('agent_search', { query }),
    prepare: (op: string, path: string, payload: object | null) => call<{ id: string | null; status: 'ready' | 'not_found' | 'ambiguous'; before: string | null; after: string | null; sensitive: boolean }>('agent_prepare', { op, path, payload }),
    commit: (id: string) => call<{ contents: string | null }>('agent_commit', { id }),
    drop: (id: string) => invoke<void>('agent_ops_drop', { id }),
    clear: () => invoke<void>('agent_ops_clear'),
    /** The project's files for the assistant, without Still's own temporary and backup copies.
     *  `more`: there are more than the list holds. */
    list: () => call<{ files: string[]; more: boolean }>('agent_list', {}),
  }
}

export function fileSystem(workspace: Workspace): FileSystem {
  const rootPath = workspace.root
  if (workspace.remote) {
    const id = workspace.remote
    const root = workspace.root
    if (workspace.hostName) nameHost(id, workspace.hostName)
    const call = <T>(command: string, args: object) => withPassword(id, () => invoke<T>(command, { id, root, ...args }))
    const change = (op: string, path: string, target: string | null = null) => call<void>('ssh_fs', { op, path, target })
    /** Makes the folders `path` is to go in, when that's why `run` failed, and runs it again. */
    const withFolders = async (path: string, run: () => Promise<void>): Promise<void> => {
      try { await run() } catch (error) {
        if (!parentPath(path) || !String(error).includes("The parent folder doesn't exist.")) throw error
        await makeFolder(parentPath(path))
        await run()
      }
    }
    const makeFolder = (path: string): Promise<void> => withFolders(path, () => change('mkdir', path))
    return {
      list: (path = '') => call('ssh_list', { path }),
      files: () => call('ssh_files', {}),
      read: async path => normalize(await call<string>('ssh_read', { path })),
      readChecked: async path => { const result = await call<{ contents: string; sensitive: boolean }>('ssh_read_checked', { path }); return { contents: normalize(result.contents), sensitive: result.sensitive } },
      readBinary: path => call<string>('ssh_read_binary', { path }),
      save: (path, contents, previous) => call('ssh_write', { path, contents, previous }),
      stamps: paths => invoke('ssh_stamps', { id, root, paths }),
      create: path => withFolders(path, () => change('touch', path)),
      createFolder: makeFolder,
      rename: (from, to) => withFolders(to, () => change('rename', from, to)),
      copy: (from, to) => change('copy', from, to),
      remove: path => change('delete', path),
      search: (query, options) => call('ssh_search', { query, ...options }),
      find: async (rest, limit) => {
        const skip = typeof rest === 'number' ? rest : 0
        const [files, more] = await call<[string[], boolean]>('ssh_find_files', { skip, limit })
        return { files, rest: more ? skip + limit : null }
      },
      findPage: 100_000,
    }
  }
  if (desktop) return {
    list: (path = '') => invoke('list_directory', { rootPath, path }),
    files: () => invoke('list_files', { rootPath }),
    read: async path => normalize(await invoke<string>('read_file', { rootPath, path })),
    readChecked: async path => { const result = await invoke<{ contents: string; sensitive: boolean }>('read_file_checked', { rootPath, path }); return { contents: normalize(result.contents), sensitive: result.sensitive } },
    readBinary: path => invoke<string>('read_binary', { rootPath, path }),
    save: (path, contents, previous) => invoke('save_file', { rootPath, path, contents, previous }),
    stamps: paths => invoke('file_stamps', { rootPath, paths }),
    create: path => invoke('create_file', { rootPath, path }),
    createFolder: path => invoke('create_folder', { rootPath, path }),
    rename: (from, to) => invoke('rename_path', { rootPath, from, to }),
    copy: (from, to) => invoke('copy_path', { rootPath, from, to }),
    remove: path => invoke('delete_path', { rootPath, path }),
    search: (query, options, more) => invoke('search_workspace', { rootPath, query, ...options, ...more }),
    find: (rest, limit) => invoke('find_files', { rootPath, rest, limit }),
  }
  const write = (files: Record<string, string>) => localStorage.setItem(key, JSON.stringify(files))
  return {
    list: async (path = '') => demoTree(path),
    files: async () => Object.keys(disk()).map(path => ({ path, name: fileName(path), directory: false })),
    read: async path => normalize(disk()[path] ?? ''),
    // The browser preview has no Rust and no real files: the display hint stands in.
    readChecked: async path => {
      const text = disk()[path]
      if (text === undefined) throw new Error('It wasn’t found. It may have been moved, renamed or deleted.')
      return { contents: normalize(text), sensitive: sensitiveHint(path) }
    },
    readBinary: async () => { throw new Error('PDFs and images open in the Still desktop app.') },
    save: async (path, contents, previous) => {
      const files = disk()
      if (!(path in files) && previous) throw new Error('The file was deleted on disk, so it wasn’t saved.')
      if (normalize(files[path] ?? '') !== normalize(previous)) throw new Error('The file changed on disk since you opened it, so it wasn’t saved.')
      write({ ...files, [path]: contents })
    },
    stamps: async paths => { const files = disk(); return paths.map(path => path in files ? { state: 'file', modified: null, size: files[path].length } : { state: 'missing', modified: null, size: 0 }) },
    create: async path => api.create(rootPath, path),
    createFolder: async () => { throw new Error('Folders are available in the Still desktop app.') },
    rename: async (from, to) => {
      const files = disk()
      if (!(from in files)) throw new Error('Renaming folders is available in the Still desktop app.')
      if (to in files) throw new Error('A file already exists at this path.')
      files[to] = files[from]
      delete files[from]
      write(files)
    },
    copy: async (from, to) => {
      const files = disk()
      if (Object.keys(files).some(path => path === to || path.startsWith(to + '/'))) throw new Error('Something with this name already exists.')
      if (to.startsWith(from + '/')) throw new Error('A folder can’t be copied into itself.')
      for (const [path, text] of Object.entries(files)) if (path === from || path.startsWith(from + '/')) files[to + path.slice(from.length)] = text
      write(files)
    },
    remove: async path => { const files = disk(); delete files[path]; write(files) },
    find: async () => ({ files: Object.keys(disk()), rest: null }),
    search: async (query, options) => {
      const matches: SearchMatch[] = []
      let pattern: RegExp
      try {
        const source = options.regex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
        pattern = new RegExp(options.wholeWord ? '\\b(?:' + source + ')\\b' : source, options.caseSensitive ? '' : 'i')
      } catch { throw new Error('This regular expression is not valid.') }
      for (const [path, text] of Object.entries(disk())) {
        if (options.folder && !path.startsWith(options.folder + '/')) continue
        text.split('\n').forEach((line, index) => {
          const found = pattern.exec(line)
          if (found) matches.push({ path, line: index + 1, column: found.index + 1, preview: line.trimEnd().slice(0, 240) })
        })
      }
      return { matches, files: new Set(matches.map(item => item.path)).size, truncated: false, scanned: Object.keys(disk()).length }
    },
  }
}

/** What checking out a pull request did. `switched` false: the branch and the pull request have both moved
 *  on, so nothing was changed yet. `own`: the branch's commits that aren't in the pull request; `kept`:
 *  the branch they were moved to; `problem`: what a hook complained about after the switch. */
export interface PrCheckout { branch: string; switched: boolean; own: number; kept: string | null; problem: string | null }

export const api = {
  list: async (rootPath: string, path = '') => desktop
    ? invoke<Entry[]>('list_directory', { rootPath, path }) : demoTree(path),
  files: async (rootPath: string) => desktop ? invoke<Entry[]>('list_files', { rootPath })
    : Object.keys(disk()).map(path => ({ path, name: fileName(path), directory: false })),
  read: async (rootPath: string, path: string) => normalize(desktop
    ? await invoke<string>('read_file', { rootPath, path }) : disk()[path] ?? ''),
  save: async (rootPath: string, path: string, contents: string, previous: string) => {
    if (desktop) return invoke<void>('save_file', { rootPath, path, contents, previous })
    localStorage.setItem(key, JSON.stringify({ ...disk(), [path]: contents }))
  },
  create: async (rootPath: string, path: string) => {
    if (desktop) return invoke<void>('create_file', { rootPath, path })
    const parts = path.split('/')
    if (parts.some(part => !part || part === '..' || part === '.' || part.includes('\\'))) throw new Error('Enter a workspace-relative file path.')
    if (path in disk()) throw new Error('A file already exists at this path.')
    localStorage.setItem(key, JSON.stringify({ ...disk(), [path]: '' }))
  },
  runtimes: async (rootPath: string): Promise<Runtimes> => desktop
    ? invoke('detect_runtimes', { rootPath }) : { python: null, pythonVenv: false, java: null, shell: 'Shell' },
  branches: (rootPath: string) => invoke<Branches>('git_branches', { rootPath }),
  checkout: (rootPath: string, branch: string, create: boolean) => invoke<void>('git_checkout', { rootPath, branch, create }),
  stash: (rootPath: string, action: 'push' | 'pop' | 'apply' | 'drop' | 'list', index?: number, message?: string) => invoke<{ index: number; message: string; when: string }[]>('git_stash', { rootPath, action, index: index ?? null, message: message ?? null }),
  /** Which of these files Git ignores, so a stash doesn't take them. */
  gitIgnored: (rootPath: string, paths: string[]) => invoke<string[]>('git_ignored', { rootPath, paths }),
  applyPatch: (rootPath: string, patch: string, cached: boolean, reverse = false) => invoke<void>('git_apply_patch', { rootPath, patch, cached, reverse }),
  remoteUrl: (rootPath: string) => invoke<string>('git_remote_url', { rootPath }),
  /** `keep`: which side to take, once Still has asked (`switched` was false). */
  checkoutPr: (rootPath: string, number: number, keep?: 'mine' | 'latest') => invoke<PrCheckout>('git_checkout_pr', { rootPath, number, keep: keep ?? null }),
  stageAll: async (rootPath: string, unstage: boolean) => {
    if (desktop) return invoke<void>('git_stage_all', { rootPath, unstage })
    if (unstage) staged.clear()
    else for (const change of demoGit().changes) staged.set(change.path, disk()[change.path])
  },
  /** An untracked file goes to the trash like any other deleted file, so its history says when. */
  discard: (rootPath: string, change: Change) => change.worktree === '?' ? invoke<void>('delete_path', { rootPath, path: change.path })
    : invoke<void>('git_discard', { rootPath, path: change.path, untracked: false }),
  log: async (rootPath: string): Promise<Commit[]> => desktop ? invoke('git_log', { rootPath })
    : [{ hash: 'a1b2c3d', subject: 'Add orbital period examples', author: 'Still', when: '2 days ago' }],
  gitInit: (rootPath: string) => invoke<void>('git_init', { rootPath }),
  git: async (rootPath: string): Promise<GitStatus> => desktop ? invoke('git_status', { rootPath }) : demoGit(),
  diff: async (rootPath: string, change: Change, index: boolean): Promise<Diff> => desktop
    ? invoke('git_diff', { rootPath, path: change.path, original: change.original ?? null, staged: index })
    : { before: (index ? baseline.get(change.path) : staged.get(change.path) ?? baseline.get(change.path)) ?? '',
        after: (index ? staged.get(change.path) : disk()[change.path]) ?? '' },
  stage: async (rootPath: string, change: Change, unstaged: boolean) => {
    if (desktop) return invoke<void>('git_stage', { rootPath, path: change.path, original: change.original ?? null, unstaged })
    if (unstaged) staged.delete(change.path)
    else staged.set(change.path, disk()[change.path])
  },
  previewCommit: () => {
    for (const [path, value] of staged) baseline.set(path, value)
    staged.clear()
  },
  packages: async (rootPath: string): Promise<Packages> => desktop ? invoke('package_state', { rootPath })
    : { manifests: ['requirements.txt'], installed: [], environment: null, warning: null },
  search: async (name: string): Promise<PackageMatch[]> => {
    if (!desktop) return previewPackages.filter(item => item.name.includes(name.toLowerCase()))
    const result = await invoke<PackageMatch | null>('package_search', { name })
    return result ? [result] : []
  },
}

// ---- Clipboard ------------------------------------------------------------------
// The web view's own clipboard API may ask for permission (or refuse) when reading,
// so the desktop app goes through Tauri's clipboard plugin.
export const clipboard = {
  read: async (): Promise<string> => {
    if (desktop) { const { readText } = await import('@tauri-apps/plugin-clipboard-manager'); return (await readText()) ?? '' }
    return navigator.clipboard.readText()
  },
  write: async (text: string) => {
    if (desktop) { const { writeText } = await import('@tauri-apps/plugin-clipboard-manager'); await writeText(text); return }
    await navigator.clipboard.writeText(text)
  },
}

export const editorSupport = {
  head: async (rootPath: string, path: string): Promise<string | null> => desktop ? invoke('git_head_text', { rootPath, path }) : null,
  checkPython: (rootPath: string, source: string, path?: string, lint = true) => invoke<{ line: number; column: number; endLine?: number | null; endColumn?: number | null; severity: 'error' | 'warning'; message: string }[]>('check_python', { rootPath, source, path: path ?? null, lint }),
  format: (rootPath: string, path: string, source: string, options?: Record<string, unknown>) => invoke<{ text: string | null; tool: string | null; hint: string | null }>('format_code', { rootPath, path, source, options: options ?? null }),
  tools: (rootPath: string | null) => invoke<{ name: string; purpose: string; found: string | null; install: string | null }[]>('tools_status', { rootPath }),
  install: (rootPath: string | null, id: string, tool: string) => invoke<void>('install_tool', { rootPath, id, tool }),
}

/** Starting contents for a new file, from its name: a Java class with its package, a pytest file, an HTML page… */
export type FileStart = 'empty' | 'main' | 'class' | 'interface' | 'record' | 'enum' | 'test'
/** `start`: what the person chose to start with; left out, the name decides. */
export function fileTemplate(path: string, start?: FileStart): string {
  const name = path.split('/').at(-1) ?? path
  const base = name.replace(/\.[^.]+$/, '')
  const extension = name.includes('.') ? name.split('.').at(-1)!.toLowerCase() : ''
  if (extension === 'java') {
    const folders = path.split('/').slice(0, -1)
    // The package starts after src, or after java in src/main/java and src/test/java.
    const src = folders.indexOf('src')
    const source = src >= 0 && folders[src + 2] !== 'java' ? src : src >= 0 ? src + 2 : folders.indexOf('java')
    const pkg = (source >= 0 ? folders.slice(source + 1) : []).filter(part => /^[a-z_][\w]*$/.test(part)).join('.')
    const kind = start ?? (/Test$/.test(base) ? 'test' : 'class')
    const body = kind === 'test'
      ? `import org.junit.jupiter.api.Test;\nimport static org.junit.jupiter.api.Assertions.*;\n\nclass ${base} {\n    @Test\n    void works() {\n        assertTrue(true);\n    }\n}\n`
      : kind === 'record' ? `public record ${base}() {\n\n}\n` : `public ${kind === 'interface' || kind === 'enum' ? kind : 'class'} ${base} {\n\n}\n`
    return (pkg ? `package ${pkg};\n\n` : '') + body
  }
  if (extension === 'py' && (start ? start === 'test' : /^test_|_test\.py$/.test(name))) return 'def test_example():\n    assert 1 + 1 == 2\n'
  if (extension === 'py' && (start ? start === 'main' : name === '__main__.py')) return 'def main() -> None:\n    pass\n\n\nif __name__ == "__main__":\n    main()\n'
  if (extension === 'html') return `<!doctype html>\n<html lang="en">\n<head>\n  <meta charset="utf-8">\n  <meta name="viewport" content="width=device-width, initial-scale=1">\n  <title>${base}</title>\n</head>\n<body>\n\n</body>\n</html>\n`
  // An empty file isn't a notebook to Jupyter; this is one, with a single empty cell.
  if (extension === 'ipynb') return JSON.stringify({ cells: [{ cell_type: 'code', execution_count: null, id: crypto.randomUUID().slice(0, 8), metadata: {}, outputs: [], source: [] }], metadata: { kernelspec: { name: 'python3', display_name: 'Python 3', language: 'python' }, language_info: { name: 'python' } }, nbformat: 4, nbformat_minor: 5 }, null, 1) + '\n'
  if (extension === 'sh') return '#!/usr/bin/env bash\nset -euo pipefail\n\n'
  if (extension === 'md') return `# ${base.replace(/[-_]/g, ' ')}\n\n`
  if (/^(test|spec)/.test(base) && ['js', 'ts'].includes(extension)) return `import { test } from 'node:test'\nimport assert from 'node:assert'\n\ntest('works', () => {\n  assert.equal(1 + 1, 2)\n})\n`
  return ''
}

export interface BlameLine { line: number; hash: string; author: string; time: number; summary: string }
export interface FileCommit { hash: string; subject: string; author: string; time: number; path: string }
export interface TexResult { pdf: string | null; engine: string | null; seconds: number; errors: { line: number; message: string }[]; log: string; /** Not compiled: the folder isn’t trusted. */ restricted?: boolean }
export const tex = {
  compile: (rootPath: string, path: string) => invoke<TexResult>('tex_compile', { rootPath, path }),
}

/** A history folder or backup file that may hold copies of protected files (quarantine.rs). */
export interface ProtectedCopy { id: string; project: string | null; paths: string[]; reason: string; versions: number }
export interface ProtectedSummary { time: number; done: boolean; error: string | null; moved: ProtectedCopy[]; others: ProtectedCopy[]; unverified: ProtectedCopy[]; unlisted: number; conflicts: string[] }
export interface ProtectedStatus { last: ProtectedSummary | null; quarantined: number; others: ProtectedCopy[]; unverified: ProtectedCopy[]; unlisted: number }
/** Old copies of protected files in Still's data folder: status, clean-up, review and deletion. */
export const protectedCopies = {
  status: () => invoke<ProtectedStatus>('quarantine_status'),
  run: () => invoke<ProtectedSummary>('quarantine_run'),
  more: (ids: string[]) => invoke<ProtectedCopy[]>('quarantine_more', { ids }),
  remove: (confirm: string) => invoke<number>('quarantine_delete', { confirm }),
}

/** A deleted file with its saved versions, the latest first. `deleted` is null when it wasn't deleted in Still. */
export interface DeletedFile { path: string; deleted: number | null; versions: { id: string; time: number; size: number }[] }

export const history = {
  /** Rust keeps no copy for files that may hold secrets, or when `everSensitive` is true. `previous` is the
   *  text the save replaced: it shows whether a deleted file came back. */
  save: (rootPath: string, path: string, contents: string, everSensitive: boolean, previous?: string) => desktop ? invoke<boolean>('history_save', { rootPath, path, contents, everSensitive, previous: previous ?? null }) : Promise.resolve(false),
  list: async (rootPath: string, path: string): Promise<{ id: string; time: number; size: number }[]> => desktop ? invoke('history_list', { rootPath, path }) : [],
  read: (rootPath: string, path: string, id: string) => invoke<string>('history_read', { rootPath, path, id }),
  deleted: (rootPath: string) => invoke<DeletedFile[]>('history_deleted', { rootPath }),
  /** Puts a version back as the file `to`. False, changing nothing, when `to` is taken and `replace` is off. */
  restore: (rootPath: string, path: string, id: string, to: string, replace: boolean, everSensitive: boolean) => invoke<boolean>('history_restore', { rootPath, path, id, to, replace, everSensitive }),
  blame: async (rootPath: string, path: string, contents?: string): Promise<BlameLine[]> => desktop ? invoke('git_blame', { rootPath, path, contents: contents ?? null }) : [],
  fileLog: async (rootPath: string, path: string): Promise<FileCommit[]> => desktop ? invoke('git_file_log', { rootPath, path }) : [],
  showAt: (rootPath: string, rev: string, path: string) => invoke<string>('git_show_at', { rootPath, rev, path }),
  graph: (rootPath: string, limit?: number) => invoke<import('./GitGraph').GraphCommit[]>('git_graph', { rootPath, limit: limit ?? null }),
  commitDetail: (rootPath: string, hash: string) => invoke<{ message: string; author: string; date: string; parent: string | null; files: { path: string; oldPath: string | null; status: string; additions: number | null; deletions: number | null }[] }>('git_commit_detail', { rootPath, hash }),
}

/** A project's dev container (.devcontainer/devcontainer.json): what it is and whether it's running. */
export interface ContainerInfo { config: string; name: string; docker: boolean; state: 'none' | 'stopped' | 'running'; id: string | null; workspace: string; image: string | null; note: string | null }
export const containers = {
  status: (rootPath: string) => invoke<ContainerInfo>('container_status', { rootPath }),
  stop: (rootPath: string, remove = false) => invoke<void>('container_stop', { rootPath, remove }),
}
