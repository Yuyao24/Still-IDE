import { Suspense, lazy, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type ComponentType, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from 'react'
import { findClassRange, setClassSource } from './completion'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import type { Terminal as Xterm } from '@xterm/xterm'
import {
  Check, ChevronLeft, ChevronRight, CircleAlert, CodeXml, Columns2, Copy, FilePlus2, Files, FolderOpen, FolderPlus,
  FolderSearch, GitBranch, GitCompareArrows, GitPullRequestArrow, Hammer, History, House, Moon, Package,  Pencil, Play, Plus,
  RefreshCw, Rows2, Search, Server, Settings2, Square, SquareTerminal, ClipboardPaste, Eraser, MessageSquareText, TextSelect, Sun, TerminalSquare, Trash2, WrapText, X,
  Camera, Eye, PenLine, LayoutGrid, Maximize2, Network, BookOpen, Sparkles, Bug, FlaskConical, ArrowLeftRight, AlignLeft, Flame, Wand2, Database as DatabaseIcon, FileText, Bell as BellIcon, ChevronDown,
} from 'lucide-react'
import {
  agentFiles, api, backups, clipboard, desktop, editorSupport, fileName, history, type BlameLine, type FileCommit, fileSystem, home, mod, normalize, parentPath, pickFile, pickFolder, ssh, textHash,
  type Branches, type Change, type Commit, type Diagnostic, type Diff, type Entry, type FileStamp, type GitStatus, type JobEvent, type Packages, type Runtimes,
  type SshHost, type SshOverview, type Workspace,
  tex, type TexResult,
} from './bridge'
import Editor, { defaultIndent, highlightToHtml, language, refactorHook, type CodeCapture, type Cursor, type EditorHandle, type EditorMemory, type EditorOptions, type LiveIssue, rememberOutside } from './Editor'
import { Preview, docKind, type DocKind } from './Preview'
import { ImageView, PdfView, SvgView, TexPreview, binaryKind, forgetViewer, fromBase64, type BinaryKind, viewerTakesZoom } from './DocViewers'
import { Minimap } from './Minimap'
import { RunConfigDialog } from './RunConfig'
import { crash } from './crash'
import { PanelBoundary } from './ErrorScreen'
import { RETRY_ONCE, RUN_ALLOWED, blockMessage, envWarning, finishClaim, forgetPendingState, legacyProof, readArgs, refusalCode, removeLegacyPath, resolveLaunch, writeArgs, type LaunchRequest } from './runEnv'
import { DeletedFiles } from './DeletedFiles'
import { MergeEditor, conflictCount } from './MergeEditor'
import { spellHook } from './spell'
import type { MemoryData, ProfileData } from './Profile'
import { importUpdatesForMove, type ImportUpdate } from './imports'
import { containers, type ContainerInfo, trust } from './bridge'
import { sensitiveHint, stillFileHint } from './sensitive'
import { bindings, comboOf } from './keymap'
import { Chunk } from '@codemirror/merge'
import { Text } from '@codemirror/state'
import { PaneGrid, paneIds, removePane, singlePane, splitPane, zoneAt, zoneBox, type DropZone, type PaneLayout } from './Panes'
import type { OpenOptions } from './Home'
import { Explorer, PackagesPanel, Palette, SourceControl, isVirtual, symbolsFor, type PaletteItem } from './Panels'
import { HostDialog, OpenRemoteDialog, RemotePanel, blankHost } from './Remote'
import { SearchPanel } from './Search'
import { everyFile, useFinder } from './fileFinder'
import { BranchMenu } from './BranchMenu'
import { NewFileWindow } from './NewFileWindow'
import { copyName, ignoreLine } from './newFile'
import { textMenu } from './textMenu'
import { changeMenu, fileMenu, grouped, tabMenu, type FileActions } from './menus'
import type { SettingsSection } from './SettingsView'
import { useSettings } from './settings'
import { StillMark } from './Mark'
import { Chat } from './Chat'
import { DebugPanel, type DebugOp, type DebugSession, type DebugStop } from './Debug'
import { TestsPanel, resultFor, testsIn, type TestReport, type TestResult } from './Tests'
import { lspLanguage, startServer, toUri, workspaceSymbols, type Server as LanguageServer } from './lsp'
import { compatible, type AgentHost, explain, keyCache, suggestCode, untilStopped } from './ai'
import { Idle, useIdle } from './Idle'
import { JournalSheet, useJournal } from './Journal'
import { bump, clock, journal, lineChanges, remember } from './activity'
import { Overview, type OverviewCard, type OverviewSpace } from './Overview'
import type { TerminalSession } from './Terminal'
// The terminal (xterm.js) loads the first time one is opened.
const Terminal = lazy(() => import('./Terminal'))
/** A part of the window that is loaded the first time it is shown. */
function part<P extends object>(load: () => Promise<ComponentType<P>>) {
  const Part = lazy(() => load().then(component => ({ default: component as ComponentType<object> })))
  return (props: P) => <Suspense fallback={null}><Part {...props} /></Suspense>
}
const Notebook = part(() => import('./Notebook').then(module => module.Notebook))
const PullRequests = part(() => import('./PullRequests').then(module => module.PullRequests))
const GitGraph = part(() => import('./GitGraph').then(module => module.GitGraph))
const ProfilePanel = part(() => import('./Profile').then(module => module.ProfilePanel))
const DatabasePanel = part(() => import('./Database').then(module => module.DatabasePanel))
const CodeShot = part(() => import('./CodeShot').then(module => module.default))
import { presets } from './themes'
import { TitleBar } from './TitleBar'
import { RestrictedStatus, type TrustRequest, TrustToRun } from './Trust'
import { rebaseEdit } from './agentEdits'
import { applyEdit, applyExternal, ConflictError, DeletedError, discardedBy, draftOver, FlushError, hasConflict, isDirty, isEdited, isNotebookPath, keptVersions, markGone, markSaved as markSavedIf, onDisk, resolveConflict, restoreDraft, type Theirs, type TheirsSource } from './conflicts'
import { ChangedBar, CompareBar, DeletedBar, SaveAs, SaveChanged } from './OutsideChange'
import { Dialog, Output, Problems, SplitGrip, type DialogState, type OutputEntry } from './Workbench'
import { tabKeys, tabStop } from './focus'
import { liftTab, Roll, useGlide, willRefresh, type Lifted } from './motion'
import { RunButton } from './RunButton'
import { Icon, IconButton, LayoutIcon, MaximizeButton, Menu, relativeTime, SwapIcon, useExitAnimation, useSlider, type MenuEntry, type MenuItem, type MenuState, overlayOpen } from './ui'
import { notices, watchSave, writeProblem, type Notify } from './notices'
import { Bell } from './NoticeList'
import { OpenTabs } from './OpenTabs'
import { CloseTerminal, restart, type RestartWork } from './Restart'
import { fittingTabs, useDrawerFit, useTabOverflow } from './fit'
import { tabHints } from './tabHints'
import { looksBusy } from './terminals'

type Side = 'explorer' | 'search' | 'git' | 'packages' | 'remote'
type Drawer = 'terminal' | 'output' | 'problems' | 'debug' | 'tests' | 'profile' | 'database'
type DocView = 'edit' | 'split' | 'preview'
/** `theirs`: other versions of the file waiting for a choice (see conflicts.ts); while any wait, the
 *  tab counts as unsaved and can't be saved. `gone`: the file was deleted outside Still.
 *  `compare`: a diff tab showing the disk's version beside the unsaved one of the file at `path`.
 *  `everSensitive`: Rust judged this tab's file as possibly holding secrets at some point. It never
 *  goes back to false for the tab's lifetime (rename and move included), so the assistant never gets its
 *  contents, and inline suggestions stay off. Closing and reopening the file starts a new tab. */
type Tab = { id: string; path: string; contents: string; saved: string; memory?: EditorMemory; diff?: Diff; staged?: boolean; line?: number; view?: DocView; binary?: BinaryKind; everSensitive?: boolean; theirs?: Theirs[]; gone?: boolean; compare?: boolean; /** A notebook output, only to read: `diff` holds the text, so nothing treats it as a file. */ output?: boolean }
type RightView = 'chat'
type DropTarget = { kind: 'strip'; index: number; left: number; top: number; height: number; /** The tab itself shows where it lands. */ lifted?: boolean } | { kind: 'pane'; pane: string; zone: DropZone; box: DOMRect }
type TabDrag = { tab: string; x: number; y: number; target: DropTarget | null }
const defaultDocView = (kind: DocKind): DocView => kind === 'tex' || kind === 'svg' ? 'split' : kind === 'notebook' ? 'preview' : 'edit'
type Job = { id: string; kind: 'run' | 'git' | 'packages'; action: string; path?: string; detail?: string; started: number }
type Edit = { time: number; line: number }
type Islands = { side: Side | null; graph: boolean; drawer: boolean }
const layouts: { id: string; label: string; islands?: Islands }[] = [
  { id: 'classic', label: 'Classic', islands: { side: 'explorer', graph: false, drawer: true } },
  { id: 'code-graph', label: 'Code and assistant', islands: { side: null, graph: true, drawer: false } },
  { id: 'review', label: 'Review', islands: { side: 'git', graph: false, drawer: true } },
  { id: 'writing', label: 'Writing', islands: { side: null, graph: false, drawer: false } },
  { id: 'focus', label: 'Focus' },
]
function savedLayout(): Islands | null {
  try { return JSON.parse(localStorage.getItem('still.layout.custom') ?? 'null') } catch { return null }
}

const emptyStatus: GitStatus = { branch: null, changes: [] }
const initialOutput: OutputEntry[] = [
  { kind: 'command', text: '$ python -u src/app.py' },
  { kind: 'stdout', text: 'ISS         92.58 min\nHubble      95.30 min' },
  { kind: 'exit', text: 'Process exited with code 0.', code: 0 },
]
const errorText = (error: unknown) => error instanceof Error ? error.message : String(error)
const dirty = (tab: Tab) => isDirty(tab)
/** Unedited text of a deleted file: closing its tab asks, but nothing else has to wait for it. */
const onlyGone = (tab: Tab) => Boolean(tab.gone) && !isEdited(tab)
/** Versions that exist only in the tab: a notebook's. (Another file's other version is on disk.) */
const holdsVersions = (tab: Tab) => hasConflict(tab) && isNotebookPath(tab.path)
/** Whether a save was refused because the disk had changed (the words come from Rust, workspace.rs). */
const changedOutside = (error: unknown) => /changed on disk|deleted on disk/.test(errorText(error))
/** Waiting quietly for the person: auto save leaves these alone. */
const waiting = (error: unknown) => error instanceof ConflictError || error instanceof DeletedError || error instanceof FlushError
const fileTab = (path: string, contents: string, line: number | undefined, everSensitive: boolean): Tab => ({ id: path, path, contents, saved: contents, memory: {}, line, everSensitive })
/** Replaces a tab with new contents while keeping what belongs to the tab itself, including the flag:
 *  once sensitive, always sensitive for this tab. */
const nextTab = (previous: Tab, changes: Partial<Tab>): Tab => ({ ...previous, ...changes, everSensitive: Boolean(previous.everSensitive || changes.everSensitive) })
/** The largest version local history keeps. */
const historyLimit = 2 * 1024 * 1024
const localRunnable = ['Python', 'Java', 'JavaScript', 'Go', ...(navigator.userAgent.includes('Windows') ? [] : ['Shell'])]
const remoteRunnable = ['Python', 'Java', 'JavaScript', 'Go', 'Shell', 'Ruby']

function storedSize(key: string, fallback: number) {
  const value = Number(localStorage.getItem(key))
  return Number.isFinite(value) && value > 0 ? value : fallback
}

/** One terminal in the bottom panel's row; without `onPick` only as wide as one. */
function SessionTab({ session, label, active, onPick, onClose }: { session: TerminalSession; label: string; active?: boolean; onPick?: () => void; onClose?: () => void }) {
  const words = <>{session.ssh && <Icon glyph={Server} size={11} />}<span>{label}</span></>
  if (!onPick) return <span className="session"><span className="session-name">{words}</span><i /></span>
  return <div className={'session' + (active ? ' is-active' : '') + (session.exited ? ' exited' : '')}>
    <button type="button" role="tab" aria-selected={active} tabIndex={active ? 0 : -1} aria-keyshortcuts="Delete" className="session-name" title={label === session.label ? undefined : session.label + ': ' + label} onClick={onPick}
      onKeyDown={event => { if (event.key === 'Delete') { event.preventDefault(); onClose?.() } }}>{words}</button>
    {/* Only tabs belong in a list of tabs: with the keyboard, Delete closes one. */}
    <IconButton glyph={X} size={11} label={'Close ' + session.label} className="small" aria-hidden="true" tabIndex={-1} onClick={() => onClose?.()} />
  </div>
}

interface Props {
  workspace: Workspace
  initial?: OpenOptions
  onHome: () => void
  onSwitch: (workspace: Workspace) => void
  /** False: the folder is restricted, and nothing in it runs (Rust refuses it too). */
  trusted: boolean
  onSettings: (section?: SettingsSection) => void
  onToggleTheme: () => void
  notify: Notify
}

export default function Ide({ workspace, initial, trusted, onHome, onSwitch, onSettings, onToggleTheme, notify }: Props) {
  const { settings, theme, update } = useSettings()
  const settingsRef = useRef(settings)
  settingsRef.current = settings
  // Add to dictionary (from a misspelled word's tooltip) keeps the word in Settings.
  spellHook.add = word => { if (!settingsRef.current.spellWords.includes(word.toLowerCase())) update({ spellWords: [...settingsRef.current.spellWords, word.toLowerCase()] }) }
  const fs = useMemo(() => fileSystem(workspace), [workspace])
  // The assistant's file access, decided in Rust (none in the browser preview, which has no real files).
  const agent = useMemo(() => desktop ? agentFiles(workspace) : null, [workspace])
  const remote = Boolean(workspace.remote)
  const [tabs, setTabs] = useState<Tab[]>([])
  const [selected, setSelected] = useState('')
  // Panes: the editor area holds any number. The focused pane shows `selected`; the others remember their own tab.
  const [layout, setLayoutState] = useState<PaneLayout>(singlePane('p1'))
  const [paneTabs, setPaneTabsState] = useState<Record<string, string | null>>({})
  const [focused, setFocused] = useState('p1')
  const [tabDrag, setTabDrag] = useState<TabDrag | null>(null)
  // A file dragged from the tree over an editor: where it would open.
  const [fileDrag, setFileDrag] = useState<{ name: string; x: number; y: number; target: Extract<DropTarget, { kind: 'pane' }> } | null>(null)
  const [binaries, setBinaries] = useState<Record<string, Uint8Array>>({})
  /** Why an image or PDF couldn't be read. Forgotten when its tab closes, so opening it again tries again. */
  const [unreadable, setUnreadable] = useState<Record<string, string>>({})
  const [texResults, setTexResults] = useState<Record<string, TexResult>>({})
  const [texBusy, setTexBusy] = useState<string[]>([])
  const [cursor, setCursorNow] = useState<Cursor>({ line: 1, column: 1 })
  // Every caret move would re-render the whole IDE; while a key is held that makes the caret stutter.
  // Moves are gathered and shown at most every 80ms (and once more when the key is let go).
  const pendingCursor = useRef<{ next: Cursor | null; timer: number }>({ next: null, timer: 0 })
  const setCursor = useCallback((next: Cursor) => {
    const pending = pendingCursor.current
    pending.next = next
    if (pending.timer) return
    pending.timer = window.setTimeout(() => {
      pending.timer = 0
      if (pending.next) { setCursorNow(pending.next); pending.next = null }
    }, document.documentElement.classList.contains('caret-repeat') ? 80 : 0)
  }, [])
  useEffect(() => () => clearTimeout(pendingCursor.current.timer), [])
  // A single file opened on its own starts with just the editor.
  // Which bars are open carries over from the last project window (a single file opens without the sidebar).
  const [bars] = useState(() => { try { return JSON.parse(localStorage.getItem('still.bars') || 'null') as { side: Side | null; drawer: boolean } | null } catch { return null } })
  const [sidebar, setSidebar] = useState<Side | null>(workspace.file ? null : bars ? bars.side && (['explorer', 'search', 'git'].includes(bars.side) ? bars.side : 'explorer') : 'explorer')
  const [lastSide, setLastSide] = useState<Side>('explorer')
  const [sideWidth, setSideWidth] = useState(() => storedSize('still.sidebar.width', 240))
  const [drawer, setDrawer] = useState<Drawer>('output')
  const [drawerOpen, setDrawerOpen] = useState(bars ? bars.drawer : Boolean(workspace.sample) || remote)
  const [drawerHeight, setDrawerHeight] = useState(() => storedSize('still.drawer.height', 242))
  // The height it was set at belongs to a window this high; in a lower one the panel takes the same share.
  const [drawerAt, setDrawerAt] = useState(() => storedSize('still.drawer.at', 733))
  const [sessions, setSessions] = useState<TerminalSession[]>([])
  /** The programs running in the terminals, by session. */
  const [programs, setPrograms] = useState<Record<string, string>>({})
  const [closing, setClosing] = useState<{ id: string; name: string } | null>(null)
  const [activeSession, setActiveSession] = useState('')
  const sessionsRef = useRef<TerminalSession[]>([])
  const [frame, setFrame] = useState({ width: window.innerWidth, height: window.innerHeight })
  const [directories, setDirectories] = useState<Record<string, Entry[]>>({})
  /** For a single file on its own, the rest of its folder stays out of the way. */
  const onlyLoose = (entries: Entry[]) => workspace.file ? entries.filter(entry => entry.path === workspace.file) : entries
  const shownDirectories = useMemo(() => workspace.file ? { '': (directories[''] ?? []).filter(entry => entry.path === workspace.file) } : directories, [directories, workspace.file])
  const [expanded, setExpanded] = useState(new Set<string>())
  const [files, setFiles] = useState<Entry[]>([])
  const { finder, start: startFinder, more: findMore, stop: stopFinder } = useFinder(fs)
  // Member suggestions for `robot.`: classes defined in other files are found here.
  const classLookup = useRef({ tabs: [] as Tab[], files: [] as Entry[] })
  useEffect(() => {
    const declares = (text: string, name: string, python: boolean) => findClassRange(text, name, python) !== null
    setClassSource(async (name, fromPath, fileText) => {
      const python = /\.pyi?$/.test(fromPath)
      const { tabs: open, files: known } = classLookup.current
      for (const tab of open) if (tab.path !== fromPath && !tab.binary && /\.(py|pyi|java|kt|cs|ts|tsx|js|jsx)$/.test(tab.path) && declares(tab.contents, name, /\.pyi?$/.test(tab.path))) return { text: tab.contents, python: /\.pyi?$/.test(tab.path) }
      const candidates: string[] = []
      const paths = known.filter(item => !item.directory).map(item => item.path)
      // A class named after its file (Java, Kotlin, C#, TypeScript).
      for (const path of paths) if (new RegExp('(^|/)' + name + '\\.(java|kt|cs|ts|tsx|js|jsx)$').test(path)) candidates.push(path)
      // Python: the module an import names (from robots.base import Robot).
      if (python) {
        const imported = new RegExp('^\\s*from\\s+(\\.*)([\\w.]*)\\s+import\\s+[^\\n]*\\b' + name + '\\b', 'm').exec(fileText)
        if (imported) {
          const base = imported[1] ? fromPath.split('/').slice(0, -imported[1].length).join('/') : ''
          const module = [base, imported[2].replace(/\./g, '/')].filter(Boolean).join('/')
          for (const path of paths) if (path === module + '.py' || path.endsWith('/' + module + '.py') || path === module + '/__init__.py' || path.endsWith('/' + module + '/__init__.py')) candidates.push(path)
        }
        const snake = name.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase()
        for (const path of paths) if (new RegExp('(^|/)(' + snake + '|' + name.toLowerCase() + ')\\.py$').test(path)) candidates.push(path)
      }
      for (const path of [...new Set(candidates)].slice(0, 6)) {
        const text = await fs.read(path).catch(() => '')
        if (declares(text, name, /\.pyi?$/.test(path))) return { text, python: /\.pyi?$/.test(path) }
      }
      // Anywhere in the project.
      const found = await fs.search('(class|interface|record|enum)\\s+' + name + '\\b', { regex: true, caseSensitive: true, wholeWord: false }).catch(() => null)
      for (const match of found?.matches.slice(0, 4) ?? []) {
        const text = await fs.read(match.path).catch(() => '')
        if (declares(text, name, /\.pyi?$/.test(match.path))) return { text, python: /\.pyi?$/.test(match.path) }
      }
      return null
    })
    return () => setClassSource(null)
  }, [fs])
  classLookup.current = { tabs, files }
  const [status, setStatus] = useState(emptyStatus)
  const [gitError, setGitError] = useState('')
  const [log, setLog] = useState<Commit[]>([])
  const [packageState, setPackageState] = useState<Packages | null>(null)
  const [runtimes, setRuntimes] = useState<Runtimes | null>(null)
  const [servers, setServers] = useState<SshOverview | null>(null)
  const [output, setOutput] = useState<OutputEntry[]>([])
  const [sampleRun, setSampleRun] = useState(false)
  const [diagnostics, setDiagnostics] = useState<Diagnostic[]>([])
  // Errors found while typing in the active file (syntax errors, undefined names, compiler results).
  const [live, setLive] = useState<{ path: string; issues: LiveIssue[] } | null>(null)
  const [heads, setHeads] = useState<Record<string, string | null>>({})
  const [searchSeed, setSearchSeed] = useState<{ query: string; key: number; folder?: string } | null>(null)
  const [job, setJob] = useState<Job | null>(null)
  const [runningRequest, setRunningRequest] = useState(false)
  const [jobReady, setJobReady] = useState(!desktop)
  const [gitBusy, setGitBusy] = useState(false)
  const [commit, setCommit] = useState('')
  // Run configurations, per file: program arguments (kept for the project) and environment
  // variables (in the system credential store; see runEnv.ts). Local and remote projects at the
  // same path have separate settings.
  const runProject = useMemo(() => ({ root: workspace.root, hostId: workspace.remote ?? null }), [workspace.root, workspace.remote])
  const [runArgs, setRunArgs] = useState<Record<string, string>>(() => readArgs(localStorage, { root: workspace.root, hostId: workspace.remote ?? null }))
  // The browser preview has no credential store: variables stay in this tab's memory only.
  const previewEnv = useRef<Record<string, string>>({})
  const envWarned = useRef(new Set<string>())
  const [runConfig, setRunConfig] = useState<{ path: string } | null>(null)
  const [palette, setPalette] = useState<string | null>(null)
  const [dialog, setDialog] = useState<DialogState | null>(null)
  const [menu, setMenu] = useState<MenuState | null>(null)
  const [newFileIn, setNewFileIn] = useState<{ folder: string; text?: string } | null>(null)
  // The file or folder that Cut or Copy picked up in the sidebar, for Paste.
  const [clip, setClip] = useState<{ entry: Entry; cut: boolean } | null>(null)
  const copies = useRef(Promise.resolve())
  const moving = useRef(new Set<string>())
  const [chatQuote, setChatQuote] = useState<string | null>(null)
  const [editingHost, setEditingHost] = useState<SshHost | null>(null)
  const [remoteHost, setRemoteHost] = useState<SshHost | null>(null)
  const [searchFocus, setSearchFocus] = useState(0)
  const [shot, setShot] = useState<CodeCapture | null>(null)
  // The right bar holds the assistant.
  const [rightOpen, setRightOpen] = useState(() => {
    const stored = localStorage.getItem('still.island.right')
    return stored === 'on' && localStorage.getItem('still.island.rightView') === 'chat'
  })
  const rightView: RightView = 'chat'
  const [rightWidth, setRightWidth] = useState(() => Number(localStorage.getItem('still.island.rightWidth')) || 320)
  const [chatEverOpen, setChatEverOpen] = useState(false)
  // Where each pane's editor is scrolled, for the minimap and a side-by-side preview. Kept outside
  // React state: scrolling would otherwise re-render the whole window on every frame.
  const viewports = useMemo(() => {
    const values = new Map<string, ViewportInfo>()
    const listeners = new Set<() => void>()
    return {
      get: (pane: string) => values.get(pane) ?? null,
      set: (pane: string, value: ViewportInfo) => { values.set(pane, value); listeners.forEach(listener => listener()) },
      subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener) } },
    }
  }, [])
  // Layouts still call the right bar "graph" (it once held the canvas).
  const graphOpen = rightOpen
  const [focusMode, setFocusMode] = useState(false)
  // How a source/preview split (LaTeX, Markdown, SVG) shares the pane, per file.
  const [docSplits, setDocSplits] = useState<Record<string, number>>(() => { try { return JSON.parse(localStorage.getItem('still.docSplits') || '{}') } catch { return {} } })
  useEffect(() => { try { localStorage.setItem('still.docSplits', JSON.stringify(docSplits)) } catch { /* storage unavailable */ } }, [docSplits])
  // Focus mode hides the minimap unless it's asked for there (Ctrl+Shift+Y); leaving focus mode forgets that.
  const [focusMap, setFocusMap] = useState(false)
  useEffect(() => { if (!focusMode) setFocusMap(false) }, [focusMode])
  // The minimap slides in and out: kept mounted while it leaves, and shown a frame after it mounts.
  const mapWanted = focusMode ? focusMap : settings.minimap
  // Still mounted while it slides out (true until the slide ends), and shown a couple of frames after mounting.
  const [mapMounted, setMapMounted] = useState(mapWanted)
  const [mapEntered, setMapEntered] = useState(mapWanted)
  useEffect(() => {
    if (mapWanted) { setMapMounted(true); const frame = requestAnimationFrame(() => requestAnimationFrame(() => setMapEntered(true))); return () => cancelAnimationFrame(frame) }
    setMapEntered(false)
    const timer = setTimeout(() => setMapMounted(false), 280)
    return () => clearTimeout(timer)
  }, [mapWanted])
  const mapLeaving = !mapWanted && mapMounted
  const [focusOutput, setFocusOutput] = useState(false)
  const chatOpen = rightOpen && rightView === 'chat'
  /** Shows a view in the right bar, or hides the bar when that view is already showing. */
  function toggleRight(view: RightView, open?: boolean) {
    const showing = rightOpen && rightView === view
    const next = open ?? !showing
    if (next) { setRightOpen(true); if (view === 'chat') setChatEverOpen(true) } else if (showing) setRightOpen(false)
  }
  function setGraphOpen(next: boolean | ((value: boolean) => boolean)) { toggleRight('chat', typeof next === 'function' ? next(graphOpen) : next) }
  function setChatOpen(next: boolean | ((value: boolean) => boolean)) { toggleRight('chat', typeof next === 'function' ? next(chatOpen) : next) }
  const [chatFocus, setChatFocus] = useState(0)
  const [maximized, setMaximized] = useState<'editor' | 'side' | 'terminal' | null>(null)
  const [resizing, setResizing] = useState(false)
  const [overview, setOverview] = useState(false)
  // Fullscreen Files and Git (opened from the overview, like the journal and the canvas).
  const [fullView, setFullView] = useState<'files' | 'git' | 'history' | 'deleted' | 'pulls' | 'graph' | 'merge' | null>(null)
  const [mergeFor, setMergeFor] = useState<string | null>(null)
  // History of one file: versions kept on each save (local) and the commits that changed it.
  const [historyFor, setHistoryFor] = useState<{ path: string; tab: 'local' | 'commits' } | null>(null)
  const [historyItems, setHistoryItems] = useState<{ local: { id: string; time: number; size: number }[]; commits: FileCommit[] }>({ local: [], commits: [] })
  const [historyPick, setHistoryPick] = useState<{ key: string; label: string; before: string } | null>(null)
  const [blame, setBlame] = useState<{ path: string; lines: BlameLine[] } | null>(null)
  const [blameColumn, setBlameColumn] = useState(false)
  const [testReport, setTestReport] = useState<TestReport | null>(null)
  const [testsRunning, setTestsRunning] = useState(false)
  // Debugger: breakpoints per file (kept per project), watch expressions, and the running session.
  const [breakpoints, setBreakpoints] = useState<Record<string, number[]>>(() => { try { return JSON.parse(localStorage.getItem('still.breakpoints.' + workspace.root) ?? '{}') } catch { return {} } })
  // Conditions and log messages for breakpoints, keyed "path:line".
  const [breakpointOptions, setBreakpointOptions] = useState<Record<string, { condition?: string; log?: string }>>(() => { try { return JSON.parse(localStorage.getItem('still.breakpointOptions.' + workspace.root) ?? '{}') } catch { return {} } })
  const [watches, setWatches] = useState<string[]>(() => { try { return JSON.parse(localStorage.getItem('still.watches.' + workspace.root) ?? '[]') } catch { return [] } })
  const [debug, setDebug] = useState<DebugSession | null>(null)
  const debugRef = useRef<DebugSession | null>(null)
  debugRef.current = debug
  // Events can arrive before React re-renders, so the ref is updated together with the state.
  const putDebug = (next: DebugSession | null) => { debugRef.current = next; setDebug(next) }
  const [filePreview, setFilePreview] = useState<{ path: string; text: string } | null>(null)
  const [gitPreview, setGitPreview] = useState<{ path: string; diff: Diff; staged: boolean } | null>(null)
  const [journalOpen, setJournalOpen] = useState(false)
  const [edits, setEdits] = useState<Record<string, Edit[]>>({})
  const [spaces, setSpaces] = useState<OverviewSpace[]>([])
  /** Counts the commits, for the tick on the Commit button. */
  const [committed, setCommitted] = useState(0)
  const [lastRun, setLastRun] = useState<{ path: string; code: number | null; time: number } | null>(null)
  const generation = useRef(0)
  const editor = useRef<EditorHandle | null>(null)
  const terminal = useRef<Xterm | null>(null)
  const activeJob = useRef<Job | null>(null)
  // The open tabs live in one place: `tabsRef` is the truth, and React state is a copy of it for
  // rendering. Every change goes through `commitTabs`, so a render that hasn't caught up yet can
  // never roll the tabs back (decisions always read `tabsRef`).
  const tabsRef = useRef<Tab[]>(tabs)
  const commitTabs = useCallback((change: Tab[] | ((tabs: Tab[]) => Tab[])) => {
    const next = typeof change === 'function' ? change(tabsRef.current) : change
    tabsRef.current = next
    setTabs(next)
    return next
  }, [])
  /** For the events of a job: whether its output can be seen now. */
  const jobSeen = useRef(false)
  jobSeen.current = focusMode ? focusOutput : drawerOpen && (drawer === 'output' || drawer === 'debug' || drawer === 'tests') && !fullView && (!maximized || maximized === 'terminal')
  const focusModeRef = useRef(focusMode)
  focusModeRef.current = focusMode
  const branchRef = useRef(status.branch)
  branchRef.current = status.branch
  const latest = useRef({ selected, expanded })
  latest.current = { selected, expanded }
  /** Panes that hold text not yet handed to the tab store (a notebook between keystrokes and its
   *  debounce) register here, per tab. Anything that reads, saves, closes or replaces a tab calls
   *  flushPendingFor first, so it sees the latest text. */
  const flushers = useRef(new Map<string, Map<symbol, () => void>>())
  const registerFlush = useCallback((tabId: string, flush: () => void) => {
    const key = Symbol(tabId)
    const forTab = flushers.current.get(tabId) ?? new Map<symbol, () => void>()
    forTab.set(key, flush)
    flushers.current.set(tabId, forTab)
    return () => {
      const current = flushers.current.get(tabId)
      current?.delete(key)
      if (current && !current.size) flushers.current.delete(tabId)
    }
  }, [])
  /** Hands every pane's pending text for these paths (all tabs when null) to the store. Each callback
   *  runs once, from a copy of the registry (a callback may unregister), and one failing doesn't stop
   *  the others. */
  const flushPendingFor = useCallback((paths: string[] | null) => {
    const failed: { path: string; error: string }[] = []
    for (const tab of tabsRef.current) {
      if (paths && !paths.includes(tab.path)) continue
      for (const flush of [...(flushers.current.get(tab.id)?.values() ?? [])]) {
        try { flush() } catch (error) { failed.push({ path: tab.path, error: errorText(error) }) }
      }
    }
    return { ok: !failed.length, failed }
  }, [])
  const focusedRef = useRef('p1')
  const layoutRef = useRef<PaneLayout>(layout)
  const paneTabsRef = useRef<Record<string, string | null>>({})
  const handles = useRef<Record<string, EditorHandle | null>>({})
  const paneCount = useRef(1)
  const tabDragRef = useRef<TabDrag | null>(null)
  const suppressTabClick = useRef(false)
  const saving = useRef(new Map<string, Promise<void>>())
  const opening = useRef(new Map<string, Promise<void>>())
  const pendingJump = useRef<{ path: string; line: number; column?: number; length?: number } | null>(null)
  const windowCloseApproved = useRef(false)
  /** The person agreed to stop what runs; the next close goes on from there. */
  const stopAgreed = useRef(false)
  const returnedFocus = useRef<HTMLElement | null>(null)
  const pendingVenv = useRef(Boolean(initial?.venv))

  const active = tabs.find(tab => tab.id === selected)
  const mainTab = active
  const panes = paneIds(layout)
  const tabOf = (pane: string) => pane === focused ? selected : paneTabs[pane] ?? null
  const shownTabs = panes.map(pane => tabs.find(tab => tab.id === tabOf(pane))).filter((tab): tab is Tab => Boolean(tab))
  const mode = active ? language(active.path) : null
  const runnable = Boolean(active && !active.diff && mode && (remote ? remoteRunnable : localRunnable).includes(mode))
  const pausedText = usePausedText(active && !active.diff ? active.id : '', active && !active.diff ? active.contents : '')
  const symbols = useMemo(() => active && !active.diff ? symbolsFor(pausedText, active.path) : [], [active?.path, pausedText, active?.diff])
  const currentSymbol = symbols.filter(symbol => symbol.line <= cursor.line).at(-1)
  const conflicts = useMemo(() => conflictCount(pausedText), [pausedText])
  const problems: Diagnostic[] = useMemo(() => [
    ...diagnostics.filter(item => !live || item.path !== live.path),
    ...(live ? live.issues.map(issue => ({ path: live.path, line: issue.line, column: issue.column, severity: issue.severity === 'error' ? 'error' as const : 'warning' as const, message: issue.message })) : []),
  ], [diagnostics, live])
  const problemCount = problems.filter(item => item.severity === 'error').length
  const warningCount = problems.length - problemCount
  const runtime = remote ? null : mode === 'Java' ? runtimes?.java : mode === 'JavaScript' ? runtimes?.node : mode === 'Python' ? runtimes?.python : runtimes?.python ?? runtimes?.java
  const runtimeMissing = mode === 'Java' ? 'JDK unavailable' : mode === 'Python' ? 'Python unavailable' : mode === 'JavaScript' ? 'Node unavailable' : 'No runtime'
  const sideMax = Math.max(160, Math.min(520, frame.width <= 690 ? Math.floor(frame.width * .3) : frame.width <= 790 ? Math.floor(frame.width * .34) : frame.width - 360))
  const workspaceWidth = Math.min(sideWidth, sideMax)
  const drawerMax = Math.max(128, frame.height - 220)
  const actualDrawerHeight = Math.max(128, Math.min(Math.round(drawerHeight * Math.min(1, frame.height / drawerAt)), drawerMax))
  const tabSize = settings.tabSize === 'auto' ? (active ? defaultIndent(active.path) : 4) : settings.tabSize
  const doc = mainTab && !mainTab.diff ? docKind(mainTab.path) : null
  const docView: DocView = doc ? active?.view ?? defaultDocView(doc) : 'edit'
  const editorOptions: EditorOptions = {
    wrap: settings.wordWrap, lineNumbers: settings.lineNumbers, highlightLine: settings.highlightLine, tabSize, layout: settings.diffLayout, autocomplete: settings.autocomplete,
    occurrences: settings.occurrences, whitespace: settings.whitespace, indentGuides: settings.indentGuides, closeBrackets: settings.closeBrackets, scrollPastEnd: settings.scrollPastEnd,
    keys: settings.editorKeymap, errors: settings.errors, changes: settings.gitGutter, cursorBlink: settings.cursorBlink, folding: settings.folding, blameColumn, constructors: settings.fillConstructors, docTemplates: settings.docTemplates, fStrings: settings.autoFString, continueComments: settings.continueComments, spellCheck: settings.spellCheck, sticky: settings.stickyScroll, inlayHints: settings.inlayHints,
  }
  // Prose (Markdown, text) wraps and skips indent guides and error checks.
  const optionsFor = (tab: Tab): EditorOptions => {
    const prose = !tab.diff && (docKind(tab.path) === 'markdown' || docKind(tab.path) === 'text')
    if (prose) return { ...editorOptions, wrap: true, indentGuides: false, errors: false }
    // The line guide: a set column, or the formatter's line length for this language.
    const ext = tab.path.split('.').at(-1)?.toLowerCase() ?? ''
    const column = settings.lineGuide === -1
      ? (/^pyi?$/.test(ext) ? settings.pythonLineLength : /^(m?[jt]sx?|c[jt]s|css|scss|html|vue|json)$/.test(ext) ? settings.webPrintWidth : ext === 'java' ? 100 : ext === 'rs' ? 100 : ext === 'go' ? 0 : 80)
      : settings.lineGuide
    return column > 0 ? { ...editorOptions, rulers: [column] } : editorOptions
  }
  const host = remote ? [...(servers?.saved ?? []), ...(servers?.imported ?? [])].find(item => item.id === workspace.remote) : undefined

  // What the notifications of this project offered can't be done once it closes.
  useEffect(() => () => notices.retire(), [])
  const [idle, wake] = useIdle(settings.idleMinutes, Boolean(dialog || palette !== null || shot))
  const record = settings.journal
  const journalEntries = useJournal()

  // ---- Restricted folders: what would run the project's programs asks for trust first ----
  const trustedRef = useRef(trusted)
  trustedRef.current = trusted
  const [trustRequest, setTrustRequest] = useState<(TrustRequest & { done: (trusted: boolean) => void }) | null>(null)
  /** Whether `what` ("run app.py") may go ahead, asking when the folder is restricted. */
  function allowed(what: string, button = 'Trust and continue') {
    if (trustedRef.current) return Promise.resolve(true)
    return new Promise<boolean>(done => setTrustRequest(previous => { previous?.done(false); return { what, button, done } }))
  }
  async function trustFolder() {
    try { await trust.answer(workspace, true); trustedRef.current = true; return true } catch (error) { notify.fail(error); return false }
  }
  const latestRecord = useRef(record)
  latestRecord.current = record
  const changedPaths = useMemo(() => new Set(status.changes.map(change => change.path)), [status])

  // The last committed version of the active file, for the change markers beside the line numbers.
  useEffect(() => {
    if (!active || active.diff || remote || !desktop || !settings.gitGutter) return
    const path = active.path
    let current = true
    void editorSupport.head(workspace.root, path).then(text => { if (current) setHeads(previous => previous[path] === text ? previous : { ...previous, [path]: text }) }).catch(() => {})
    return () => { current = false }
  }, [active?.path, status, settings.gitGutter])
  useEffect(() => { if (live && live.path !== active?.path) setLive(null) }, [active?.path])

  useEffect(() => {
    try {
      localStorage.setItem('still.island.right', rightOpen ? 'on' : 'off')
      localStorage.setItem('still.island.rightView', rightView)
      localStorage.setItem('still.island.rightWidth', String(rightWidth))
    } catch { /* storage is optional */ }
  }, [rightOpen, rightView, rightWidth])
  useEffect(() => {
    if (workspace.file) return
    try { localStorage.setItem('still.bars', JSON.stringify({ side: sidebar, drawer: drawerOpen })) } catch { /* storage is optional */ }
  }, [sidebar, drawerOpen])
  useEffect(() => { if (chatOpen) setChatEverOpen(true) }, [chatOpen])

  // Count active minutes for today's numbers on the idle screen.
  useEffect(() => {
    if (idle) return
    const timer = setInterval(() => { if (document.hasFocus()) { bump({ activeMs: 30000 }) } }, 30000)
    return () => clearInterval(timer)
  }, [idle])

  // Remember where you were so Home can offer to continue there.
  useEffect(() => {
    if (!active || active.diff || workspace.sample) return
    const timer = setTimeout(() => remember(workspace.root, { path: active.path, line: cursor.line, time: Date.now() }), 700)
    return () => clearTimeout(timer)
  }, [active?.path, cursor.line])



  useEffect(() => { localStorage.setItem('still.sidebar.width', String(sideWidth)) }, [sideWidth])
  // Coming back to the window: pick up files and Git changes made in other programs.
  useEffect(() => {
    if (remote) return
    let last = 0
    const back = () => {
      if (Date.now() - last < 4000) return
      last = Date.now()
      void refreshFiles(undefined, undefined, true); void refreshGit()
    }
    addEventListener('focus', back)
    return () => removeEventListener('focus', back)
  }, [])
  useEffect(() => { localStorage.setItem('still.drawer.height', String(drawerHeight)); localStorage.setItem('still.drawer.at', String(drawerAt)) }, [drawerHeight, drawerAt])
  useEffect(() => {
    const resize = () => setFrame({ width: window.innerWidth, height: window.innerHeight })
    addEventListener('resize', resize)
    const beforeUnload = (event: BeforeUnloadEvent) => {
      if (tabsRef.current.some(dirty)) { event.preventDefault(); event.returnValue = '' }
    }
    if (!desktop) window.addEventListener('beforeunload', beforeUnload)
    return () => { removeEventListener('resize', resize); window.removeEventListener('beforeunload', beforeUnload) }
  }, [])

  // The open files, to reopen next time (Settings → Projects → When a project opens).
  const sessionKey = 'still.session.' + (workspace.remote ?? '') + workspace.root
  function savedSession(): { files: string[]; selected: string; lines: Record<string, number> } | null {
    try { const value = JSON.parse(localStorage.getItem(sessionKey) ?? 'null'); return value && Array.isArray(value.files) ? value : null } catch { return null }
  }
  /** As it was when the project opened. */
  const [lastSession] = useState(savedSession)
  /** Until those files are open again, the tabs say nothing about what to reopen next time. */
  const [sessionReady, setSessionReady] = useState(false)
  const sessionLines = useRef<Record<string, number>>(lastSession?.lines ?? {})
  useEffect(() => { if (active && !active.diff) sessionLines.current[active.path] = cursor.line }, [active?.path, cursor.line])
  const keepSession = useRef(() => {})
  keepSession.current = () => {
    if (workspace.sample || !sessionReady) return
    const files = tabs.filter(tab => !tab.diff).map(tab => tab.path)
    try { localStorage.setItem(sessionKey, JSON.stringify({ files, selected: active && !active.diff ? active.path : files[0] ?? '', lines: Object.fromEntries(files.map(path => [path, sessionLines.current[path] ?? 1])) })) } catch { /* storage unavailable */ }
  }
  // The files at once, as Still may be closed right after; the line only when the caret rests.
  useEffect(() => keepSession.current(), [tabs.map(tab => tab.path).join('|'), selected, sessionReady])
  useEffect(() => {
    const timer = setTimeout(() => keepSession.current(), 400)
    return () => clearTimeout(timer)
  }, [cursor.line])

  async function refreshGit(id = generation.current) {
    if (remote) return
    try {
      const result = await api.git(workspace.root)
      if (generation.current === id) { setStatus(result); setGitError('') }
      return true
    } catch (error) { if (generation.current === id) setGitError(errorText(error)); return false }
  }

  async function refreshLog(id = generation.current) {
    if (remote) return
    try {
      const result = await api.log(workspace.root)
      if (generation.current === id) setLog(result)
    } catch { /* not a repository */ }
  }

  async function refreshPackages(id = generation.current) {
    if (remote) return
    try {
      const result = await api.packages(workspace.root)
      if (generation.current === id) setPackageState(result)
      return true
    } catch (error) { if (generation.current === id) notify.fail(error); return false }
  }

  async function refreshRuntimes(id = generation.current) {
    if (remote) return
    try {
      const result = await api.runtimes(workspace.root)
      if (generation.current === id) setRuntimes(result)
    } catch (error) { if (generation.current === id) notify.fail(error) }
  }

  async function refreshServers() {
    try { setServers(await ssh.hosts()); return true } catch (error) { notify.fail(error); return false }
  }

  function putDirectory(path: string, result: Entry[]) {
    // Only re-render when something changed (the tree also refreshes on its own).
    setDirectories(previous => {
      const before = previous[path]
      if (before && before.length === result.length && before.every((entry, index) => entry.path === result[index].path && entry.directory === result[index].directory)) return previous
      return { ...previous, [path]: result }
    })
  }
  async function directory(path: string, id = generation.current, quiet = false) {
    try {
      const result = await fs.list(path)
      if (generation.current === id) putDirectory(path, result)
    } catch (error) { if (generation.current === id && !quiet) notify.fail(error) }
  }

  /** `quiet`: nobody asked for it, so a folder in the project that can't be listed isn't reported (again). */
  async function refreshFiles(folders: Iterable<string> = latest.current.expanded, id = generation.current, quiet = false) {
    try {
      await Promise.all(['', ...folders].map(path => directory(path, id, quiet && path !== '')))
      if (!remote) { const result = await fs.files(); if (generation.current === id) setFiles(onlyLoose(result)) }
    } catch (error) { if (generation.current === id) notify.fail(error) }
  }

  /** Someone asked for the files to be read again: they come in all at once, and the list shows when. */
  async function refreshExplorer() {
    const id = generation.current, show = willRefresh()
    let worked = true
    const failed = (error: unknown) => { worked = false; if (generation.current === id) notify.fail(error); return null }
    reloadFromDisk()
    const [found, ...lists] = await Promise.all([remote ? null : fs.files().catch(failed), ...['', ...latest.current.expanded].map(async path => [path, await fs.list(path).catch(failed)] as const)])
    if (generation.current !== id) return
    const tree = [...document.querySelectorAll<HTMLElement>('.tree-scroll [role="tree"]')].at(-1) ?? null
    const put = () => {
      if (generation.current !== id) return
      for (const [path, result] of lists) if (result) putDirectory(path, result)
      if (found) setFiles(onlyLoose(found))
    }
    if (lists[0][1]) await show(tree, put); else put()
    return worked
  }

  /** What the disk looked like when each open tab was last compared with it. */
  const seenStamps = useRef(new Map<string, string>())
  /** Still's own changes to the project's files (switching branches, a stash, a rename, a delete). What
   *  the files look like meanwhile isn't another program's doing, so nothing is compared until they're done. */
  const ownChanges = useRef({ running: 0, count: 0 })
  async function ownChange(change: () => Promise<void>) {
    ownChanges.current.running++
    ownChanges.current.count++
    try { await change() } finally { ownChanges.current.running-- }
  }
  /** Picks up what other programs did to the open files. A tab with nothing unsaved takes the new text; one
   *  with unsaved work keeps it, and the disk's text waits as a version to choose from; a tab whose file is
   *  gone says so. `quick` reads only the files that look different from last time. `own`: called at the
   *  end of a change of Still's own, so an unedited tab whose file went with it closes. */
  async function refreshOpenTabs(quick = false, id = generation.current, own = false) {
    if (!own && (ownChanges.current.running || activeJob.current?.kind === 'git')) return
    const change = ownChanges.current.count
    const open = tabsRef.current.filter(tab => !tab.diff && !tab.binary && !saving.current.has(tab.id))
    if (!open.length) return
    const stamps = await fs.stamps(open.map(tab => tab.path)).catch(() => null)
    if (generation.current !== id || !stamps || ownChanges.current.count !== change) return
    await Promise.all(open.map(async (tab, index) => {
      const key = JSON.stringify(stamps[index])
      if (quick && seenStamps.current.get(tab.id) === key) return
      if (await lookAt(tab, stamps[index], id, { own })) seenStamps.current.set(tab.id, key)
    }))
  }
  /** Compares one tab with its file; `stamp` was taken just before. True once the tab matches what was
   *  found, false to look again next time. */
  async function lookAt(tab: Tab, stamp: FileStamp, id: number, { duringSave = false, own = false } = {}): Promise<boolean> {
    if (stamp.state === 'unknown') return false
    // A save or another change of Still's own since the look started makes what was read out of date.
    const change = ownChanges.current.count
    const current = () => {
      if (generation.current !== id || (!duringSave && (saving.current.has(tab.id) || ownChanges.current.count !== change))) return undefined
      return tabsRef.current.find(item => item.id === tab.id && item.saved === tab.saved)
    }
    const read = () => fs.readChecked(tab.path).catch(() => null)
    const pause = () => new Promise(resolve => setTimeout(resolve, 250))
    if (stamp.state === 'missing') {
      if (tab.gone) return true
      // Many programs save by replacing the file, so for a moment there is none.
      await pause()
      const [again] = await fs.stamps([tab.path]).catch(() => [])
      if (again?.state !== 'missing' || !current()) return false
      if (own && flushPendingFor([tab.path]).ok) {
        const now = current()
        if (now && !dirty(now)) { closeTabs([now]); return true }
      }
      commitTabs(previous => previous.map(item => item.id === tab.id ? markGone(item) : item))
      return true
    }
    let file = await read()
    let now = current()
    if (!file || !now) return false
    if (file.contents !== now.saved && (dirty(now) || !file.contents)) {
      // Before asking the person, make sure it isn't a file another program is still writing.
      await pause()
      const again = await read()
      now = current()
      if (!again || !now || again.contents !== file.contents) return false
      file = again
    }
    // The unedited text of a deleted file is only in its tab. If the file comes back with other text, that
    // copy goes to local history first, or waits as a choice where history can't keep it.
    let copied = false
    if (onlyGone(now) && file.contents !== now.contents && historyKeeps(now)) {
      copied = await history.save(workspace.root, now.path, now.contents, false).then(() => true, () => false)
      if (!current()) return false
    }
    takeExternal(tab.path, file.contents, 'disk', file.sensitive, stamp.modified ?? undefined, copied)
    return true
  }

  /** The disk now holds `disk` for `path` (read back, or written by the assistant). Pending pane text is
   *  collected first. Tabs follow conflicts.ts: a clean tab takes the text, a tab with unsaved work
   *  keeps it and gets the disk's text as a version to choose from; nothing is replaced if a pane
   *  couldn't hand over its text. `copied`: a deleted file's text, only in its tab, is in local history. */
  function takeExternal(path: string, disk: string, source: TheirsSource, sensitive?: boolean, modified?: number, copied = false) {
    const flush = flushPendingFor([path])
    let conflicts = 0
    for (const tab of tabsRef.current) {
      if (tab.path !== path || tab.diff || tab.binary) continue
      const onlyCopy = !copied && onlyGone(tab) && tab.contents !== '' && disk !== tab.contents
      const { tab: next, outcome } = applyExternal(tab, disk, source, !flush.ok || onlyCopy, undefined, undefined, modified)
      if (outcome === 'conflict') conflicts++
      if (outcome === 'replaced') followDisk(tab, disk, { saved: disk, gone: undefined, everSensitive: sensitive })
      else if (next !== tab) commitTabs(previous => previous.map(item => item === tab ? nextTab(next, { everSensitive: sensitive }) : item))
    }
    if (conflicts && isNotebookPath(path)) notify(fileName(path) + (source === 'agent' ? ' was changed by the assistant' : ' changed on disk') + ' while it had unsaved changes. Both versions are kept: choose one in the notebook.', { about: 'versions:' + path })
  }
  /** An unedited tab takes the disk's text. That isn't an undo step: undoing it would put back text
   *  that auto save then writes over the other program's. */
  function followDisk(tab: Tab, disk: string, changes: Partial<Tab>) {
    // The editors at once, so a key pressed right now lands in the new text.
    if (!isNotebookPath(tab.path)) for (const handle of Object.values(handles.current)) if (handle?.file === tab.path) handle.follow(disk)
    commitTabs(previous => previous.map(item => item.id === tab.id ? nextTab(item, { ...changes, contents: disk, ...(isNotebookPath(tab.path) ? { memory: {} } : {}) }) : item))
  }
  /** The person chose the disk's text: it replaces the tab's, and can be undone. */
  function showDisk(tab: Tab, disk: string, changes: Partial<Tab>) {
    if (isNotebookPath(tab.path)) followDisk(tab, disk, changes)
    else putInTab(tab, disk, changes)
  }

  useEffect(() => {
    const id = ++generation.current
    const initialFolders = workspace.sample ? ['src', 'tests'] : []
    setExpanded(new Set(initialFolders))
    setOutput(workspace.sample ? initialOutput : [])
    setSampleRun(Boolean(workspace.sample))
    void refreshFiles(initialFolders, id)
    void refreshGit(id)
    if (remote) void refreshServers()
    else void refreshRuntimes(id)
    if (remote) showDrawer('terminal')
    void (async () => {
      const readme = ['README.md', 'readme.md', 'README.txt']
      const entries = await fs.list('').catch(() => [] as Entry[])
      // Where you left off (Settings → Projects): the files that were open last time, or the README.
      const session = settings.openOnStart === 'last' && !workspace.sample ? lastSession : null
      const resume = initial?.file ?? (session?.selected || undefined)
      const starters = ['main.py', 'app.py', 'index.js', 'main.js']
      const readmeFile = entries.filter(entry => !entry.directory && readme.includes(entry.name)).map(entry => entry.path).slice(0, 1)
      const found = workspace.sample ? ['README.md', 'src/app.py', 'src/Main.java']
        : session?.files.length ? session.files
        : readmeFile.length ? readmeFile
        : [...starters.filter(path => entries.some(entry => entry.path === path)), 'src/Main.java'].slice(0, 1)
      const paths = resume && !found.includes(resume) ? [...found, resume] : found
      const lineFor = (path: string) => path === initial?.file ? initial?.line : session?.lines[path] ?? (workspace.sample && path === 'src/app.py' ? 11 : undefined)
      const opened = await Promise.all(paths.map(path => fs.readChecked(path).then(file => fileTab(path, file.contents, lineFor(path), file.sensitive)).catch(() => null)))
      if (generation.current !== id) return
      const available = opened.filter(tab => tab !== null)
      commitTabs(previous => [...available.filter(tab => !previous.some(existing => existing.id === tab.id)), ...previous])
      const preferred = resume && available.some(tab => tab.id === resume) ? resume : available.some(tab => tab.id === 'src/app.py') ? 'src/app.py' : available[0]?.id ?? ''
      setSelected(previous => previous || preferred)
      setSessionReady(true)
      if (resume) expandParents(resume)
      await restoreBackups(id)
    })()
    return () => { generation.current++ }
  }, [])

  // ---- Hot exit: unsaved edits are kept outside the project and come back next time ----
  const backupKey = (workspace.remote ?? '') + '|' + workspace.root
  const backupEntries = () => tabsRef.current.filter(tab => !tab.diff && !tab.binary && dirty(tab))
    .map(tab => ({ path: tab.path, contents: tab.contents, base: textHash(normalize(tab.saved)), time: Date.now(), everSensitive: tab.everSensitive !== false, ...(hasConflict(tab) ? { theirs: tab.theirs } : {}) }))
  const backupsReady = useRef(false)
  /** Unverified backup entries Rust has now checked (restored, or found protected): the next write stops
   *  carrying them. */
  const settledBackups = useRef<string[]>([])
  async function writeBackup(entries: ReturnType<typeof backupEntries>) {
    const settled = settledBackups.current
    const report = await backups.write(backupKey, entries, settled)
    settledBackups.current = settledBackups.current.filter(path => !settled.includes(path))
    return report
  }
  async function restoreBackups(id: number) {
    const entries = workspace.sample ? [] : await backups.read(backupKey)
    if (generation.current !== id) return
    if (!entries.length) { backupsReady.current = true; return }
    const restored: Tab[] = []
    let changed = 0
    let held = 0
    for (const entry of entries) {
      const file = await fs.readChecked(entry.path).catch(() => null)
      if (entry.unverified) {
        // Never restored without a successful check by Rust; until then it stays in the backup.
        if (!file) { held++; continue }
        settledBackups.current.push(entry.path)
        if (file.sensitive) continue
      }
      const checked = file ?? { contents: '', sensitive: true }
      const disk = checked.contents
      const theirs = keptVersions(entry.theirs)
      const gone = !file && (await fs.stamps([entry.path]).catch(() => []))[0]?.state === 'missing'
      // A draft equal to the disk has nothing to bring back, unless it carries versions still waiting.
      if (normalize(disk) === normalize(entry.contents) && !gone && !(theirs && isNotebookPath(entry.path))) continue
      // Kept only because its file was deleted, and the file is back with other text: a copy in local
      // history is enough, and where that can't be made it's a choice.
      if (file && !theirs && textHash(normalize(entry.contents)) === entry.base && entry.everSensitive === false && !file.sensitive && !remote
        && new TextEncoder().encode(entry.contents).length <= historyLimit
        && await history.save(workspace.root, entry.path, entry.contents, false).then(() => true, () => false)) continue
      const outside = Boolean(file) && textHash(normalize(disk)) !== entry.base
      if (outside) changed++
      // A deleted file can't be checked again, so it keeps the verdict in the backup: called sensitive, its
      // text would be left out of the next backup.
      // Released versions don't write the flag: Rust's check of the file decides (a failed check counts).
      restored.push(draftOver({ ...fileTab(entry.path, disk, undefined, entry.everSensitive === true || (gone ? entry.everSensitive !== false : checked.sensitive)), ...(gone ? { gone } : {}) }, entry.contents, outside, theirs))
    }
    if (generation.current !== id) return
    backupsReady.current = true
    if (held) notify('Kept unsaved changes in ' + (held === 1 ? 'one file' : held + ' files') + ' that Still couldn\u2019t check yet; they come back once they can be checked.')
    if (!restored.length) return
    // Restored files keep their place among the open tabs; the others are added at the end.
    // A notebook changed since it opened keeps its text and gets the draft as a version to choose from.
    const flush = flushPendingFor(restored.map(item => item.path))
    const unflushed = new Set(flush.failed.map(item => item.path))
    commitTabs(previous => [...previous.map(tab => { const item = restored.find(entry => entry.id === tab.id); return item ? restoreDraft(tab, item, unflushed.has(tab.path)) : tab }), ...restored.filter(item => !previous.some(tab => tab.id === item.id))])
    setSelected(previous => previous && !restored.some(item => item.id === previous) ? previous : restored[0].id)
    notify.done('Brought back unsaved changes in ' + (restored.length === 1 ? fileName(restored[0].path) : restored.length + ' files') + '.'
      + (changed ? ' ' + (changed === 1 ? 'One file' : changed + ' files') + ' changed on disk since: choose which version to keep.' : ''))
  }
  useEffect(() => {
    if (!desktop || workspace.sample || !backupsReady.current) return
    const timer = setTimeout(() => { void watchSave('backup:' + backupKey, writeBackup(backupEntries()), 'Unsaved changes aren’t being kept', 'Save your files before you close Still.') }, 700)
    return () => clearTimeout(timer)
  }, [tabs])
  // If the window fails, the error screen keeps the edits made since the last backup. (Not before the kept
  // ones are back: that would replace them.)
  const keepEdits = useRef<() => Promise<string[]>>(null)
  keepEdits.current = async () => {
    if (!desktop || workspace.sample) return []
    try { flushPendingFor(null) } catch { /* a pane that failed: what it had handed over is kept */ }
    if (!backupsReady.current) return tabsRef.current.filter(dirty).map(tab => fileName(tab.path))
    return (await writeBackup(backupEntries())).dropped.map(item => fileName(item.path))
  }
  useEffect(() => {
    const keep = () => keepEdits.current!()
    const stop = async () => { if (activeJob.current) await invoke('stop_job', { id: activeJob.current.id }) }
    crash.keepEdits = keep
    crash.stopJob = stop
    return () => {
      // After a failure the error screen has taken them already.
      if (crash.keepEdits === keep) crash.keepEdits = null
      if (crash.stopJob === stop) crash.stopJob = null
    }
  }, [])

  // ---- Restarting to update: what would be lost or stop, and getting ready for it ----
  const beforeRestart = useRef<typeof restart>(restart)
  beforeRestart.current = {
    look: async (): Promise<RestartWork> => {
      flushPendingFor(null)
      const keeps = settingsRef.current.hotExit && !workspace.sample
      const files = tabsRef.current.filter(tab => !tab.diff && !tab.binary && dirty(tab)).map(tab => ({ path: tab.path, kept: keeps && tab.everSensitive === false }))
      const started = (time: number) => { const minutes = Math.floor((Date.now() - time) / 60000); return minutes < 1 ? 'just now' : minutes < 60 ? minutes + (minutes === 1 ? ' minute ago' : ' minutes ago') : 'over an hour ago' }
      const now = activeJob.current
      const running = now ? [{ name: now.kind === 'git' ? 'Git ' + now.action : now.kind === 'packages' ? 'A package change' : now.path ? fileName(now.path) : 'A process', where: 'Started ' + (now.action === 'run' ? 'from Run, ' : '') + started(now.started) }] : []
      return { files, keeps: settingsRef.current.hotExit, running: [...running, ...(await busyTerminals()).map(item => ({ name: item.name || 'A program, by the look of it', where: 'In ' + item.label }))], open: await openTransactions() }
    },
    prepare: async save => {
      const flush = flushPendingFor(null)
      if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return false }
      await Promise.all([...saving.current.values()].map(task => task.catch(() => {})))
      if (save && !await saveAllOrStop('so Still didn’t restart')) return false
      if (workspace.sample) return true
      if (!settingsRef.current.hotExit) { await backups.write(backupKey, []).catch(() => {}); return true }
      try {
        const report = await writeBackup(backupEntries())
        const lost = report.dropped.filter(item => tabsRef.current.some(tab => tab.path === item.path && tab.everSensitive === false))
        if (lost.length) notify.fail('Still didn’t restart', { detail: lost.map(item => fileName(item.path)).join(', ') + ' may hold secrets, so its unsaved edits aren’t kept. Save it first.' })
        return !lost.length
      } catch (error) {
        notify.fail('Still didn’t restart', { detail: 'Your unsaved changes couldn’t be kept. ' + writeProblem(error) })
        return false
      }
    },
  }
  useEffect(() => {
    const look = () => beforeRestart.current.look!()
    const prepare = (save: boolean) => beforeRestart.current.prepare!(save)
    Object.assign(restart, { look, prepare })
    return () => { if (restart.look === look) Object.assign(restart, { look: null, prepare: null }) }
  }, [])

  // Trusted, or no longer: what was read with (or without) the project's own tools is read again.
  const trustShown = useRef(trusted)
  useEffect(() => {
    if (trustShown.current === trusted) return
    trustShown.current = trusted
    if (remote || !desktop) return
    void refreshRuntimes(); void refreshGit(); void refreshLog(); void refreshContainer()
    if (sidebar === 'packages') void refreshPackages()
    setTexResults(previous => Object.fromEntries(Object.entries(previous).filter(([, result]) => !result.restricted)))
    editor.current?.command('lint')
  }, [trusted])
  useEffect(() => {
    if (sidebar === 'git') { void refreshGit(); void refreshLog() }
    if (sidebar === 'packages') void refreshPackages()
  }, [sidebar])

  useEffect(() => {
    if (!jobReady || !pendingVenv.current) return
    pendingVenv.current = false
    packageAction('venv')
  }, [jobReady])

  function askDiscard(title: string, description: string, action: () => void) {
    setDialog({ title, description, label: 'Discard changes', danger: true, action })
  }

  function busyGuard() {
    if (activeJob.current || runningRequest || saving.current.size || gitBusy) { notify('Wait for the current operation to finish.'); return true }
    return false
  }

  /** Why leaving now would lose something, or null. Collects pending pane text first. */
  function unsavedWarning() {
    const flush = flushPendingFor(null)
    if (!flush.ok) return new FlushError(flush.failed).message.replace(/ Nothing was lost; try again\.$/, ' Leaving now loses them.')
    const unsaved = tabsRef.current.filter(dirty)
    if (!unsaved.length) return null
    const conflicted = unsaved.filter(holdsVersions)
    return 'Open files have unsaved changes.' + (conflicted.length ? ' Other versions waiting in ' + conflicted.map(tab => fileName(tab.path)).join(', ') + ' are lost too.' : '')
  }

  // Emptied on the way out, not when asked: the person can still cancel (which folder, whether to trust it).
  const discarding = useRef(false)
  useEffect(() => () => { if (discarding.current) void backups.write(backupKey, []).catch(() => {}) }, [])
  const leaving = useRef(false)
  function leave(action: () => void, title: string) {
    if (busyGuard() || leaving.current) return
    if (!desktop || (!sessionsRef.current.some(item => !item.exited) && !dbUsed.current)) { leaveFiles(action, title); return }
    leaving.current = true
    void nothingStops(title, 'Leaving the project', 'Stop and leave', () => leaveFiles(action, title))
      .then(nothing => { leaving.current = false; if (nothing) leaveFiles(action, title) })
  }
  /** What would be lost with the unsaved files is asked next. */
  function leaveFiles(action: () => void, title: string) {
    if (busyGuard()) return
    discarding.current = false
    const warning = unsavedWarning()
    if (warning) askDiscard(title, warning, () => { discarding.current = true; action() })
    else action()
  }

  function goHome() { leave(onHome, 'Leave ' + workspace.name + '?') }

  function chooseFolder() {
    leave(() => {
      void pickFolder('Open a project folder').then(async path => {
        if (path) onSwitch(await home.open(path))
      }).catch(notify.fail)
    }, 'Switch project?')
  }

  /** Opens a single file on its own (its folder doesn't become a project). */
  function chooseFile() {
    leave(() => {
      void pickFile('Open a file').then(async path => {
        if (path) onSwitch(await home.openFile(path))
      }).catch(notify.fail)
    }, 'Switch project?')
  }
  function openFolderAsProject() {
    leave(() => { void home.open(workspace.root).then(onSwitch).catch(notify.fail) }, 'Open the whole folder?')
  }
  // A single file opens in the editor straight away.
  useEffect(() => { if (workspace.file) void openFile(workspace.file) }, [workspace.root, workspace.file])

  /** Hot exit with unsaved edits Still won't keep (files that may hold secrets): Save, Discard or Cancel.
   *  Edits kept without a check (project folder unavailable) are listed separately: they aren't lost. */
  function askProtectedClose(paths: string[], unchecked: string[] = []) {
    setDialog({
      title: 'Close Still?',
      description: "Still doesn't keep unsaved changes to files that may hold secrets, so changes to these would be lost."
        + (unchecked.length ? ' Changes to the files marked \u201ckept\u201d are kept for next time, but Still couldn\u2019t check them (the project folder isn\u2019t available); they come back only after a check.' : ''),
      list: [...paths.map(path => path + ' \u2014 may hold secrets, not kept'), ...unchecked.map(path => path + ' \u2014 kept, checked before it comes back')], label: 'Save and close',
      action: () => {
        void (async () => {
          for (const tab of tabsRef.current.filter(item => paths.includes(item.path) && dirty(item))) await storeRef.current(tab, true).catch(notify.fail)
          if (tabsRef.current.some(item => paths.includes(item.path) && dirty(item))) { notify('Some files weren’t saved, so Still stayed open.'); return }
          approvalAndClose()
        })()
      },
      secondary: { label: 'Discard and close', action: approvalAndClose },
    })
  }

  /** The databases with an open transaction, which closing the project undoes. */
  async function openTransactions() {
    if (!desktop || !dbUsed.current) return []
    return await invoke<string[] | null>('db_open_transactions').catch(() => null) ?? []
  }

  /** Asks before something stops the programs that run, or undoes open database transactions: "Closing
   *  Still", "Leaving the project". Resolves to whether there was nothing to ask. */
  async function nothingStops(title: string, what: string, label: string, proceed: () => void) {
    // A terminal that doesn't answer must not hold this up: then its screen is judged instead.
    const [terminals, open] = await Promise.all([busyTerminals(2000), openTransactions()])
    const job = activeJob.current?.kind === 'run' ? activeJob.current : null
    const running = [...(job ? [{ label: 'Run', name: job.path ? fileName(job.path) : 'A program', place: '' }] : []), ...terminals.map(item => ({ ...item, place: ' in ' + item.label }))]
    if (!running.length && !open.length) return true
    const [first] = running
    setDialog({
      title,
      description: [
        running.length > 1 ? 'Programs are still running. ' + what + ' stops them.'
          : first ? (first.name ? first.name + ' is' : 'Something may be') + ' still running' + first.place + '. ' + what + ' stops it.' : '',
        open.length > 1 ? 'Database transactions are still open. ' + what + ' undoes their changes. To keep them, run COMMIT in each first.'
          : open.length ? 'A transaction is still open in ' + open[0] + '. ' + what + ' undoes its changes. To keep them, run COMMIT first.' : '',
      ].filter(Boolean).join(' '),
      list: running.length > 1 || open.length > 1 ? [...running.map(item => item.label + ': ' + (item.name || 'a program, by the look of it')), ...open.map(name => name + ': open transaction')] : undefined,
      label: running.length ? label : label.replace('Stop', 'Undo'), action: proceed,
    })
    return false
  }

  function closeWindow() {
    void getCurrentWindow().close().catch(error => { windowCloseApproved.current = false; stopAgreed.current = false; notify.fail(error) })
  }
  function approvalAndClose() {
    windowCloseApproved.current = true
    closeWindow()
  }

  useEffect(() => {
    if (!desktop) return
    let unlisten: UnlistenFn | undefined
    let closed = false
    void getCurrentWindow().onCloseRequested(async event => {
      if (windowCloseApproved.current) return
      const agreed = stopAgreed.current
      stopAgreed.current = false
      if (!agreed && !await nothingStops('Close Still?', 'Closing Still', 'Stop and close', () => { stopAgreed.current = true; closeWindow() })) { event.preventDefault(); return }
      const flush = flushPendingFor(null)
      if (!flush.ok) {
        // A pane couldn't hand over its latest text: say so, and close only if the person agrees.
        event.preventDefault()
        askDiscard('Close Still?', new FlushError(flush.failed).message.replace(/ Nothing was lost; try again\.$/, ' Closing now loses them.'), approvalAndClose)
        return
      }
      if (tabsRef.current.some(dirty)) {
        event.preventDefault()
        if (settingsRef.current.hotExit && !workspace.sample) {
          // Keep the unsaved edits for next time, then close without asking. Edits to files that may
          // hold secrets aren't kept (Rust drops them and says which): ask what to do with those.
          const report = await writeBackup(backupEntries()).catch(() => null)
          if (report === null) askDiscard('Close Still?', "Still couldn't keep your unsaved changes for next time.", approvalAndClose)
          else if (report.dropped.length) askProtectedClose(report.dropped.map(item => item.path), report.unverified)
          else approvalAndClose()
        } else askDiscard('Close Still?', unsavedWarning() ?? 'Open files have unsaved changes.', () => { void backups.write(backupKey, []).catch(() => {}); approvalAndClose() })
      }
    }).then(stop => { if (closed) stop(); else unlisten = stop }).catch(notify.fail)
    return () => { closed = true; unlisten?.() }
  }, [])

  useEffect(() => {
    if (!desktop) return
    let unsubscribe: UnlistenFn | undefined
    let cancelled = false
    void listen<JobEvent>('job-output', ({ payload }) => {
      const current = activeJob.current
      if (!current || payload.id !== current.id) return
      setOutput(previous => {
        const last = previous.at(-1)
        if (last && (payload.kind === 'stdout' || payload.kind === 'stderr') && last.kind === payload.kind) {
          return [...previous.slice(0, -1), { ...last, text: (last.text + payload.text).slice(-180000) }]
        }
        return [...previous.slice(-299), { kind: payload.kind, text: payload.text, code: payload.code }]
      })
      if (payload.kind !== 'exit') return
      activeJob.current = null
      setJob(null)
      if (!jobSeen.current) {
        const failed = payload.code !== 0 && payload.code !== null && payload.code !== undefined
        const show = { label: 'Show output', run: () => { if (focusModeRef.current) setFocusOutput(true); else { uncover(); showDrawer('output') } } }
        if (failed && current.action !== 'debug') {
          const name = current.kind === 'git' ? 'Git ' + current.action : current.kind === 'packages' ? 'The package change' : current.path ? fileName(current.path) : 'The process'
          notify(current.kind === 'run' ? name + ' stopped with code ' + payload.code : name + ' didn’t work', { kind: 'warn', detail: '', actions: [show], about: current.action === 'push' ? 'push' : undefined })
        } else if (current.kind === 'git' && current.action === 'push' && payload.code === 0) notify.done('Pushed ' + (branchRef.current ?? 'your commits') + '.', { detail: '', about: 'push' })
      }
      if (current.kind === 'run') {
        setDiagnostics(payload.diagnostics)
        if (current.action === 'run' && current.path) {
          bump({ runs: 1, passed: payload.code === 0 ? 1 : 0 })
          setLastRun({ path: current.path, code: payload.code ?? null, time: Date.now() })
          if (latestRecord.current && !workspace.sample) journal.add({ kind: 'run', project: workspace.name, root: workspace.root, path: current.path, text: 'Ran ' + fileName(current.path), detail: payload.code === null || payload.code === undefined ? 'stopped' : 'exit ' + payload.code })
        }
      }
      if (current.kind === 'git') {
        void refreshGit()
        if (['pull', 'fetch'].includes(current.action)) void refreshLog()
        if (current.action === 'pull' && payload.code === 0) { void refreshFiles(); void ownChange(() => refreshOpenTabs(false, undefined, true)) }
        if (current.action === 'commit' && payload.code === 0) {
          setCommit(''); setCommitted(count => count + 1); void refreshLog()
          if (latestRecord.current) journal.add({ kind: 'commit', project: workspace.name, root: workspace.root, text: 'Committed “' + (current.detail ?? '').split('\n')[0].slice(0, 80) + '”' })
        }
      }
      if (current.kind === 'packages') {
        void refreshPackages()
        if (current.action === 'venv') {
          void api.runtimes(workspace.root).then(setRuntimes).catch(() => {})
          void refreshFiles()
        }
      }
    }).then(stop => {
      if (cancelled) stop()
      else { unsubscribe = stop; setJobReady(true) }
    }).catch(notify.fail)
    return () => { cancelled = true; unsubscribe?.() }
  }, [])

  function setLayout(next: PaneLayout) { layoutRef.current = next; setLayoutState(next) }
  function setPaneTabs(next: Record<string, string | null>) { paneTabsRef.current = next; setPaneTabsState(next) }
  /** Makes a pane the one in use: commands, the tab strip and the status bar follow it. */
  function focusPane(pane: string) {
    if (focusedRef.current === pane || !paneIds(layoutRef.current).includes(pane)) return
    setPaneTabs({ ...paneTabsRef.current, [focusedRef.current]: latest.current.selected || null })
    focusedRef.current = pane
    setFocused(pane)
    setSelected(paneTabsRef.current[pane] ?? '')
    editor.current = handles.current[pane] ?? null
    // Problems follow the pane in use.
    editor.current?.command('lint')
  }
  /** Shows a tab in a pane, or in a new pane at an edge or corner of it. */
  function placeTab(tabId: string, pane: string, zone: DropZone) {
    if (zone === 'center') {
      if (pane === focusedRef.current) { setSelected(tabId); requestAnimationFrame(() => editor.current?.focus()); return }
      setPaneTabs({ ...paneTabsRef.current, [pane]: tabId })
      focusPane(pane)
      requestAnimationFrame(() => requestAnimationFrame(() => handles.current[pane]?.focus()))
      return
    }
    const id = 'p' + (++paneCount.current), empty = 'p' + (++paneCount.current)
    const result = splitPane(layoutRef.current, pane, zone, id, empty)
    setLayout(result.layout)
    setPaneTabs({ ...paneTabsRef.current, [id]: tabId, ...(result.empty ? { [result.empty]: null } : {}) })
    focusPane(id)
    requestAnimationFrame(() => requestAnimationFrame(() => handles.current[id]?.focus()))
  }
  /** Opens a file dragged from the tree in a new split beside (or above, below) the pane it was dropped on. */
  async function openFileAt(path: string, pane: string, zone: Exclude<DropZone, 'center'>) {
    if (!tabsRef.current.some(tab => tab.id === path) || !(latest.current.selected || panes.length > 1)) {
      if (!latest.current.selected && panes.length <= 1) { await openFile(path); return }
      const binary = binaryKind(path)
      const file = binary ? { contents: '', sensitive: false } : await fs.readChecked(path).catch(error => { notify.fail(error); return null })
      if (file === null) return
      commitTabs(previous => previous.some(tab => tab.id === path) ? previous : [...previous, binary ? { ...fileTab(path, '', undefined, false), binary } : fileTab(path, file.contents, undefined, file.sensitive)])
      expandParents(path)
    }
    placeTab(path, pane, zone)
  }
  function treeDrag(entry: Entry | null, x: number, y: number) {
    const target = entry ? dropTarget(x, y) : null
    setFileDrag(entry && target?.kind === 'pane' ? { name: entry.name, x, y, target } : null)
  }
  function treeDrop(entry: Entry, x: number, y: number) {
    const target = dropTarget(x, y)
    if (target?.kind === 'pane' && target.zone !== 'center') void openFileAt(entry.path, target.pane, target.zone)
  }
  function closePane(pane: string) {
    const next = removePane(layoutRef.current, pane)
    if (!next) return
    // The pane's notebook hands over its pending text before it goes; if it can't, the pane stays.
    const shown = tabsRef.current.find(tab => tab.id === (pane === focusedRef.current ? latest.current.selected : paneTabsRef.current[pane]))
    if (shown) { const flush = flushPendingFor([shown.path]); if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return } }
    const order = paneIds(layoutRef.current)
    setLayout(next)
    delete handles.current[pane]
    const { [pane]: _gone, ...rest } = paneTabsRef.current
    if (focusedRef.current === pane) {
      const ids = paneIds(next)
      const target = ids[Math.max(0, Math.min(order.indexOf(pane), ids.length - 1))]
      focusedRef.current = target
      setFocused(target)
      setSelected(rest[target] ?? '')
      editor.current = handles.current[target] ?? null
      requestAnimationFrame(() => handles.current[target]?.focus())
    }
    setPaneTabs(rest)
  }
  function splitRight(tab: Tab | undefined = active, zone: DropZone = 'right') { if (tab) placeTab(tab.id, focusedRef.current, zone) }
  // A pane whose file was closed goes away (the pane in use moves on to another tab instead).
  useEffect(() => {
    const ids = new Set(tabs.map(tab => tab.id))
    for (const pane of paneIds(layoutRef.current)) {
      const tab = paneTabsRef.current[pane]
      if (pane !== focusedRef.current && tab && !ids.has(tab)) closePane(pane)
    }
  }, [tabs])

  // ---- Dragging tabs: along the strip to reorder, onto a pane to show or split ----
  function dropTarget(x: number, y: number): DropTarget | null {
    const element = document.elementFromPoint(x, y)
    const strip = element?.closest('.tab-scroll')
    if (strip) {
      const items = [...strip.querySelectorAll<HTMLElement>('.tab:not(.is-ghost)')]
      let index = items.findIndex(item => { const box = item.getBoundingClientRect(); return x < box.left + box.width / 2 })
      if (index < 0) index = items.length
      const box = (items[index] ?? items.at(-1))?.getBoundingClientRect()
      const area = strip.getBoundingClientRect()
      return { kind: 'strip', index, left: box ? (items[index] ? box.left : box.right) : area.left, top: area.top + 8, height: area.height - 16 }
    }
    const paneElement = element?.closest<HTMLElement>('[data-pane]')
    if (paneElement?.dataset.pane) { const box = paneElement.getBoundingClientRect(); return { kind: 'pane', pane: paneElement.dataset.pane, zone: zoneAt(box, x, y), box } }
    return null
  }
  function tabPointerDown(event: ReactPointerEvent, tab: Tab) {
    if (event.button !== 0 || (event.target as Element).closest('.tab-close')) return
    const start = { x: event.clientX, y: event.clientY }
    const element = event.currentTarget as HTMLElement
    let cancelled = false, lifted: Lifted = null
    const move = (next: PointerEvent) => {
      if (cancelled) return
      if (!tabDragRef.current && Math.hypot(next.clientX - start.x, next.clientY - start.y) < 6) return
      if (!tabDragRef.current && tabSlider.ref.current) lifted = liftTab(tabSlider.ref.current, element, start.x)
      const target = dropTarget(next.clientX, next.clientY)
      // Along the row the tab itself moves and the others make room; elsewhere its name goes with the pointer.
      if (target?.kind === 'strip' && lifted) { target.index = lifted.move(next.clientX); target.lifted = true } else lifted?.rest()
      const value = { tab: tab.id, x: next.clientX, y: next.clientY, target }
      tabDragRef.current = value
      setTabDrag(value)
    }
    const finish = () => {
      window.removeEventListener('pointermove', move); window.removeEventListener('pointerup', up); window.removeEventListener('keydown', key, true)
      const dropped = tabDragRef.current
      tabDragRef.current = null
      setTabDrag(null)
      lifted?.end()
      return dropped
    }
    const up = () => {
      const dropped = finish()
      if (!dropped || cancelled) return
      suppressTabClick.current = true
      setTimeout(() => { suppressTabClick.current = false }, 0)
      const target = dropped.target
      if (target?.kind === 'strip') {
        commitTabs(previous => {
          const from = previous.findIndex(item => item.id === dropped.tab)
          if (from < 0) return previous
          const to = target.index > from ? target.index - 1 : target.index
          const next = previous.slice()
          const [moved] = next.splice(from, 1)
          next.splice(to, 0, moved)
          return next
        })
      } else if (target?.kind === 'pane') placeTab(dropped.tab, target.pane, target.zone)
    }
    const key = (next: KeyboardEvent) => { if (next.key === 'Escape') { next.preventDefault(); next.stopPropagation(); cancelled = true; finish() } }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up)
    window.addEventListener('keydown', key, true)
  }

  // The notice about a notebook's two versions leaves the screen with the notebook, and is over once one is chosen.
  const shownBook = tabs.find(tab => tab.id === selected && isNotebookPath(tab.path))?.path
  useEffect(() => shownBook ? () => notices.leave('versions:' + shownBook) : undefined, [shownBook])
  useEffect(() => {
    for (const { about } of notices.get().list) if (about?.startsWith('versions:') && !tabs.some(tab => 'versions:' + tab.path === about && hasConflict(tab))) notices.settle(about)
  }, [tabs])

  // ---- PDFs, images and LaTeX ----
  useEffect(() => {
    if (Object.keys(unreadable).some(path => !tabs.some(tab => tab.path === path))) setUnreadable(previous => Object.fromEntries(Object.entries(previous).filter(([path]) => tabs.some(tab => tab.path === path))))
    for (const tab of tabs) {
      if (!tab.binary || binaries[tab.path] || unreadable[tab.path]) continue
      const path = tab.path
      void fs.readBinary(path).then(data => setBinaries(previous => ({ ...previous, [path]: fromBase64(data) })))
        .catch(error => setUnreadable(previous => ({ ...previous, [path]: error instanceof Error ? error.message : String(error) })))
    }
  }, [tabs])
  const texWorks = desktop && !remote
  function compileTex(path: string) {
    if (!texWorks) { setTexResults(previous => previous[path] ? previous : { ...previous, [path]: { pdf: null, engine: null, seconds: 0, errors: [], log: '' } }); return }
    // It compiles by itself, so it doesn't ask.
    if (!trustedRef.current) { setTexResults(previous => ({ ...previous, [path]: { pdf: null, engine: null, seconds: 0, errors: [], log: '', restricted: true } })); return }
    setTexBusy(previous => previous.includes(path) ? previous : [...previous, path])
    // A failed compile keeps showing the last PDF that worked.
    void tex.compile(workspace.root, path).then(result => setTexResults(previous => ({ ...previous, [path]: { ...result, pdf: result.pdf ?? previous[path]?.pdf ?? null } }))).catch(notify.fail)
      .finally(() => setTexBusy(previous => previous.filter(item => item !== path)))
  }
  // A LaTeX file shown with its preview is compiled when it first appears (and again on each save).
  const texShown = shownTabs.filter(tab => !tab.diff && docKind(tab.path) === 'tex' && (tab.view ?? 'split') !== 'edit').map(tab => tab.path).join('|')
  useEffect(() => { for (const path of texShown ? texShown.split('|') : []) if (!texResults[path] && !texBusy.includes(path)) compileTex(path) }, [texShown, trusted])

  /** The arrow keys are going along the tabs: the file shows, but the keyboard stays there. */
  const stayInTabs = useRef(false)
  /** The tab being closed was closed from the row of tabs with the keyboard. */
  const closedInTabs = useRef(false)
  const focusOpenTab = () => tabSlider.ref.current?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')?.focus()
  function moveTab(step: number) {
    const inRow = Boolean(document.activeElement?.closest('.tab-list'))
    commitTabs(previous => {
      const from = previous.findIndex(tab => tab.id === latest.current.selected), to = from + step
      if (from < 0 || to < 0 || to >= previous.length) return previous
      const next = previous.slice()
      ;[next[from], next[to]] = [next[to], next[from]]
      return next
    })
    // Moved in the page, the tab lost the focus.
    if (inRow) requestAnimationFrame(focusOpenTab)
  }

  function activate(path: string) {
    if (latest.current.selected === path) editor.current?.focus()
    else setSelected(path)
  }

  /** These open in the Database tab, never beside other files. */
  const isDatabase = (path: string) => /\.(db|sqlite|sqlite3|db3)$/i.test(path) && desktop && !remote
  function expandParents(path: string) {
    const ancestors: string[] = []
    for (let parent = parentPath(path); parent; parent = parentPath(parent)) ancestors.push(parent)
    if (!ancestors.length) return
    setExpanded(previous => new Set([...previous, ...ancestors]))
    for (const item of ancestors) if (!directories[item]) void directory(item)
  }

  async function openFile(path: string) {
    const id = generation.current
    // A SQLite file opens in the Database tab.
    if (isDatabase(path)) { setDbFocus(previous => ({ path, nonce: (previous?.nonce ?? 0) + 1 })); showDrawer('database'); return }
    if (tabsRef.current.some(tab => tab.id === path)) {
      activate(path)
      const jump = pendingJump.current
      if (jump?.path === path && latest.current.selected === path) { pendingJump.current = null; editor.current?.jump(jump.line, jump.column, jump.length) }
      return
    }
    if (opening.current.has(path)) return opening.current.get(path)
    const binary = binaryKind(path)
    const task = (binary ? Promise.resolve({ contents: '', sensitive: false }) : fs.readChecked(path)).then(file => {
      if (generation.current !== id) return
      commitTabs(previous => previous.some(tab => tab.id === path) ? previous : [...previous, binary ? { ...fileTab(path, '', undefined, false), binary } : fileTab(path, file.contents, undefined, file.sensitive)])
      activate(path)
      expandParents(path)
    }).catch(error => {
      if (generation.current === id) { pendingJump.current = null; notify.fail(error) }
    }).finally(() => { if (generation.current === id) opening.current.delete(path) })
    opening.current.set(path, task)
    return task
  }

  function paneHandle(pane: string, handle: EditorHandle | null) {
    handles.current[pane] = handle
    if (focusedRef.current !== pane) return
    editor.current = handle
    const jump = pendingJump.current
    if (handle && jump && jump.path === latest.current.selected) {
      pendingJump.current = null
      requestAnimationFrame(() => handle.jump(jump.line, jump.column, jump.length))
    }
  }

  function jumpTo(item: { path: string; line: number; column?: number; length?: number }) {
    const current = tabsRef.current.find(tab => tab.id === latest.current.selected)
    if (current && current.path === item.path && !current.diff && !current.binary) { editor.current?.jump(item.line, item.column, item.length); return }
    const other = paneIds(layoutRef.current).find(pane => pane !== focusedRef.current && paneTabsRef.current[pane] === item.path)
    if (other) { focusPane(other); requestAnimationFrame(() => handles.current[other]?.jump(item.line, item.column, item.length)); return }
    pendingJump.current = item
    void openFile(item.path)
  }

  useEffect(() => {
    if (stayInTabs.current) { stayInTabs.current = false; return }
    if (!selected || palette !== null || dialog || !active) return
    const id = requestAnimationFrame(() => editor.current?.focus())
    return () => cancelAnimationFrame(id)
  }, [selected, !!active])

  async function openDiff(change: Change, indexed: boolean) {
    const id = generation.current
    try {
      const diff = await api.diff(workspace.root, change, indexed)
      if (generation.current !== id) return
      const key = (indexed ? 'staged:' : 'working:') + change.path
      const tab: Tab = { id: key, path: change.path, contents: '', saved: '', diff, staged: indexed }
      commitTabs(previous => previous.some(item => item.id === key) ? previous.map(item => item.id === key ? tab : item) : [...previous, tab])
      uncover()
      activate(key)
    } catch (error) { notify.fail(error) }
  }

  function closeTabs(close: Tab[]) {
    for (const tab of close) forgetViewer(tab.path)
    const ids = new Set(close.map(tab => tab.id))
    const current = tabsRef.current
    const index = current.findIndex(item => item.id === latest.current.selected)
    const next = current.filter(item => !ids.has(item.id))
    commitTabs(next)
    const inTabs = closedInTabs.current
    closedInTabs.current = false
    if (ids.has(latest.current.selected)) {
      stayInTabs.current = inTabs && next.length > 0
      setSelected(next[Math.min(Math.max(index, 0), next.length - 1)]?.id ?? '')
    }
    // What had the focus may have gone with the tab.
    requestAnimationFrame(() => {
      stayInTabs.current = false
      if (inTabs && next.length) focusOpenTab()
      else if (document.activeElement === document.body) { if (next.length) editor.current?.focus(); else document.querySelector<HTMLElement>('.empty-keys button')?.focus() }
    })
  }

  /** Closes the tabs `select` picks, asking first if any have unsaved changes. Pending pane text is
   *  collected first and the tabs are picked again afterwards, so the question sees the latest state;
   *  if a pane can't hand over its text, nothing closes. */
  function closeTabsSafely(select: () => Tab[], title: string, inTabs = false) {
    closedInTabs.current = inTabs
    const flush = flushPendingFor([...new Set(select().map(tab => tab.path))])
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    const chosen = select()
    const unsaved = chosen.filter(dirty)
    if (!unsaved.length) { closeTabs(chosen); return }
    const ids = new Set(chosen.map(tab => tab.id))
    const conflicted = unsaved.filter(holdsVersions)
    askDiscard(title, (chosen.length === 1 ? onlyGone(chosen[0]) ? 'The file was deleted, so its text is only in this tab.' : 'This file has unsaved changes.' : 'Some have unsaved changes.')
      + (conflicted.length ? ' Other versions waiting in ' + conflicted.map(tab => fileName(tab.path)).join(', ') + ' are lost too.' : ''),
      () => closeTabs(tabsRef.current.filter(tab => ids.has(tab.id))))
  }

  function closeTab(tab: Tab, inTabs = false) {
    closeTabsSafely(() => tabsRef.current.filter(item => item.id === tab.id), 'Close ' + fileName(tab.path) + '?', inTabs)
  }
  const closeSavedTabs = () => closeTabsSafely(() => tabsRef.current.filter(tab => !dirty(tab)), 'Close saved tabs?')

  /** Saves one tab. `bringBack`: the person asked to save, so a file deleted outside Still is made again;
   *  otherwise that waits for them. */
  async function store(tab?: Tab, bringBack = false): Promise<void> {
    if (!tab || tab.diff || tab.binary) return
    const id = generation.current
    const key = tab.id
    const previousSave = saving.current.get(key)
    if (previousSave) { await previousSave; return store(tab, bringBack) }
    // The latest text first: a notebook may still hold keystrokes it hasn't handed over.
    const flush = flushPendingFor([tab.path])
    if (!flush.ok) throw new FlushError(flush.failed)
    let current = tabsRef.current.find(item => item.id === tab.id)
    if (current && hasConflict(current)) throw new ConflictError(current.path)
    if (current?.gone && !bringBack) throw new DeletedError(current.path)
    /** Formatting and tidying replace the text only if it's still what they started from. */
    const replaceText = (text: string) => {
      const base = current!.contents
      commitTabs(tabs => tabs.map(item => item.id === key ? applyEdit(item, text, base) : item))
      current = tabsRef.current.find(item => item.id === key)
    }
    if (current && settings.formatOnSave && current.id === latest.current.selected && dirty(current) && !remote) {
      if (await formatDocument(true)) {
        const text = editor.current?.text()
        if (text !== undefined) replaceText(text)
      }
      // While the formatter ran, the assistant may have changed the file (or be saving it now).
      if (saving.current.has(key)) return store(tab, bringBack)
      current = tabsRef.current.find(item => item.id === key)
    }
    if (current && (settings.trimOnSave || settings.finalNewline) && current.id === latest.current.selected && editor.current?.file === current.path) {
      const tidied = editor.current.tidy({ trim: settings.trimOnSave, finalNewline: settings.finalNewline })
      if (tidied !== null && tidied !== current.contents) replaceText(tidied)
    }
    if (current && hasConflict(current)) throw new ConflictError(current.path)
    if (!current || (!dirty(current) && !current.gone)) return
    if (current.gone && !bringBack) throw new DeletedError(current.path)
    const target = current
    // A deleted file is made anew, which fails if something else made it meanwhile. Once it's there, it's an
    // empty file with unsaved text in its tab, whatever happens to the rest of the save.
    const base = target.gone ? '' : target.saved
    const ready = target.gone ? fs.create(target.path).then(() => {
      if (generation.current === id) commitTabs(items => items.map(item => item.id === key ? { ...item, gone: undefined, saved: '' } : item))
    }) : Promise.resolve()
    const task = ready.then(() => fs.save(target.path, target.contents, base)).then(() => {
      if (generation.current !== id) return
      const { added, removed } = lineChanges(target.saved, target.contents)
      if (added || removed) {
        bump({ added })
        if (record && !workspace.sample) journal.add({ kind: 'edit', project: workspace.name, root: workspace.root, path: target.path, text: 'Edited ' + fileName(target.path), detail: '+' + added + ' −' + removed, added, removed })
      }
      if (!remote && !workspace.sample) keepHistory(target.path, target.contents, target.everSensitive !== false, base)
      notices.settle('save:' + key)
      tellServers([{ path: target.path, type: 'changed' }])
      if (docKind(target.path) === 'tex') compileTex(target.path)
      testsAfterSave(target.path)
      // Marked saved only if no outside change arrived meanwhile (that one is newer than what we wrote).
      commitTabs(items => items.map(item => item.id === target.id ? markSavedIf(item, base, target.contents) : item))
      if (target.gone) void refreshFiles(undefined, id)
      void refreshGit(id)
    }, async (error: unknown) => {
      // Refused (usually: the file changed on disk). Both versions are kept to choose from.
      const [stamp] = generation.current === id ? await fs.stamps([target.path]).catch(() => []) : []
      if (stamp) await lookAt(tabsRef.current.find(item => item.id === key) ?? target, stamp, id, { duringSave: true })
      const now = tabsRef.current.find(item => item.id === key)
      if (now && generation.current === id && (changedOutside(error) || target.gone)) {
        if (hasConflict(now)) throw new ConflictError(now.path)
        if (now.gone && !target.gone) throw new DeletedError(now.path)
      }
      throw error
    })
    saving.current.set(key, task)
    try { await task } finally { if (saving.current.get(key) === task) saving.current.delete(key) }
  }

  /** A copy for local history. Larger ones it doesn't take, which is no failure. */
  function keepHistory(path: string, text: string, sensitive: boolean, before?: string) {
    if (new TextEncoder().encode(text).length > historyLimit) return
    void watchSave('history:' + workspace.root, history.save(workspace.root, path, text, sensitive, before), 'Local history isn’t being kept', 'Your files are saved, but earlier versions aren’t.')
  }

  /** Says that a file wasn't saved, and offers what helps. */
  function saveFailed(tab: Tab | undefined, error: unknown) {
    const about = tab && 'save:' + tab.id
    if (!tab || waiting(error) || changedOutside(error)) { notify.fail(error, { about }); return }
    notify.fail(fileName(tab.path) + ' couldn’t be saved', {
      about, detail: writeProblem(error) + ' Your edits are safe in this tab.',
      actions: [
        { label: 'Try again', run: () => { const now = tabsRef.current.find(item => item.id === tab.id); if (now) void saveRef.current(now) } },
        { label: 'Save as…', run: () => { uncover(); setSaveAsFor(tab.id) } },
      ],
    })
  }
  // A closed tab has nothing left to save.
  const openIds = useRef<string[]>([])
  useEffect(() => {
    const ids = tabs.map(tab => tab.id)
    for (const id of openIds.current) if (!ids.includes(id)) notices.settle('save:' + id)
    openIds.current = ids
  }, [tabs])

  const storeRef = useRef(store)
  storeRef.current = store

  /** Save, as the person asked for it. If the file changed outside Still, ask what to do. In a
   *  comparison it's the file that's saved. */
  async function saveNow(from?: Tab) {
    const tab = from?.compare ? tabsRef.current.find(item => item.id === from.path) : from
    try { await store(tab, true) } catch (error) {
      if (tab && error instanceof ConflictError && !isNotebookPath(error.path)) { setSaveAsk(tab.id); return }
      saveFailed(tab, error)
      // The disk's version can't be shown (it isn't text), so there's nothing to compare: another name is left.
      const now = tabsRef.current.find(item => item.id === tab?.id)
      if (now && changedOutside(error) && !hasConflict(now) && !now.gone) setSaveAsFor(now.id)
    }
  }
  const saveRef = useRef(saveNow)
  saveRef.current = saveNow
  /** Saves before running, debugging or profiling a file. False if it couldn't, after saying why. */
  async function savedFirst(tab: Tab) {
    try { await store(tab); return true } catch (error) { saveFailed(tab, error); return false }
  }

  /** Saves every file with unsaved changes; returns those that weren't saved and why. */
  async function saveEach(quiet: boolean, bringBack = false) {
    const failed: { tab: Tab; error: unknown }[] = []
    for (const tab of tabsRef.current.filter(dirty)) {
      if (tab.diff || tab.binary) continue
      if (quiet && (hasConflict(tab) || tab.gone)) continue
      if (!bringBack && onlyGone(tab)) continue
      try { await store(tab, bringBack) } catch (error) { failed.push({ tab, error }) }
    }
    return failed
  }
  /** Save all (menu, palette, shortcut): says which files weren't saved. */
  async function saveAllCommand() {
    const failed = await saveEach(false, true)
    if (failed.length === 1) saveFailed(failed[0].tab, failed[0].error)
    else if (failed.length) notify.fail(failed.length + ' files weren\u2019t saved: ' + failed.map(item => fileName(item.tab.path) + (item.error instanceof ConflictError ? isNotebookPath(item.tab.path) ? ' (versions waiting)' : ' (changed outside Still)' : '')).join(', ') + '.')
  }
  /** Auto save: files with versions waiting, deleted ones, and those whose pane couldn't hand over its
   *  text, wait quietly for the person; other failures are shown. */
  async function autoSaveAll() {
    // Said once: it tries again after every pause in typing.
    for (const item of await saveEach(true)) if (!waiting(item.error) && !notices.reported('save:' + item.tab.id)) saveFailed(item.tab, item.error)
  }
  /** Before something that needs every file on disk (stash, tests): true only if everything is saved. */
  async function saveAllOrStop(what = 'so Still stopped') {
    const failed = await saveEach(false, what !== 'so Still stopped')
    if (!failed.length) return true
    if (failed.length === 1) saveFailed(failed[0].tab, failed[0].error)
    else notify.fail(failed.length + ' files couldn\u2019t be saved (' + failed.map(item => fileName(item.tab.path)).join(', ') + '), ' + what + '.')
    return false
  }

  // Auto save after a pause in typing.
  // (A file waiting for a choice counts again once one is made.)
  const dirtySignature = tabs.filter(tab => dirty(tab) && !hasConflict(tab) && !tab.gone).map(tab => tab.id + ':' + tab.contents.length).join('|')
  useEffect(() => {
    if (settings.autoSave !== 'delay' || !dirtySignature) return
    const timer = setTimeout(() => { void autoSaveAll() }, 1200)
    return () => clearTimeout(timer)
  }, [dirtySignature, settings.autoSave])
  useEffect(() => {
    if (settings.autoSave !== 'blur') return
    const blur = () => { void autoSaveAll() }
    addEventListener('blur', blur)
    return () => removeEventListener('blur', blur)
  }, [settings.autoSave])

  /** Closes what fills the window (a full view, the maximized sidebar), so what opens next is seen. */
  function uncover() { setFullView(null); setMaximized(previous => previous === 'side' ? null : previous) }

  /** `text`: what the file will hold, when that is already known (an assistant's message). */
  function newFile(folder = '', text?: string) { setNewFileIn({ folder, text }) }
  async function makeFile(path: string, text: string) {
    const id = generation.current
    await fs.create(path)
    if (generation.current !== id) return
    if (text) await fs.save(path, text, '').catch(notify.fail)
    // The window has done its part and closes; the file opens behind it.
    uncover()
    void openFile(path).then(() => {
      const folders: string[] = []
      for (let folder = parentPath(path); folder; folder = parentPath(folder)) folders.push(folder)
      void refreshFiles(new Set([...latest.current.expanded, ...folders]), id)
      void refreshGit(id)
    })
  }

  function newFolder(folder = '') {
    const id = generation.current
    setDialog({
      title: 'New folder', description: 'Enter a folder path relative to the ' + (remote ? 'remote folder.' : 'workspace.'), input: folder ? folder + '/' : '',
      placeholder: 'src/utils', inputLabel: 'Folder path', label: 'Create folder',
      action: path => { void fs.createFolder(path).then(() => {
        if (generation.current !== id) return
        setExpanded(previous => new Set([...previous, path, parentPath(path)].filter(Boolean)))
        void refreshFiles(new Set([...latest.current.expanded, path, parentPath(path)].filter(Boolean)), id)
      }).catch(notify.fail) },
    })
  }

  function renameEntry(entry: Entry) {
    setDialog({
      title: 'Rename or move', description: 'Type a new name, or a path in another folder to move it there.', input: entry.path, inputLabel: 'New path', placeholder: entry.path, label: 'Rename',
      action: to => { void moveEntry(entry, to.replace(/^\/+|\/+$/g, '')) },
    })
  }

  /** Moves or renames a file or folder; if code imports it, offers to update those imports too. */
  async function moveEntry(entry: Entry, to: string) {
    // The same move asked for twice, before the first is done.
    if (!to || to === entry.path || moving.current.has(entry.path)) return
    if (to.startsWith(entry.path + '/')) { notify('A folder can’t move inside itself.'); return }
    let updates: ImportUpdate[] = []
    let unchecked = false
    moving.current.add(entry.path)
    if (settings.updateImports && (entry.directory || /\.(py|java|m?[jt]sx?|c[jt]s)$/.test(entry.path))) {
      try {
        const { files, more } = await everyFile(fs)
        const read = async (path: string) => tabsRef.current.find(tab => tab.path === path && !tab.diff)?.contents ?? fs.read(path)
        // Reading a file on a server takes far longer.
        const found = await importUpdatesForMove(files, read, entry.path, to, entry.directory, remote ? 4000 : 20_000)
        updates = found.updates
        unchecked = more || found.unread > 0
      } catch (error) { unchecked = true; console.warn('Working out import changes failed', error) }
    }
    moving.current.delete(entry.path)
    const verb = parentPath(to) === parentPath(entry.path) ? 'Rename' : 'Move'
    const missed = 'Still couldn’t check every file for imports, so some may still point to the old place.'
    if (!updates.length) { finishMove(entry, to, [], unchecked ? missed : undefined); return }
    const others = updates.filter(update => update.path !== to && !update.path.startsWith(to + '/'))
    setDialog({
      title: verb + ' ' + entry.name,
      description: (others.length ? `${others.length === 1 ? 'One file imports' : others.length + ' files import'} ${entry.directory ? 'from this folder' : 'it'}. Update ${others.length === 1 ? 'its imports' : 'their imports'} to the new place?` : 'Update the imports inside it to match the new place?') + (unchecked ? ' ' + missed : ''),
      list: updates.map(update => update.path),
      label: verb + ' and update imports',
      secondary: { label: 'Just ' + verb.toLowerCase(), action: () => finishMove(entry, to, []) },
      action: () => finishMove(entry, to, updates),
    })
  }

  /** `note`: something to say once it's done. */
  function finishMove(entry: Entry, to: string, updates: ImportUpdate[], note?: string) {
        if (moving.current.has(entry.path)) return
        // Pending pane text lands in its tab before the tab follows the file to its new path.
        const flush = flushPendingFor(tabsRef.current.filter(tab => tab.path === entry.path || tab.path.startsWith(entry.path + '/') || updates.some(update => update.path === tab.path)).map(tab => tab.path))
        if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
        moving.current.add(entry.path)
        void ownChange(() => fs.rename(entry.path, to).finally(() => moving.current.delete(entry.path)).then(async () => {
          const moved = (path: string) => path === entry.path ? to : path.startsWith(entry.path + '/') ? to + path.slice(entry.path.length) : null
          commitTabs(previous => previous.map(tab => {
            const next = moved(tab.path)
            return next && !tab.diff ? nextTab(tab, { id: next, path: next }) : tab
          }))
          // The new path is judged too; the flag can only stay or become true.
          for (const tab of tabsRef.current) { const next = moved(tab.path); if (next && !tab.diff) void markIfSensitive(next) }
          setSelected(previous => moved(previous) ?? previous)
          // What was cut has been moved, so it can't be pasted again.
          setClip(previous => { const next = previous && moved(previous.entry.path); return previous?.cut && previous.entry.path === entry.path && parentPath(to) !== parentPath(entry.path) ? null : previous && next ? { ...previous, entry: { ...previous.entry, path: next, name: fileName(next) } } : previous })
          setSearchSeed(previous => { const next = previous?.folder && moved(previous.folder); return previous && next ? { ...previous, folder: next } : previous })
          setExpanded(previous => new Set([...previous].map(path => moved(path) ?? path).concat(parentPath(to)).filter(Boolean)))
          void refreshFiles(new Set([...latest.current.expanded].map(path => moved(path) ?? path).concat(parentPath(to)).filter(Boolean)))
          tellServers([{ path: entry.path, type: 'deleted' }, { path: to, type: 'created' }])
          // Files are saved with their new imports; a tab with unsaved work keeps it and just takes
          // the change, so nothing you typed is written before you save it.
          let failed = 0
          for (const update of updates) {
            const open = tabsRef.current.find(tab => !tab.diff && (tab.path === update.path || moved(tab.path) === update.path))
            // Typed in since its new imports were worked out: what was typed stays, and the imports are left.
            if (open && open.contents !== update.before) { failed++; continue }
            const dirty = open && open.contents !== open.saved
            try { if (!dirty) await fs.save(update.path, update.after, open?.saved ?? update.before) } catch { failed++; continue }
            if (open) commitTabs(previous => previous.map(tab => (tab.id === open.id || tab.id === update.path) && tab.contents === update.before ? { ...tab, contents: update.after, saved: dirty ? tab.saved : update.after } : tab))
          }
          if (updates.length) { tellServers(updates.map(update => ({ path: update.path, type: 'changed' as const }))); notify(`Updated imports in ${updates.length - failed} file${updates.length - failed === 1 ? '' : 's'}${failed ? `; ${failed} couldn’t be changed` : ''}.`) }
          if (note) notify(note)
          void refreshGit()
        }).catch(notify.fail))
  }

  function deleteEntry(entry: Entry) {
    const affected = () => tabsRef.current.filter(tab => !tab.diff && (tab.path === entry.path || tab.path.startsWith(entry.path + '/')))
    const flush = flushPendingFor(affected().map(tab => tab.path))
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    // Unsaved work in open files is lost with the file, so that always asks first.
    const unsaved = affected().filter(dirty)
    const run = () => {
      void ownChange(() => fs.remove(entry.path).then(() => {
        const open = forgetPath(entry.path)
        closeTabs(tabsRef.current.filter(tab => !tab.diff && (tab.path === entry.path || tab.path.startsWith(entry.path + '/'))))
        void refreshFiles(open)
        void refreshGit()
        if (!remote && desktop) notify.done(entry.name + ' was moved to the trash.')
      }).catch(notify.fail))
    }
    if (settings.confirmDelete || remote || unsaved.length) setDialog({
      title: 'Delete ' + entry.name + '?', label: remote ? 'Delete permanently' : 'Move to trash', danger: true, action: run,
      description: (remote ? 'This permanently deletes it on the server. It cannot be undone.' : (entry.directory ? 'The folder and everything in it' : 'The file') + ' will be moved to the system trash.')
        + (unsaved.length ? ' Unsaved changes in ' + unsaved.map(tab => fileName(tab.path)).join(', ') + (unsaved.some(holdsVersions) ? ', and the other versions waiting there,' : '') + ' will be lost.' : ''),
    })
    else run()
  }

  /** A file or folder is gone: it can't be pasted, searched in or listed any more. Returns the folders still open. */
  function forgetPath(path: string) {
    const gone = (item: string) => item === path || item.startsWith(path + '/')
    setClip(previous => previous && gone(previous.entry.path) ? null : previous)
    setSearchSeed(previous => previous?.folder && gone(previous.folder) ? { ...previous, folder: '' } : previous)
    const left = (folders: Set<string>) => new Set([...folders].filter(folder => !gone(folder)))
    setExpanded(left)
    return left(latest.current.expanded)
  }

  const closeMenu = useCallback(() => setMenu(null), [])
  function copyText(text: string) { void clipboard.write(text).then(() => notify.done('Copied ' + text)).catch(notify.fail) }
  const absolute = (path: string) => {
    const separator = workspace.root.includes('\\') ? '\\' : '/'
    return path ? workspace.root.replace(/[\\/]$/, '') + separator + path.split('/').join(separator) : workspace.root
  }

  /** Copies a file or folder into `folder`, under a free name if its own is taken there. */
  function copyInto(entry: Entry, folder: string) {
    const id = generation.current
    // One at a time: each has to see the names the ones before it took.
    copies.current = copies.current.then(() => copyOne(entry, folder, id))
  }
  async function copyOne(entry: Entry, folder: string, id: number) {
    if (generation.current !== id) return
    const flush = flushPendingFor(tabsRef.current.map(tab => tab.path).filter(path => path === entry.path || path.startsWith(entry.path + '/')))
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    try {
      if (entry.directory && (folder === entry.path || folder.startsWith(entry.path + '/'))) throw new Error('A folder can’t be copied into itself.')
      const name = copyName(entry.name, entry.directory, (await fs.list(folder)).map(item => item.name))
      const unsaved = tabsRef.current.some(tab => !tab.diff && dirty(tab) && (tab.path === entry.path || tab.path.startsWith(entry.path + '/')))
      await fs.copy(entry.path, (folder ? folder + '/' : '') + name)
      if (generation.current !== id) return
      if (unsaved) notify.done('Copied as last saved. Your unsaved changes aren’t in the copy.')
      if (folder) setExpanded(previous => new Set([...previous, folder]))
      void refreshFiles(new Set([...latest.current.expanded, folder].filter(Boolean)), id)
      void refreshGit(id)
    } catch (error) { if (generation.current === id) notify.fail(error) }
  }
  function paste(folder: string) {
    if (!clip) return
    const { entry, cut } = clip
    if (!cut) { copyInto(entry, folder); return }
    // Cut and pasted: moved, as dragging it there does. (Its imports are looked after too.)
    void moveEntry(entry, (folder ? folder + '/' : '') + entry.name)
  }

  /** The file as it was in the last commit beside the file as it is now, unsaved edits included. */
  async function openSinceCommit(change: Change) {
    const id = generation.current
    const flush = flushPendingFor([change.path])
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    try {
      const open = tabsRef.current.find(tab => tab.path === change.path && !tab.diff)
      const [before, after] = await Promise.all([
        desktop ? editorSupport.head(workspace.root, change.original ?? change.path) : api.diff(workspace.root, change, false).then(diff => diff.before),
        open ? open.contents : fs.read(change.path),
      ])
      if (generation.current !== id) return
      uncover()
      const key = 'commit:' + change.path
      const tab: Tab = { id: key, path: change.path, contents: '', saved: '', diff: { before: normalize(before ?? ''), after }, staged: false }
      commitTabs(previous => previous.some(item => item.id === key) ? previous.map(item => item.id === key ? tab : item) : [...previous, tab])
      activate(key)
    } catch (error) { if (generation.current === id) notify.fail(error) }
  }

  /** What the menus of the sidebar, the tabs and source control all offer for a file or folder. What
   *  doesn't apply is left out. */
  function sharedActions(path: string, directory: boolean): FileActions {
    const change = directory || remote ? undefined : status.changes.find(item => item.path === path)
    return {
      history: !directory && desktop && !remote && (() => openHistory(path)),
      // A file that isn't in the last commit has nothing to compare with.
      changes: change && change.worktree !== '?' && change.index !== 'A' && !binaryKind(path) && (() => { void openSinceCommit(change) }),
      copyPath: () => copyText(remote ? (workspace.root + '/' + path).replace(/\/$/, '') : absolute(path)),
      copyRelative: path !== '' && (() => copyText(path)),
      reveal: desktop && !remote && (() => { void home.reveal(absolute(directory ? path : parentPath(path))).catch(notify.fail) }),
    }
  }

  const keepsDeleted = desktop && !remote && !workspace.file && !workspace.sample
  function explorerMenu(event: ReactMouseEvent, entry: Entry | null) {
    const folder = entry ? (entry.directory ? entry.path : parentPath(entry.path)) : ''
    const inFolder = !entry || entry.directory
    // A single file on its own is the only one shown, so a copy beside it would never be seen.
    const canCopy = Boolean(entry) && !workspace.file
    const openAt = (zone: 'right' | 'bottom') => () => { uncover(); void openFileAt(entry!.path, focusedRef.current, zone) }
    const items = fileMenu({
      ...sharedActions(entry?.path ?? '', inFolder),
      ...(!inFolder && { open: () => { uncover(); void openFile(entry.path) }, ...(!isDatabase(entry.path) && { openSide: openAt('right'), openBelow: openAt('bottom') }) }),
      newFile: () => newFile(folder),
      newFolder: (desktop || remote) && !workspace.file && (() => newFolder(folder)),
      search: inFolder && (() => { uncover(); searchFor('', folder) }),
      // (The dev container's shell starts in the project's folder, wherever it is asked from.)
      terminal: inFolder && desktop && !containerOn && (() => { uncover(); if (remote) remoteSession(folder); else newSession(undefined, undefined, folder); showDrawer('terminal', true) }),
      deleted: !entry && keepsDeleted && (() => { uncover(); setFullView('deleted') }),
      ...(canCopy && { cut: () => setClip({ entry: entry!, cut: true }), copy: () => setClip({ entry: entry!, cut: false }), duplicate: () => copyInto(entry!, parentPath(entry!.path)) }),
      ...(entry && { rename: () => renameEntry(entry), trash: () => deleteEntry(entry) }),
      paste: !workspace.file && (() => paste(folder)),
      refresh: !entry && (() => { void refreshExplorer() }),
    }, { canPaste: Boolean(clip), permanent: remote, root: !entry })
    setMenu({ x: event.clientX, y: event.clientY, items, width: 250, from: entry ? event.currentTarget as HTMLElement : undefined })
  }

  function explorerKey(event: ReactKeyboardEvent, entry: Entry) {
    const key = event.key.toLowerCase()
    if (event.key === 'F2') { event.preventDefault(); renameEntry(entry) }
    else if (event.key === 'Delete' || (event.key === 'Backspace' && event.metaKey)) { event.preventDefault(); deleteEntry(entry) }
    else if (!workspace.file && (event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && ['x', 'c', 'v'].includes(key)) {
      event.preventDefault()
      if (key === 'v') paste(entry.directory ? entry.path : parentPath(entry.path))
      else setClip({ entry, cut: key === 'x' })
    }
  }

  /** The menu of an open file's tab. A comparison's tab only offers what fits a comparison. */
  function openTabMenu(event: ReactMouseEvent, tab: Tab) {
    const entry: Entry = { path: tab.path, name: fileName(tab.path), directory: false }
    const { history: past, changes, ...shared } = sharedActions(tab.path, false)
    const items = tabMenu({
      ...(!tab.output && shared), ...(!tab.diff && { history: past }), ...(!tab.diff && !tab.gone && { changes, duplicate: !workspace.file && (() => copyInto(entry, parentPath(tab.path))), rename: () => renameEntry(entry) }),
      close: () => closeTab(tab),
      closeOthers: () => closeTabsSafely(() => tabsRef.current.filter(item => item.id !== tab.id), 'Close other tabs?'),
      closeSaved: closeSavedTabs,
      openSide: () => splitRight(tab), openBelow: () => splitRight(tab, 'bottom'),
      ...(!tab.output && { show: () => showInSidebar(tab.path) }),
    }, tab.id === selected)
    setMenu({ x: event.clientX, y: event.clientY, items, width: 250, from: event.currentTarget as HTMLElement })
  }
  function showInSidebar(path: string) {
    showSide('explorer')
    expandParents(path)
    // The folders above it may still have to be read.
    let tries = 0
    const reveal = () => {
      const row = [...document.querySelectorAll<HTMLElement>('.slot-side .tree-row')].find(item => item.title === path)
      if (row) row.scrollIntoView({ block: 'nearest' }); else if (++tries < 20) setTimeout(reveal, 100)
    }
    setTimeout(reveal)
  }

  const previewChange = (change: Change, staged: boolean) => { void api.diff(workspace.root, change, staged).then(diff => setGitPreview({ path: change.path, diff, staged })).catch(notify.fail) }
  function gitRowMenu(event: ReactMouseEvent, change: Change, staged: boolean, openChanges: () => void) {
    const untracked = change.worktree === '?'
    const gone = (staged && change.worktree.trim() ? change.worktree : staged ? change.index : change.worktree) === 'D'
    const items = changeMenu({
      ...sharedActions(change.path, false), changes: openChanges,
      open: !gone && (() => { uncover(); void openFile(change.path) }),
      stage: () => { void updateStage(change, staged) },
      ignore: untracked && (() => { void ignorePath(change.path) }),
      discard: !staged && (() => discard(change)),
    }, { staged, untracked, busy: Boolean(job) || gitBusy })
    setMenu({ x: event.clientX, y: event.clientY, items, width: 250, from: event.currentTarget as HTMLElement })
  }
  async function ignorePath(path: string) {
    const file = '.gitignore', line = ignoreLine(path)
    try {
      if (tabsRef.current.some(tab => tab.path === file && !tab.diff && dirty(tab))) throw new Error('Save .gitignore first: it has unsaved changes.')
      const exists = (await fs.list('')).some(entry => entry.name === file)
      const text = exists ? await fs.read(file) : ''
      await ownChange(async () => {
        if (!exists) await fs.create(file)
        if (!text.split('\n').includes(line)) await fs.save(file, text + (text && !text.endsWith('\n') ? '\n' : '') + line + '\n', text)
        await refreshOpenTabs(false, undefined, true)
      })
      if (!exists) void refreshFiles()
      await refreshGit()
    } catch (error) { notify.fail(error) }
  }

  /** Text without a menu of its own: output, previews, notebook cells. */
  function readingMenu(event: ReactMouseEvent) {
    if (event.defaultPrevented || !(event.target instanceof Element)) return
    const at = { x: event.clientX, y: event.clientY }
    const menu = textMenu(event.target, at, notify.fail, output.length || sampleRun ? () => { setOutput([]); setSampleRun(false) } : undefined)
    if (!menu) return
    event.preventDefault()
    setMenu({ ...at, ...menu, width: 200 })
  }

  function terminalMenu(event: ReactMouseEvent, session: TerminalSession, term: Xterm) {
    const text = term.getSelection()
    const keys = (key: string) => mod === '⌘' ? mod + '+' + key : mod + '+Shift+' + key
    const items = grouped([
      text !== '' && { label: 'Copy', icon: Copy, shortcut: keys('C'), action: () => { void clipboard.write(text).catch(notify.fail); term.focus() } },
      !session.exited && { label: 'Paste', icon: ClipboardPaste, shortcut: keys('V'), action: () => { void clipboard.read().then(pasted => { if (pasted) term.paste(pasted); term.focus() }).catch(notify.fail) } },
      { label: 'Select all', icon: TextSelect, action: () => { term.selectAll(); term.focus() } },
    ], [
      text.trim() !== '' && { label: 'Ask the assistant about this', icon: MessageSquareText, action: () => { setChatQuote(text); setRightOpen(true); if (focusMode) setFocusMode(false); if (maximized) setMaximized(null) } },
    ], [
      { label: 'Clear', icon: Eraser, action: () => { term.clear(); term.focus() } },
      { label: 'New terminal', icon: Plus, shortcut: mod + '+Shift+`', action: () => { if (remote) remoteSession(); else newSession() } },
      { label: 'Close this terminal', icon: X, action: () => { void endSession(session.id) } },
    ])
    setMenu({ x: event.clientX, y: event.clientY, items, width: 270, onLeave: () => term.focus() })
  }

  function toggleFolder(path: string) {
    if (!directories[path]) void directory(path)
    setExpanded(previous => {
      const next = new Set(previous)
      if (next.has(path)) next.delete(path)
      else next.add(path)
      return next
    })
  }

  /** Asks Rust whether a file may hold secrets; if so (or if it can't tell), the file's tabs are marked
   *  for good. Returns the answer, counting a failed check as sensitive. */
  async function markIfSensitive(path: string) {
    let sensitive: boolean
    try { sensitive = agent ? (await agent.check(path)).sensitive : sensitiveHint(path) } catch { sensitive = true }
    if (sensitive) commitTabs(previous => previous.map(tab => tab.path === path && !tab.diff && !tab.everSensitive ? nextTab(tab, { everSensitive: true }) : tab))
    return sensitive
  }

  // AI inline suggestions: whether a key is saved is checked once (keyCache forgets the answer when that
  // provider's key is saved or removed), and a missing key is said once. The key itself stays in Rust.
  const suggestWarned = useRef(false)
  const suggestKeys = useRef<ReturnType<typeof keyCache> | null>(null)
  useEffect(() => {
    const cache = keyCache(() => { suggestWarned.current = false })
    suggestKeys.current = cache
    return () => { cache.stop(); if (suggestKeys.current === cache) suggestKeys.current = null }
  }, [])
  const suggestChecks = useRef(new Map<string, number>())
  async function suggestInline(prefix: string, suffix: string, signal: AbortSignal) {
    // Never for a file that may hold secrets, or that ever did in this tab, or that can't be checked.
    if (!active || active.everSensitive !== false) return ''
    const checked = suggestChecks.current.get(active.id)
    if (checked === undefined || Date.now() - checked > 30000) {
      const sensitive = await markIfSensitive(active.path)
      suggestChecks.current.set(active.id, Date.now())
      if (sensitive || signal.aborted) return ''
    }
    const provider = settings.aiCompleteProvider
    let hasKey = false
    if (provider !== 'ollama') {
      const read = await suggestKeys.current?.get(provider)
      // Undefined: the key changed during the check, so its answer isn't used; the next pause asks again.
      if (read === undefined || signal.aborted) return ''
      hasKey = read
    }
    if (provider !== 'ollama' && !hasKey) {
      if (!suggestWarned.current) { suggestWarned.current = true; notify('Inline suggestions need ' + (provider === 'anthropic' ? 'an Anthropic API key' : 'a ' + compatible[provider].keyName) + ' in Settings → AI.') }
      return ''
    }
    try {
      return await suggestCode({
        settings: { provider, model: settings.aiCompleteModel, ollamaUrl: settings.ollamaUrl },
        hasKey, path: active.path, language: mode ?? 'text', prefix, suffix, signal,
      })
    } catch (error) {
      if (!signal.aborted && !suggestWarned.current) { suggestWarned.current = true; notify('Inline suggestions: ' + explain(error)) }
      return ''
    }
  }

  /** Formats the active file with the project's formatter (ruff/black, google-java-format, prettier…). */
  async function formatDocument(quiet = false) {
    const handle = editor.current
    // Read now rather than from the last render: a save of several files can reach this after a tab switch.
    const active = tabsRef.current.find(tab => tab.id === latest.current.selected)
    if (!active || active.diff || !handle || !desktop || remote) { if (!quiet) notify(remote ? 'Formatting works for local projects for now.' : 'Open a file to format it.'); return false }
    // The editor may still be showing the tab before.
    if (handle.file !== active.path) return false
    const path = active.path, before = handle.text()
    try {
      const result = await editorSupport.format(workspace.root, path, before, {
        javaStyle: settings.javaFormatStyle, pythonLineLength: settings.pythonLineLength, pythonIndent: settings.pythonIndent, pythonQuotes: settings.pythonQuotes,
        webIndent: settings.webIndent, webTabs: settings.webTabs, webSemicolons: settings.webSemicolons, webQuotes: settings.webQuotes, webPrintWidth: settings.webPrintWidth,
        webTrailingCommas: settings.webTrailingCommas, cStyle: settings.cStyle, cIndent: settings.cIndent, rustIndent: settings.rustIndent,
      })
      // The text (or the file shown) may have changed while the formatter ran: typing, an edit by the
      // assistant, another tab. The result is for the old text, so nothing is overwritten with it.
      if (editor.current !== handle || handle.text() !== before) return false
      if (result.text === null && !result.tool && handle.command('format')) return true
      if (result.text === null) { if (!quiet) notify(result.hint ?? (result.tool ? result.tool + " couldn't format this file. Check it for syntax errors." : 'No formatter for this file.')); return false }
      // A formatter that ends well but prints nothing would empty the file, so this is said on saving too.
      if (!result.text.trim() && before.trim()) {
        notify((result.tool ?? 'The formatter') + ' returned nothing for ' + fileName(path) + ', so its text was left as it is.', { about: 'format:' + active.id })
        return false
      }
      notices.settle('format:' + active.id)
      handle.replaceAll(result.text)
      return true
    } catch (error) { if (!quiet) notify.fail(error); return false }
  }

  // Blame for the active file (who last changed each line), refreshed after edits settle and after Git changes.
  const blameText = active && !active.diff ? active.contents : ''
  useEffect(() => {
    if (!active || active.diff || active.binary || remote || !desktop || (!settings.inlineBlame && !blameColumn) || !status.branch) { setBlame(null); return }
    const path = active.path, contents = active.contents
    let current = true
    const timer = setTimeout(() => { void history.blame(workspace.root, path, contents).then(lines => { if (current) setBlame({ path, lines }) }).catch(() => {}) }, 700)
    return () => { current = false; clearTimeout(timer) }
  }, [active?.path, blameText, status, settings.inlineBlame, blameColumn])

  function openHistory(path: string, tab: 'local' | 'commits' = 'local') {
    setHistoryPick(null)
    setHistoryFor({ path, tab })
    setFullView('history')
    void Promise.all([history.list(workspace.root, path).catch(() => []), history.fileLog(workspace.root, path).catch(() => [] as FileCommit[])])
      .then(([local, commits]) => setHistoryItems({ local, commits }))
  }
  async function restoreVersion(path: string, text: string) {
    setFullView(null)
    const id = generation.current
    const fileTabNow = () => tabsRef.current.find(tab => tab.id === path && !tab.diff && !tab.binary)
    const opened = !fileTabNow()
    await openFile(path)
    if (generation.current !== id || !fileTabNow()) return // openFile has said why
    // The new tab's editor, so that the version can be undone there. It isn't there when only a preview is.
    const shown = () => Object.values(handles.current).some(handle => handle?.file === path)
    for (let wait = 0; opened && !isNotebookPath(path) && !shown() && wait < 40; wait++) await new Promise(resolve => setTimeout(resolve, 25))
    // After any waiting edit, so nothing typed a moment ago is overwritten.
    const flush = flushPendingFor([path])
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    const current = fileTabNow()
    if (generation.current !== id || !current) return
    // A notebook view has no text editor to undo in: the version goes through the tab store.
    if (isNotebookPath(path)) edited(current, text, current.contents)
    else putInTab(current, normalize(text))
    notify.done(isNotebookPath(path) ? 'Restored the earlier version in the notebook. Save to keep it.' : 'Restored the earlier version in the editor. Save to keep it, or undo to go back.')
  }

  /** A deleted file is back: shown in the tree and opened. */
  async function restoredFile(path: string, from: string) {
    uncover()
    const folders: string[] = []
    for (let parent = parentPath(path); parent; parent = parentPath(parent)) folders.push(parent)
    setExpanded(previous => new Set([...previous, ...folders]))
    void refreshFiles(new Set([...latest.current.expanded, ...folders]))
    void refreshGit()
    reloadFromDisk()
    await openFile(path)
    notify.done(path === from ? fileName(path) + ' is back in ' + (parentPath(path) || workspace.name) + '.' : fileName(from) + ' was restored as ' + path + '.')
  }

  function searchFor(query: string, folder = '') {
    showSide('search')
    setSearchSeed(previous => ({ query, folder, key: (previous?.key ?? 0) + 1 }))
  }

  /** F12 / Ctrl+click: jump to where the word under the caret is defined, in this file or elsewhere in the project. */
  async function goToDefinition() {
    if (editor.current?.command('definition')) return
    const word = editor.current?.word()
    if (!word || !active || active.diff || !/^[A-Za-z_$][\w$]*$/.test(word.text)) return
    const name = word.text
    const local = symbols.find(symbol => symbol.name === name && symbol.line !== word.line)
    if (local) { editor.current?.jump(local.line); return }
    const pattern = '(\\b(def|class|function|fn|func|struct|enum|interface|trait|record|type|object|module)\\s+' + name + '\\b)|(\\b(const|let|var|val)\\s+' + name + '\\s*[=:])|(^\\s*' + name + '\\s*=[^=])|((public|private|protected|static)[\\w<>\\[\\],.? ]*\\s' + name + '\\s*\\()'
    try {
      const result = await fs.search(pattern, { regex: true, caseSensitive: true, wholeWord: false })
      const matches = result.matches.filter(match => !(match.path === active.path && match.line === word.line))
      const best = matches.find(match => match.path === active.path) ?? matches.find(match => /\b(def|class|function|fn|func|struct|interface|record)\b/.test(match.preview)) ?? matches[0]
      if (best) jumpTo({ path: best.path, line: best.line, column: best.column })
      else notify('No definition found for ' + name + '.')
    } catch (error) { notify.fail(error) }
  }

  const mainMenuItems = useRef<MenuEntry[] | null>(null)
  /** The menu behind the Still logo, like the main menu in JetBrains IDEs. */
  async function openMainMenu(anchor: HTMLElement) {
    if (menu && menu.items === mainMenuItems.current) { setMenu(null); return }
    const box = anchor.getBoundingClientRect()
    const recent = desktop ? await home.state().then(state => state.projects.filter(project => !project.missing && project.lastOpened && project.path !== workspace.root)
      .sort((a, b) => (b.lastOpened ?? 0) - (a.lastOpened ?? 0)).slice(0, 8)).catch(() => []) : []
    const handle = editor.current
    const editing = Boolean(active && !active.diff)
    const item = (label: string, action: () => void, shortcut?: string, extra: Partial<MenuItem> = {}): MenuItem => ({ label, action, shortcut, ...extra })
    const items: MenuEntry[] = [
      { label: 'File', items: [
        item('New file…', () => newFile()),
        ...(desktop || remote ? [item('New folder…', () => newFolder())] : []),
        'separator',
        item('Open file…', () => openPalette(''), mod + '+P'),
        item('Open folder…', chooseFolder, mod + '+O'),
        item('Open file…', chooseFile, mod + '+Shift+O'),
        { label: 'Open recent', disabled: !recent.length, items: recent.length ? recent.map(project => item(project.name, () => leave(() => { void home.open(project.path).then(onSwitch).catch(notify.fail) }, 'Switch project?'))) : [item('Nothing yet', () => {}, undefined, { disabled: true })] },
        'separator',
        item('Save', () => { void saveNow(active) }, mod + '+S', { disabled: !active || !(dirty(active) || active.compare) }),
        item('Save all', () => { void saveAllCommand() }, mod + '+Shift+S', { disabled: !tabs.some(dirty) }),
        'separator',
        item('Local history of this file…', () => { if (active) openHistory(active.path, 'local') }, undefined, { disabled: !active || Boolean(active.diff) || remote }),
        'separator',
        item('Close tab', () => { if (active) closeTab(active) }, mod + '+W', { disabled: !active }),
        item('Close saved tabs', closeSavedTabs, undefined, { disabled: !tabs.length }),
        item('Close project', goHome, mod + '+Shift+H'),
      ] },
      { label: 'Edit', items: [
        item('Undo', () => { handle?.command('undo') }, mod + '+Z', { disabled: !editing }),
        item('Redo', () => { handle?.command('redo') }, mod + '+Shift+Z', { disabled: !editing }),
        'separator',
        item('Cut', () => { handle?.command('cut') }, mod + '+X', { disabled: !editing }),
        item('Copy', () => { handle?.command('copy') }, mod + '+C', { disabled: !active }),
        item('Paste', () => { void clipboard.read().then(text => { editor.current?.insert(text); editor.current?.focus() }).catch(notify.fail) }, mod + '+V', { disabled: !editing }),
        item('Select all', () => { handle?.command('selectAll') }, mod + '+A', { disabled: !active }),
        'separator',
        item('Find', () => handle?.find(), mod + '+F', { disabled: !active }),
        item('Replace', () => { handle?.command('replace') }, mod + (mod === '⌘' ? '+Alt+F' : '+H'), { disabled: !editing }),
        item('Find in files', () => showSide('search'), mod + '+Shift+F'),
        item('Select next match', () => { handle?.command('selectNext') }, mod + '+D', { disabled: !editing }),
        item('Rename in this file', () => { handle?.command('rename') }, 'F2', { disabled: !editing }),
        item('Toggle comment', () => { handle?.command('comment') }, mod + '+/', { disabled: !editing }),
        item('Format document', () => { void formatDocument() }, 'Shift+Alt+F', { disabled: !editing }),
      ] },
      { label: 'View', items: [
        item('Command palette', () => openPalette('>'), mod + '+Shift+K'),
        'separator',
        item('Sidebar', () => setSidebar(value => value ? null : lastSide), mod + '+B', { checked: Boolean(sidebar) }),
        ...sideItems.map(side => item(side.label, () => showSide(side.key), mod + '+' + side.keys, { checked: sidebar === side.key })),
        'separator',
        item('Right bar', () => setRightOpen(value => !value), undefined, { checked: showRight }),
        item('Assistant', toggleChat, mod + '+Shift+A', { checked: showChat }),
        item('Minimap', () => toggleMinimap(), mod + '+Shift+Y', { checked: mapWanted }),
        item('Terminal', () => drawerOpen ? setDrawerOpen(false) : showDrawer('terminal', true), mod + '+J', { checked: drawerOpen }),
        'separator',
        item('Split editor right', () => splitRight(), mod + '+\\', { disabled: !active }),
        item('Split editor down', () => splitRight(active, 'bottom'), undefined, { disabled: !active }),
        item('Close this pane', () => closePane(focusedRef.current), undefined, { disabled: panes.length < 2 }),
        item('Focus mode', toggleFocus, mod + '+.'),
        item('Overview', openOverview, mod + '+Alt+O'),
        ...(tabs.length && maximized !== 'editor' ? [item('Fullscreen editor', () => toggleMaximize('editor'), mod + '+Shift+M')] : []),
        'separator',
        item('Zoom in', () => zoomTo(settings.editorFontSize + 1), mod + '+='),
        item('Zoom out', () => zoomTo(settings.editorFontSize - 1), mod + '+-'),
        item('Reset zoom', () => zoomTo(14), mod + '+0'),
        item('Wrap long lines', () => update({ wordWrap: !settings.wordWrap }), undefined, { checked: settings.wordWrap }),
        item(theme.kind === 'dark' ? 'Light theme' : 'Dark theme', onToggleTheme),
      ] },
      { label: 'Go', items: [
        item('Go to file…', () => openPalette(''), mod + '+P'),
        item('Go to line…', () => { handle?.command('gotoLine') }, mod + '+Alt+G', { disabled: !active }),
        item('Go to definition', () => { void goToDefinition() }, 'F12', { disabled: !editing }),
        'separator',
        item('Next tab', () => cycleTab(1), mod + '+Tab', { disabled: tabs.length < 2 }),
        item('Previous tab', () => cycleTab(-1), mod + '+Shift+Tab', { disabled: tabs.length < 2 }),
        item('Problems', () => showDrawer('problems'), undefined),
      ] },
      { label: 'Run', items: [
        item(active ? 'Run ' + fileName(active.path) : 'Run', () => { void run() }, mod + '+Enter', { disabled: !runnable || Boolean(job) }),
        item('Run configuration…', askArguments, undefined, { disabled: !runnable || Boolean(job) }),
        'separator',
        item('Run all tests', () => { void runTests(null) }, undefined, { disabled: Boolean(testsWhy) || Boolean(job) }),
        item('Run tests in this file', () => runTestsFrom('file'), undefined, { disabled: Boolean(testsWhy) || Boolean(job) || !active }),
        item('Show test results', () => showDrawer('tests')),
        'separator',
        item('Debug', () => { void startDebug() }, 'F5', { disabled: Boolean(debugWhy) || !active || Boolean(job) }),
        item('Toggle breakpoint', () => { if (active) { const list = breakpoints[active.path] ?? []; changeBreakpoints(active.path, list.includes(cursor.line) ? list.filter(line => line !== cursor.line) : [...list, cursor.line]) } }, 'F9', { disabled: !active || Boolean(active.diff) }),
        ...(!remote ? [item(mode === 'Java' ? 'Compile' : 'Check', () => { void run(true) }, mod + '+Shift+Enter', { disabled: !runnable || Boolean(job) })] : []),
        item('Stop', () => { if (job) void invoke('stop_job', { id: job.id }).catch(notify.fail) }, undefined, { disabled: !job }),
        'separator',
        item('Show output', () => showDrawer('output')),
        item('New terminal', () => { setDrawer('terminal'); setDrawerOpen(true); if (desktop) { remote ? remoteSession() : newSession() } }, mod + '+Shift+`'),
      ] },
      ...(!remote ? [{ label: 'Git', items: [
        item('Show changes', () => showSide('git'), mod + '+Shift+G'),
        item('History of this file…', () => { if (active) openHistory(active.path, 'commits') }, undefined, { disabled: !active || Boolean(active.diff) }),
        item('Blame for every line', () => setBlameColumn(value => !value), undefined, { checked: blameColumn, disabled: !active }),
        item('Commit…', () => { showSide('git'); if (commit.trim()) gitAction('commit') }),
        item('Pull', () => gitAction('pull')),
        item('Push', () => gitAction('push')),
        item('Fetch', () => gitAction('fetch')),
        'separator',
        item('Stash changes…', () => { void stashChanges() }, undefined, { disabled: !status.changes.length }),
        item('Bring back the latest stash', () => { void runStash('pop') }),
        item('Stashes…', () => { void showStashes() }),
        item('Pull requests…', () => setFullView('pulls')),
      ] } as MenuEntry] : []),
      { label: 'Tools', items: [
        item('Create image of code', captureCode, undefined, { disabled: !active || Boolean(active.diff) }),
        item('Ask the assistant', () => { if (!chatOpen) toggleChat() }, mod + '+Shift+A'),
        item('Journal', () => setJournalOpen(true)),
        item('Servers (SSH)…', () => showSide('remote')),
      ] },
      { label: 'Help', items: [
        item('Keyboard shortcuts', () => onSettings('shortcuts')),
        item('Check for updates…', () => onSettings('about')),
        item('About Still', () => onSettings('about')),
      ] },
      'separator',
      item('Settings…', () => onSettings(), mod + '+,'),
      item('Home', goHome, mod + '+Shift+H'),
      ...(desktop ? ['separator' as const, item('Quit', () => { void getCurrentWindow().close().catch(notify.fail) })] : []),
    ]
    mainMenuItems.current = items
    setMenu({ x: box.left, y: box.bottom + 6, items })
  }

  // ---- Git: stashes, and staging or reverting one change from the gutter ----
  async function runStash(action: 'push' | 'pop' | 'apply' | 'drop', index?: number, message?: string, detail?: string) {
    if ((action === 'pop' || action === 'apply') && !tabsSaved('bringing back a stash')) return
    await ownChange(async () => {
      try {
        await api.stash(workspace.root, action, index, message)
        notify.done(action === 'push' ? 'Changes stashed.' : action === 'drop' ? 'Stash dropped.' : 'Stash brought back.', { detail })
      } catch (error) { notify.fail(error) }
      // After a failure too: a stash that conflicts has changed files.
      await refreshGit()
      void refreshFiles()
      await refreshOpenTabs(false, undefined, true)
    })
  }
  /** Before Git replaces files in the project: false, after saying so, if an open file has unsaved changes. */
  function tabsSaved(before: string) {
    const flush = flushPendingFor(null)
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return false }
    if (!tabsRef.current.some(tab => dirty(tab) && !onlyGone(tab))) return true
    notify('Save or close modified files before ' + before + '.')
    return false
  }
  /** Switches to a pull request's branch. If that has commits of its own and the pull request has new
   *  ones too, asks which to show (`keep`); neither is lost. */
  async function checkoutPr(number: number, keep?: 'mine' | 'latest') {
    if (activeJob.current || gitBusy) { notify('Wait for the current operation to finish.'); return }
    if (!tabsSaved('switching branches')) return
    setGitBusy(true)
    try {
      await ownChange(async () => {
        const done = await api.checkoutPr(workspace.root, number, keep)
        const extra = done.own === 1 ? '1 commit that isn\u2019t' : done.own + ' commits that aren\u2019t'
        if (!done.switched) {
          setDialog({
            title: 'Update ' + done.branch + '?',
            description: 'Pull request #' + number + ' has changed, and your branch ' + done.branch + ' has ' + extra + ' in it: made here, or replaced by the author. Updating keeps ' + (done.own === 1 ? 'it' : 'them') + ' in a separate branch, so nothing is lost.',
            label: 'Update', action: () => { void checkoutPr(number, 'latest') },
            secondary: { label: 'Switch without updating', action: () => { void checkoutPr(number, 'mine') } },
          })
          return
        }
        notify.done('Switched to ' + done.branch + ' (pull request #' + number + ').'
          + (done.kept ? ' The ' + extra + ' in it ' + (done.own === 1 ? 'is' : 'are') + ' now in the branch ' + done.kept + '.' : done.own ? ' It has ' + extra + ' in the pull request.' : '')
          + (done.problem ? ' A Git hook reported a problem: ' + done.problem : ''))
      }).catch(notify.fail)
      // After a failure too: Git may have switched before it failed.
      await ownChange(async () => { await refreshGit(); void refreshLog(); void refreshFiles(); await refreshOpenTabs(false, undefined, true) })
    } finally { setGitBusy(false) }
  }
  // Files changed on disk under the open tabs (another program, a script, Git).
  const looking = useRef(false)
  function reloadFromDisk(quick = false) {
    if (quick && looking.current) return
    if (quick) looking.current = true
    void refreshOpenTabs(quick).finally(() => { if (quick) looking.current = false })
  }
  const reloadRef = useRef(reloadFromDisk)
  reloadRef.current = reloadFromDisk
  useEffect(() => {
    // Coming back to Still after editing elsewhere picks up the changes: the files open in tabs, and
    // files and folders added or removed in File Explorer or another program. For a remote project
    // that's one quick look at the open files, and not on every switch between windows.
    if (remote) {
      let last = 0
      const onFocus = () => { if (Date.now() - last > 10_000) { last = Date.now(); reloadRef.current(true) } }
      window.addEventListener('focus', onFocus)
      return () => window.removeEventListener('focus', onFocus)
    }
    const onFocus = () => { reloadRef.current(); treeRef.current() }
    window.addEventListener('focus', onFocus)
    // While Still is in front, the tree and the open files are also checked every few seconds (a
    // command in the terminal, a sync program).
    const timer = setInterval(() => { if (document.visibilityState === 'visible' && document.hasFocus()) { treeRef.current(); reloadRef.current(true) } }, 3000)
    return () => { window.removeEventListener('focus', onFocus); clearInterval(timer) }
  }, [])
  const treeRef = useRef(() => {})
  treeRef.current = () => {
    const id = generation.current
    for (const path of ['', ...latest.current.expanded]) void directory(path, id, true)
  }
  /** The files whose unsaved text a stash takes along. An ignored one is saved, but stays where it is. */
  async function unsavedForStash() {
    // Text still on its way from a pane counts too. (If one can't hand it over, saving says so.)
    flushPendingFor(null)
    const paths = tabsRef.current.filter(tab => dirty(tab) && !tab.diff && !tab.binary && !onlyGone(tab)).map(tab => tab.path)
    if (!paths.length) return []
    const ignored = await api.gitIgnored(workspace.root, paths).catch(() => [] as string[])
    return paths.filter(path => !ignored.includes(path))
  }
  async function stashChanges() {
    const id = generation.current
    const unsaved = await unsavedForStash()
    if (generation.current !== id) return
    const one = unsaved.length === 1
    const named = unsaved.length > 2 ? unsaved.length + ' files' : unsaved.map(fileName).join(' and ')
    setDialog({ title: 'Stash changes', description: 'Puts your uncommitted changes (new files too) aside and leaves the working tree clean. Bring them back from Git → Stashes.', input: '', placeholder: 'Half-done login form', inputLabel: 'Note (optional)', optional: true, label: 'Stash',
      note: unsaved.length ? (one ? '1 file has unsaved text. Still saves it first' : unsaved.length + ' files have unsaved text. Still saves them first') + ', so that text goes into the stash too.' : undefined,
      list: unsaved.length ? unsaved : undefined,
      action: value => { void (async () => { if (await saveAllOrStop()) await runStash('push', undefined, value, unsaved.length ? 'The unsaved text in ' + named + ' is in the stash too.' : undefined) })() } })
  }
  function dropStash(entry: { index: number; message: string }, count: number) {
    setDialog({ title: 'Drop this stash?', description: 'The changes in “' + (entry.message || 'stash@{' + entry.index + '}') + '” are deleted. This can’t be undone.', label: 'Drop', danger: true,
      action: () => { void (async () => {
        try {
          // Stashes are numbered from the newest, so one made or dropped elsewhere since then moves the others.
          const now = await api.stash(workspace.root, 'list')
          if (now.length !== count || now[entry.index]?.message !== entry.message) { notify('The stashes have changed since you opened the list, so nothing was dropped. Open it again.'); return }
        } catch (error) { notify.fail(error); return }
        await runStash('drop', entry.index)
      })() } })
  }
  async function showStashes() {
    try {
      const list = await api.stash(workspace.root, 'list')
      if (!list.length) { notify('No stashes.'); return }
      setMenu({ x: Math.round(frame.width / 2) - 160, y: 120, items: list.slice(0, 12).map(entry => ({ label: (entry.message || 'stash@{' + entry.index + '}') + ' · ' + entry.when, items: [
        { label: 'Apply and remove', action: () => { void runStash('pop', entry.index) } },
        { label: 'Apply and keep', action: () => { void runStash('apply', entry.index) } },
        { label: 'Drop', danger: true, action: () => dropStash(entry, list.length) },
      ] })) })
    } catch (error) { notify.fail(error) }
  }
  function changeMarkerMenu(tab: Tab, pane: string, line: number, event: MouseEvent) {
    const base = heads[tab.path]
    if (base === undefined || base === null) return
    const a = Text.of(base.split('\n')), b = Text.of(tab.contents.split('\n'))
    const lines = (doc: Text, from: number, to: number) => {
      if (to <= from) return { start: doc.lineAt(Math.min(from, doc.length)).number, text: [] as string[] }
      const first = doc.lineAt(from).number, last = doc.lineAt(Math.min(to - 1, doc.length)).number
      return { start: first, text: Array.from({ length: last - first + 1 }, (_, index) => doc.line(first + index).text) }
    }
    const chunk = Chunk.build(a, b).find(item => {
      const range = lines(b, item.fromB, item.toB)
      return range.text.length ? line >= range.start && line < range.start + range.text.length : line === range.start || line === range.start - 1
    })
    if (!chunk) return
    const old = lines(a, chunk.fromA, chunk.toA), now = lines(b, chunk.fromB, chunk.toB)
    const header = `@@ -${old.text.length ? old.start : old.start - 1},${old.text.length} +${now.text.length ? now.start : now.start - 1},${now.text.length} @@`
    const patch = `diff --git a/${tab.path} b/${tab.path}\n--- a/${tab.path}\n+++ b/${tab.path}\n${header}\n${old.text.map(text => '-' + text + '\n').join('')}${now.text.map(text => '+' + text + '\n').join('')}`
    const what = !old.text.length ? 'added lines' : !now.text.length ? 'removed lines' : 'change'
    setMenu({ x: event.clientX + 6, y: event.clientY, items: [
      { label: 'Revert this ' + what, action: () => {
        const reverted = b.sliceString(0, chunk.fromB) + a.sliceString(chunk.fromA, Math.min(chunk.toA, a.length)) + b.sliceString(Math.min(chunk.toB, b.length))
        const handle = handles.current[pane]
        if (handle) handle.replaceAll(reverted); else edited(tab, reverted, b.toString())
      } },
      ...(!remote && desktop ? [{ label: 'Stage just this ' + what, action: () => { void (async () => {
        try { await store(tab); await api.applyPatch(workspace.root, patch, true); notify.done('Staged.'); await refreshGit() }
        catch (error) { notify.fail("Couldn't stage that change by itself: " + String(error)) }
      })() } }] : []),
      ...(old.text.length ? [{ label: 'Copy the previous version', action: () => copyText(old.text.join('\n')) }] : []),
    ] })
  }

  // ---- Shortcuts from the keymap (a preset and your own); checked before everything else ----
  const keyHandlers: Record<string, () => void> = {
    'palette.files': () => openPalette(''), 'palette.commands': () => openPalette('>'), 'palette.symbols': () => openPalette('#'),
    save: () => { void saveNow(active) }, close: () => { if (active) closeTab(active) },
    'next-tab': () => { const index = tabs.findIndex(tab => tab.id === selected); if (tabs.length) activate(tabs[(index + 1) % tabs.length].id) },
    'prev-tab': () => { const index = tabs.findIndex(tab => tab.id === selected); if (tabs.length) activate(tabs[(index - 1 + tabs.length) % tabs.length].id) },
    'move-tab-left': () => moveTab(-1), 'move-tab-right': () => moveTab(1),
    split: () => splitRight(), run: () => { void run() }, debug: () => { void startDebug() }, tests: () => { void runTests(null) },
    format: () => { void formatDocument() }, rename: () => { editor.current?.command('rename') }, definition: () => { void goToDefinition() },
    references: () => { editor.current?.command('references') }, quickfix: () => { void showQuickFixes() },
    refactor: () => { void showRefactors() }, 'extract-variable': () => { editor.current?.refactor('extract-variable') }, 'extract-method': () => { editor.current?.refactor('extract-method') }, 'inline-variable': () => { editor.current?.refactor('inline-variable') }, 'goto-line': () => { editor.current?.command('gotoLine') },
    comment: () => { editor.current?.command('comment') }, terminal: () => { if (drawerOpen) setDrawerOpen(false); else showDrawer('terminal', true) },
    'side.files': () => showSide('explorer', true), 'side.search': () => showSide('search', true), 'side.git': () => { if (!remote) showSide('git', true) },
    commit: () => { if (!remote) { showSide('git'); if (commit.trim()) gitAction('commit') } }, push: () => { if (!remote) gitAction('push') }, pull: () => { if (!remote) gitAction('pull') },
    assistant: toggleChat, minimap: () => toggleMinimap(), focus: toggleFocus, overview: openOverview, home: goHome, settings: () => onSettings(),
  }
  const keyHandlersRef = useRef(keyHandlers)
  keyHandlersRef.current = keyHandlers
  const keyBindingKey = settings.keymap + JSON.stringify(settings.keybindings)
  useEffect(() => {
    const byCombo = new Map(Object.entries(bindings(settings.keymap, settings.keybindings)).map(([action, combo]) => [combo, action]))
    if (!byCombo.size) return
    const handle = (event: KeyboardEvent) => {
      if (event.repeat || overlayOpen('.modal-backdrop, .settings-backdrop, .palette') || (event.target as Element | null)?.closest?.('.key-recorder, .nb')) return
      const combo = comboOf(event)
      const action = combo ? byCombo.get(combo) : undefined
      if (!action || !keyHandlersRef.current[action]) return
      event.preventDefault(); event.stopPropagation()
      keyHandlersRef.current[action]()
    }
    window.addEventListener('keydown', handle, true)
    return () => window.removeEventListener('keydown', handle, true)
  }, [keyBindingKey])

  /** Alt+Enter: the language server's fixes for this line, in a menu at the caret. */
  async function showQuickFixes(at?: { x: number; y: number }) {
    const handle = editor.current
    if (!handle) return
    const point = at ?? handle.caretPoint() ?? { x: 400, y: 300 }
    let fixes: Awaited<ReturnType<EditorHandle['quickFixes']>> = null
    try { fixes = await handle.quickFixes() } catch (error) { notify.fail(error); return }
    if (fixes === null) { notify(active && lspLanguage(active.path) ? 'Quick fixes come from a language server. Install one (Settings → Editor) to get them.' : 'No quick fixes for this kind of file.'); return }
    if (!fixes.length) { notify('No quick fixes here.'); return }
    setMenu({ x: point.x, y: point.y, items: fixes.slice(0, 14).map(fix => ({ label: fix.title, action: () => { void fix.run().catch(notify.fail) } })) })
  }
  /** Ctrl+Shift+R: extract variable or function, and the language server's refactorings. */
  async function showRefactors(at?: { x: number; y: number }) {
    const handle = editor.current
    if (!handle || !active || active.diff) return
    const point = at ?? handle.caretPoint() ?? { x: 400, y: 300 }
    let items: Awaited<ReturnType<EditorHandle['refactors']>> = []
    try { items = await handle.refactors() } catch (error) { notify.fail(error); return }
    if (!items.length) { notify(handle.selection() ? 'No refactorings for this selection. Select a whole expression to extract a variable' + (mode === 'Python' ? ', or whole lines to extract a function.' : '.') : 'Select an expression or some lines first, then refactor.'); return }
    setMenu({ x: point.x, y: point.y, items: items.slice(0, 16).map(item => ({ label: item.title, action: () => { void Promise.resolve(item.run()).catch(notify.fail) } })) })
  }
  useEffect(() => { refactorHook.notify = message => notify(message) })
  const coveragePercents = useMemo(() => {
    const coverage = testReport?.coverage
    if (!coverage) return undefined
    const result: Record<string, number> = {}
    for (const [path, lines] of Object.entries(coverage)) { const total = lines.covered.length + lines.missed.length; if (total) result[path] = Math.round(lines.covered.length / total * 100) }
    return result
  }, [testReport])
  useEffect(() => {
    const open = (event: Event) => {
      const { x, y } = (event as CustomEvent<{ x: number; y: number }>).detail
      setMenu({ x, y, items: [{ label: 'Hide the sticky header', action: () => { update({ stickyScroll: false }); notify('Sticky header is off. Turn it back on in Settings → Editor, or with “Toggle sticky header”.') } }] })
    }
    window.addEventListener('still-sticky-menu', open)
    return () => window.removeEventListener('still-sticky-menu', open)
  })
  useEffect(() => {
    const open = () => { void showQuickFixes() }
    window.addEventListener('still-quick-fix', open)
    return () => window.removeEventListener('still-quick-fix', open)
  })

  function editorMenu(event: ReactMouseEvent) {
    if (!active) return
    const handle = editor.current
    const selectedText = handle?.selection() ?? ''
    const word = handle?.word()
    const readOnly = Boolean(active.diff)
    const hasServer = Boolean(handle?.command('server'))
    const items: MenuEntry[] = [
      { label: 'Cut', shortcut: mod + '+X', disabled: !selectedText || readOnly, action: () => { handle?.command('cut') } },
      { label: 'Copy', shortcut: mod + '+C', disabled: !selectedText, action: () => { handle?.command('copy') } },
      { label: 'Paste', shortcut: mod + '+V', disabled: readOnly, action: () => { void clipboard.read().then(text => { editor.current?.insert(text); editor.current?.focus() }).catch(notify.fail) } },
      { label: 'Select all', shortcut: mod + '+A', action: () => { handle?.command('selectAll') } },
      'separator',
      ...(!readOnly ? [
        { label: 'Go to definition', shortcut: 'F12', disabled: !word, action: () => { void goToDefinition() } },
        ...(hasServer ? [{ label: 'Find all references', shortcut: 'Shift+F12', disabled: !word, action: () => { handle?.command('references') } }, { label: 'Quick fix…', shortcut: 'Alt+Enter', action: () => { void showQuickFixes({ x: event.clientX, y: event.clientY }) } }] : []),
        { label: 'Refactor…', shortcut: mod + '+Shift+R', disabled: !selectedText && !hasServer, action: () => { void showRefactors({ x: event.clientX, y: event.clientY }) } },
        { label: hasServer ? (word ? 'Rename “' + word.text.slice(0, 24) + '”' : 'Rename symbol') : word ? 'Rename “' + word.text.slice(0, 24) + '” in this file' : 'Rename in this file', shortcut: 'F2', disabled: !word, action: () => { handle?.command('rename') } },
        { label: 'Select next match', shortcut: mod + '+D', disabled: !word && !selectedText, action: () => { handle?.command('selectNext') } },
      ] : []),
      { label: 'Find in file', shortcut: mod + '+F', action: () => handle?.find() },
      { label: (selectedText || word?.text) ? 'Find “' + (selectedText || word?.text || '').split('\n')[0].slice(0, 24) + '” in all files' : 'Find in all files', shortcut: mod + '+Shift+F', action: () => searchFor((selectedText || word?.text || '').split('\n')[0]) },
      'separator',
      ...(!readOnly ? [{ label: 'Toggle comment', shortcut: mod + '+/', action: () => { handle?.command('comment') } }, { label: 'Format document', shortcut: 'Shift+Alt+F', action: () => { void formatDocument() } }] : []),
      { label: 'Fold all', action: () => { handle?.command('foldAll') } },
      { label: 'Unfold all', action: () => { handle?.command('unfoldAll') } },
      'separator',
      ...(runnable ? [{ label: 'Run ' + fileName(active.path), shortcut: mod + '+Enter', action: () => { void run() } }] : []),
      { label: selectedText ? 'Create image of selection' : 'Create image of this file', icon: Camera, action: captureCode },
      { label: 'Ask the assistant about this', icon: Sparkles, action: () => { if (!chatOpen) toggleChat(); else setChatFocus(count => count + 1) } },
      'separator',
      ...(!remote && desktop ? [{ label: 'History of this file…', action: () => openHistory(active.path) }] : []),
      { label: 'Copy relative path', action: () => copyText(active.path) },
      { label: 'Show in files', action: () => { showSide('explorer'); expandParents(active.path) } },
      ...(desktop && !remote ? [{ label: 'Reveal in file manager', action: () => { void home.reveal(absolute(parentPath(active.path))).catch(notify.fail) } }] : []),
    ]
    setMenu({ x: event.clientX, y: event.clientY, items })
  }

  function showSide(side: Side, toggle = false) {
    setLastSide(side)
    // Nothing of the sidebar shows beside a maximized editor or terminal, so asking for it brings the window back.
    const hidden = Boolean(maximized) && maximized !== 'side'
    if (hidden) setMaximized(null)
    setSidebar(previous => toggle && previous === side && !hidden ? null : side)
    // Only "Search in this folder" keeps to one folder; asked for any other way, it is the whole project again.
    if (side === 'search') { setSearchFocus(value => value + 1); setSearchSeed(previous => previous?.folder ? { ...previous, folder: '' } : previous) }
  }

  function putSessions(next: TerminalSession[]) { sessionsRef.current = next; setSessions(next) }
  /** "Terminal 1", with the lowest number that is free. `bare`: the first one has no number ("build-server"). */
  function sessionName(base: string, bare = false) {
    for (let number = 1; ; number++) {
      const name = bare && number === 1 ? base : base + ' ' + number
      if (!sessionsRef.current.some(item => item.label === name)) return name
    }
  }
  /** The terminals in which something runs, or seems to (then without a name). */
  async function busyTerminals(patience?: number) {
    if (!desktop || !sessionsRef.current.some(item => !item.exited)) return []
    const asked = invoke<Record<string, { state: 'idle' | 'program' | 'unknown'; name?: string }>>('terminal_running').catch(() => null)
    const states = await (patience ? Promise.race([asked, new Promise<null>(resolve => setTimeout(resolve, patience, null))]) : asked)
    return sessionsRef.current.filter(item => !item.exited).flatMap(({ id, label }) => {
      const now = states?.[id]
      if (now?.state === 'program') return [{ id, label, name: now.name ?? '' }]
      return now?.state !== 'idle' && looksBusy(id) ? [{ id, label, name: '' }] : []
    })
  }
  /** Closes a terminal, asking first if something runs in it. */
  async function endSession(id: string) {
    const busy = sessionsRef.current.some(item => item.id === id && !item.exited) ? (await busyTerminals()).find(item => item.id === id) : undefined
    if (busy) setClosing({ id, name: busy.name })
    else closeSession(id)
  }
  // While the terminals show, their tabs name the program that runs in them.
  const watchPrograms = desktop && drawerOpen && drawer === 'terminal' && sessions.some(item => !item.exited)
  useEffect(() => {
    if (!watchPrograms) return
    let live = true
    const look = () => {
      if (document.hidden) return
      void invoke<Record<string, { state: string; name?: string }>>('terminal_running').then(states => {
        if (!live || !states) return
        const next = Object.fromEntries(Object.entries(states).flatMap(([id, item]) => item.state === 'program' && item.name ? [[id, item.name]] : []))
        setPrograms(previous => JSON.stringify(previous) === JSON.stringify(next) ? previous : next)
      }).catch(() => {})
    }
    const timer = setInterval(look, 2000)
    look()
    return () => { live = false; clearInterval(timer) }
  }, [watchPrograms])

  /** `folder`: where a shell on this computer starts, relative to the project. */
  function newSession(sshHost?: SshHost, remotePath?: string, folder = '') {
    const id = crypto.randomUUID()
    const inContainer = !sshHost && containerOn
    if (inContainer && container?.state !== 'running') { notify('Start the dev container first (Dev container in the status bar).'); }
    const label = sshHost ? sessionName(sshHost.name, true) : inContainer ? sessionName('Container', true) : sessionName('Terminal')
    const session: TerminalSession = sshHost ? { id, label, ssh: sshHost.id, remotePath } : inContainer ? { id, label, container: true } : { id, label, cwd: folder ? absolute(folder) : undefined }
    putSessions([...sessionsRef.current, session])
    setActiveSession(id)
    return session
  }

  function remoteSession(folder = '') {
    const hostId = workspace.remote!
    const id = crypto.randomUUID()
    const session: TerminalSession = { id, label: sessionName(workspace.hostName ?? 'ssh', true), ssh: hostId, remotePath: workspace.root + (folder ? '/' + folder : '') }
    putSessions([...sessionsRef.current, session])
    setActiveSession(id)
  }

  function showDrawer(which: Drawer, focus = false) {
    setDrawer(which)
    setDrawerOpen(true)
    if (which === 'terminal') {
      if (desktop && !sessionsRef.current.length) {
        if (remote) remoteSession()
        else newSession()
      }
      if (focus) requestAnimationFrame(() => terminal.current?.focus())
    }
  }

  function closeSession(id: string) {
    const previous = sessionsRef.current
    const index = previous.findIndex(item => item.id === id)
    const next = previous.filter(item => item.id !== id)
    putSessions(next)
    if (activeSession === id) setActiveSession(next[Math.min(index, next.length - 1)]?.id ?? '')
    if (!next.length) terminal.current = null
    // The tab that had the focus is gone: on to the next one, or the row of panels.
    requestAnimationFrame(() => {
      if (document.activeElement !== document.body) return
      document.querySelector<HTMLElement>(next.length ? '.session-tabs [aria-selected="true"]' : '.drawer-tabs [aria-selected="true"], .drawer-pick')?.focus()
    })
  }

  useEffect(() => { try { localStorage.setItem('still.breakpoints.' + workspace.root, JSON.stringify(breakpoints)) } catch { /* ignore */ } }, [breakpoints])
  useEffect(() => { try { localStorage.setItem('still.breakpointOptions.' + workspace.root, JSON.stringify(breakpointOptions)) } catch { /* ignore */ } }, [breakpointOptions])
  useEffect(() => { writeArgs(localStorage, runProject, runArgs) }, [runArgs, runProject])
  // Closing the project drops this process's launch tickets for it (zeroed in Rust).
  useEffect(() => () => { if (desktop) invoke('run_env_release', { root: workspace.root, hostId: workspace.remote ?? null }).catch(() => {}) }, [])
  const breakpointItems = (lines: Record<string, number[]> = breakpoints, options = breakpointOptions) =>
    Object.entries(lines).flatMap(([file, list]) => list.map(line => ({ file, line, ...options[file + ':' + line] })))
  function breakpointMenu(path: string, line: number, event: MouseEvent) {
    const key = path + ':' + line
    const current = breakpointOptions[key] ?? {}
    const has = (breakpoints[path] ?? []).includes(line)
    const setOption = (next: { condition?: string; log?: string } | null) => {
      const options = { ...breakpointOptions }
      if (next && (next.condition || next.log)) options[key] = next; else delete options[key]
      setBreakpointOptions(options)
      const lines = has ? breakpoints : { ...breakpoints, [path]: [...(breakpoints[path] ?? []), line].sort((a, b) => a - b) }
      if (!has) setBreakpoints(lines)
      if (debugRef.current?.state === 'paused') debugSend({ op: 'breakpoints', items: breakpointItems(lines, options) })
    }
    setMenu({ x: event.clientX, y: event.clientY, items: [
      ...(has ? [] : [{ label: 'Add breakpoint', action: () => changeBreakpoints(path, [...(breakpoints[path] ?? []), line].sort((a, b) => a - b)) }]),
      { label: current.condition ? 'Edit condition…' : 'Stop only when…', action: () => setDialog({
        title: 'Breakpoint condition', description: 'Stop on line ' + line + ' only when this expression is true.', input: current.condition ?? '', placeholder: 'count > 10', inputLabel: 'Condition', label: 'Set',
        action: value => setOption({ condition: value.trim() || undefined }),
      }) },
      { label: current.log ? 'Edit log message…' : 'Log a message instead…', action: () => setDialog({
        title: 'Logpoint', description: 'Print a message when line ' + line + ' runs, without stopping. Put expressions in braces.', input: current.log ?? '', placeholder: 'total is {total}', inputLabel: 'Message', label: 'Set',
        action: value => setOption({ log: value.trim() || undefined }),
      }) },
      ...(current.condition || current.log ? [{ label: 'Make it a plain breakpoint', action: () => setOption(null) }] : []),
      ...(has ? ['separator' as const, { label: 'Remove breakpoint', action: () => { setOption(null); changeBreakpoints(path, (breakpoints[path] ?? []).filter(item => item !== line)) } }] : []),
    ] })
  }
  useEffect(() => { try { localStorage.setItem('still.watches.' + workspace.root, JSON.stringify(watches)) } catch { /* ignore */ } }, [watches])
  useEffect(() => {
    if (!desktop) return
    let stop: UnlistenFn | null = null, cancelled = false
    void listen<{ id: string; event: string } & Partial<DebugStop> & { expression?: string; value?: string; ok?: boolean }>('debug-event', ({ payload }) => {
      const current = debugRef.current
      if (!current || payload.id !== current.id) return
      if (payload.event === 'started') putDebug({ ...current, state: 'running' })
      else if (payload.event === 'stopped') {
        const stopped = payload as unknown as DebugStop
        putDebug({ ...current, state: 'paused', stop: stopped })
        if (!stopped.frameFile.startsWith('/') && !/^[a-z]:/i.test(stopped.frameFile)) jumpTo({ path: stopped.frameFile, line: stopped.frameLine })
        setDrawer('debug'); setDrawerOpen(true)
        void getCurrentWindow().setFocus().catch(() => {})
      } else if (payload.event === 'eval') putDebug({ ...current, evals: [...current.evals, { expression: payload.expression ?? '', value: payload.value ?? '', ok: payload.ok !== false }] })
      else if (payload.event === 'ended') putDebug(null)
    }).then(unlisten => { if (cancelled) unlisten(); else stop = unlisten })
    return () => { cancelled = true; stop?.() }
  }, [])

 useEffect(() => {
    if (!desktop) return
    let stop: UnlistenFn | null = null, cancelled = false
    void listen<{ id: string; tool: string; results: TestResult[]; coverage?: TestReport['coverage'] }>('test-results', ({ payload }) => {
      setTestsRunning(false)
      setTestReport({ tool: payload.tool, results: payload.results, time: Date.now(), coverage: payload.coverage ?? null })
      setDrawer('tests'); setDrawerOpen(true)
    }).then(unlisten => { if (cancelled) unlisten(); else stop = unlisten })
    return () => { cancelled = true; stop?.() }
  }, [])
  // ---- Database tab: stays mounted once opened, so SQL and results survive switching tabs ----
  const [dbFocus, setDbFocus] = useState<{ path: string; nonce: number } | null>(null)
  const [dbVisited, setDbVisited] = useState(false)
  // Without the database panel no transaction can be open, so there's nothing to look up.
  const dbUsed = useRef(false)
  dbUsed.current = dbVisited
  // Closing the project undoes a database transaction that's still open, so its file isn't left locked.
  useEffect(() => () => { if (desktop) void invoke('db_undo_open').catch(() => {}) }, [])
  useEffect(() => { if (drawer === 'database') setDbVisited(true) }, [drawer])

  // ---- Dev container: run, test and open terminals inside the project's container ----
  const [container, setContainer] = useState<ContainerInfo | null>(null)
  const containerKey = 'still.container.use.' + workspace.root
  const [containerUse, setContainerUse] = useState(() => { try { return localStorage.getItem(containerKey) === '1' } catch { return false } })
  const containerOn = Boolean(containerUse && container?.config && !remote && desktop)
  const afterContainer = useRef<(() => void) | null>(null)
  const containerStarting = useRef(false)
  const refreshContainer = useCallback(async () => {
    if (!desktop || remote) { setContainer(null); return }
    try { setContainer(await containers.status(workspace.root)) } catch { setContainer(null) }
  }, [workspace.root, remote])
  // Look again when a .devcontainer folder appears or goes, and when the window comes back.
  const hasDevcontainer = Boolean(directories['']?.some(entry => entry.name === '.devcontainer' || entry.name === '.devcontainer.json'))
  useEffect(() => { void refreshContainer() }, [refreshContainer, hasDevcontainer])
  useEffect(() => {
    if (!desktop || remote) return
    const focus = () => { void refreshContainer() }
    window.addEventListener('focus', focus)
    return () => window.removeEventListener('focus', focus)
  }, [refreshContainer])
  useEffect(() => {
    if (!desktop || remote) return
    let stop: UnlistenFn | null = null, cancelled = false
    void listen('container-changed', () => { void refreshContainer() }).then(unlisten => { if (cancelled) unlisten(); else stop = unlisten })
    return () => { cancelled = true; stop?.() }
  }, [refreshContainer])
  // Once the container is up, do what was waiting for it (a run or tests).
  useEffect(() => {
    if (container?.state === 'running' && afterContainer.current && !job) { const next = afterContainer.current; afterContainer.current = null; setTimeout(next, 50) }
    if (!job && container && container.state !== 'running' && afterContainer.current && !containerStarting.current) afterContainer.current = null
  }, [container, job])
  // Mention the dev container once per project.
  useEffect(() => {
    if (!container?.config) return
    const seen = 'still.container.seen.' + workspace.root
    try { if (localStorage.getItem(seen)) return; localStorage.setItem(seen, '1') } catch { return }
    notify('This project has a dev container. Use “Dev container” in the status bar to run, test and open terminals inside it.')
  }, [container?.config])
  function chooseContainer(value: boolean) {
    setContainerUse(value)
    try { localStorage.setItem(containerKey, value ? '1' : '0') } catch { /* private window */ }
  }
  async function startContainer(rebuild: boolean) {
    if (!container?.config) return
    if (!container.docker) { notify(container.note ?? 'Docker is not available.'); afterContainer.current = null; return }
    if (!await allowed('start its dev container', 'Trust and start')) { afterContainer.current = null; return }
    containerStarting.current = true
    try { await launch('run', rebuild ? 'rebuild' : 'container', 'container_up', { rootPath: workspace.root, rebuild }) }
    finally { containerStarting.current = false }
    if (focusMode) setFocusOutput(true); else showDrawer('output')
  }
  function containerMenu(event: ReactMouseEvent) {
    if (!container) return
    const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
    const running = container.state === 'running'
    const items: MenuEntry[] = [
      containerOn
        ? { label: 'Run on this computer instead', action: () => chooseContainer(false) }
        : { label: 'Use the dev container', action: () => { chooseContainer(true); if (!running) void startContainer(false) } },
      'separator',
      ...(running ? [{ label: 'Stop the container', action: () => { void containers.stop(workspace.root).then(refreshContainer).catch(notify.fail) } }]
        : [{ label: container.state === 'stopped' ? 'Start the container' : 'Build and start the container', disabled: Boolean(job), action: () => { void startContainer(false) } }]),
      { label: 'Rebuild the container', disabled: Boolean(job), action: () => { void startContainer(true) } },
      { label: 'New terminal in the container', disabled: !running, action: async () => { if (!await allowed('open a terminal in its dev container')) return; setDrawer('terminal'); setDrawerOpen(true); const session = { id: crypto.randomUUID(), label: sessionName('Container', true), container: true }; putSessions([...sessionsRef.current, session]); setActiveSession(session.id) } },
      'separator',
      { label: 'Open ' + container.config, action: () => { void openFile(container.config) } },
    ]
    setMenu({ x: box.left, y: box.top, items })
  }

  // ---- Profiler: run a Python file under the sampler, then show the flame graph ----
  const [profile, setProfile] = useState<{ data: ProfileData | MemoryData; path: string } | null>(null)
  const [profiling, setProfiling] = useState(false)
  const [profileMemory, setProfileMemory] = useState(false)
  useEffect(() => {
    if (!desktop) return
    let stop: UnlistenFn | null = null, cancelled = false
    void listen<{ id: string; path: string; data: string }>('profile-result', ({ payload }) => {
      try { const data = JSON.parse(payload.data) as ProfileData | MemoryData; setProfile({ data, path: payload.path }); setProfileMemory(data.kind === 'memory') } catch (error) { notify.fail(error) }
      setProfiling(false)
      setDrawer('profile'); setDrawerOpen(true)
    }).then(unlisten => { if (cancelled) unlisten(); else stop = unlisten })
    return () => { cancelled = true; stop?.() }
  }, [])
  useEffect(() => { if (!job) setProfiling(false) }, [job])
  const profileWhy = !desktop ? 'Profiling runs in the Still desktop app.' : remote ? 'Profiling works for projects on this computer for now.' : mode !== 'Python' ? 'Open a Python file to profile it.' : undefined
  async function startProfile(memory = false) {
    if (!active || profileWhy || activeJob.current) { if (profileWhy) notify(profileWhy); return }
    if (!await allowed('profile ' + fileName(active.path), 'Trust and profile')) return
    if (!await savedFirst(active)) return
    setProfiling(true); setProfileMemory(memory)
    setDrawer('profile'); setDrawerOpen(true)
    const started = await launchWithEnv(active.path, { kind: 'profile', target: 'local', memory }, 'run', 'profile', 'profile_start', { rootPath: workspace.root, path: active.path, args: runArgs[active.path] || null, memory }, { path: active.path })
    if (!started) setProfiling(false)
  }
  // Language servers: one per language in use, started when a file of that language is open.
  const [langServers, setLangServers] = useState<Record<string, LanguageServer | 'starting' | 'none' | 'stopped'>>({})
  const [serverNonce, setServerNonce] = useState(0)
  /** The language server someone just restarted: its name says so until a moment after it is ready. */
  const [serverBack, setServerBack] = useState<string | null>(null)
  const backReady = serverBack !== null && typeof langServers[serverBack] === 'object'
  useEffect(() => {
    if (!backReady) return
    const timer = setTimeout(() => setServerBack(null), 1500)
    return () => clearTimeout(timer)
  }, [backReady])
  const langServersRef = useRef(langServers)
  langServersRef.current = langServers
  const openRef = useRef(openFile)
  openRef.current = openFile
  // A change from the language server (a rename) to a file no editor is showing.
  async function editInBackground(path: string, edit: (text: string) => string) {
    const tab = tabsRef.current.find(item => item.path === path && !item.diff)
    if (tab) { commitTabs(previous => previous.map(item => item.id === tab.id ? { ...item, contents: edit(item.contents) } : item)); return }
    const before = await fs.read(path)
    const after = edit(before)
    if (after !== before) { await fs.save(path, after, before); tellServers([{ path, type: 'changed' }]) }
  }
  const editRef = useRef(editInBackground)
  editRef.current = editInBackground
  const langServersOn = Boolean(settings.languageServers) && desktop && trusted
  const langServersOnRef = useRef(langServersOn)
  langServersOnRef.current = langServersOn
  const serverKey = [...new Set(shownTabs.map(tab => !tab.diff && !tab.binary ? lspLanguage(tab.path)?.server : undefined).filter(Boolean))].sort().join(',')
  useEffect(() => {
    if (!langServersOn || !serverKey) return
    for (const language of serverKey.split(',')) {
      if (langServersRef.current[language]) continue
      langServersRef.current = { ...langServersRef.current, [language]: 'starting' }
      setLangServers(previous => ({ ...previous, [language]: 'starting' }))
      const host = { root: workspace.root, remote: workspace.remote ?? null, open: async (path: string) => { await openRef.current(path) }, editFile: (path: string, edit: (text: string) => string) => editRef.current(path, edit), notify,
        read: async (path: string) => tabsRef.current.find(tab => tab.path === path && !tab.diff)?.contents ?? fs.read(path) }
      void startServer(host, language, log => {
        // On a server with no language server installed, just carry on without one.
        if (log.includes('NOSERVER')) { setLangServers(previous => ({ ...previous, [language]: 'none' })); return }
        // Otherwise it stopped: the status bar shows it, and clicking it starts it again.
        langServersRef.current = { ...langServersRef.current, [language]: 'stopped' }
        setLangServers(previous => ({ ...previous, [language]: 'stopped' }))
        const last = log.split('\n').map(line => line.trim()).filter(Boolean).at(-1)
        notify('The ' + language + ' language server stopped.' + (last ? ' ' + last.slice(0, 160) : '') + ' Click its name in the status bar to restart it.')
      }).then(server => {
        if (!langServersOnRef.current || langServersRef.current[language] !== 'starting') { server?.close(); return }
        setLangServers(previous => ({ ...previous, [language]: server ?? 'none' }))
      }).catch(() => setLangServers(previous => ({ ...previous, [language]: 'none' })))
    }
  }, [serverKey, langServersOn, serverNonce])
  function closeServers() {
    for (const value of Object.values(langServersRef.current)) if (typeof value === 'object') value.close()
    langServersRef.current = {}
    setLangServers({})
  }
  useEffect(() => { if (!langServersOn) closeServers() }, [langServersOn])
  useEffect(() => () => closeServers(), [])
  // Servers read files that aren't open from disk; tell them when files appear, go or are saved.
  function tellServers(changes: { path: string; type: 'created' | 'changed' | 'deleted' }[]) {
    for (const value of Object.values(langServersRef.current)) if (typeof value === 'object') value.filesChanged(changes)
  }
  const knownFiles = useRef<Set<string> | null>(null)
  useEffect(() => {
    const now = new Set(files.filter(entry => !entry.directory).map(entry => entry.path))
    const before = knownFiles.current
    knownFiles.current = now
    if (!before) return
    const changes = [
      ...[...now].filter(path => !before.has(path)).map(path => ({ path, type: 'created' as const })),
      ...[...before].filter(path => !now.has(path)).map(path => ({ path, type: 'deleted' as const })),
    ]
    if (changes.length && changes.length < 2000) tellServers(changes)
  }, [files])
  function restartServer(language: string) {
    setServerBack(language)
    const value = langServersRef.current[language]
    if (typeof value === 'object') value.close()
    const { [language]: _, ...rest } = langServersRef.current
    langServersRef.current = rest
    setLangServers(rest)
    setServerNonce(count => count + 1)
  }
  const serverOf = (tab: Tab) => {
    const language = !tab.diff && langServersOn ? lspLanguage(tab.path)?.server : undefined
    const value = language ? langServers[language] : undefined
    return typeof value === 'object' ? value : null
  }
  const serverName = (language: string) => ({ python: 'Python', java: 'Java', typescript: 'TypeScript', rust: 'Rust', go: 'Go', cpp: 'C/C++' } as Record<string, string>)[language] ?? language
  const activeServerLanguage = active && !active.diff && langServersOn ? lspLanguage(active.path)?.server : undefined
  const activeServer = activeServerLanguage ? langServers[activeServerLanguage] : undefined

  const testLanguage = mode === 'Java' || (!mode && files.some(file => file.path === 'pom.xml' || file.path.startsWith('build.gradle'))) ? 'java' : 'python'
  const testsWhy = !desktop ? 'Tests run in the Still desktop app.' : remote && testLanguage !== 'python' ? 'On a server, Still runs Python tests (pytest) for now.' : undefined
  // Watch mode: the last tests you ran run again after each save.
  const [testWatch, setTestWatch] = useState(false)
  const lastTests = useRef<{ target: string | null; language: string }>({ target: null, language: testLanguage })
  const watchTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  function testsAfterSave(path: string) {
    if (!testWatch || !/\.(py|java)$/.test(path)) return
    clearTimeout(watchTimer.current)
    watchTimer.current = setTimeout(() => { if (!activeJob.current) void runTests(lastTests.current.target, lastTests.current.language as 'java' | 'python', true) }, 500)
  }
  async function runTests(target: string | null, language = testLanguage, quiet = false) {
    if (testsWhy) { notify(testsWhy); return }
    // Tests that run by themselves after a save don't ask.
    if (!trustedRef.current && (quiet || !await allowed('run its tests', 'Trust and run'))) return
    lastTests.current = { target, language }
    if (activeJob.current) { notify('Wait for the current process to finish.'); return }
    // Tests run against the files on disk: stop rather than test text you haven't saved.
    if (!(await saveAllOrStop())) return
    setTestsRunning(true)
    if (remote) await launch('run', 'test', 'ssh_tests_run', { hostId: workspace.remote, root: workspace.root, target })
    else if (containerOn && container?.state !== 'running') { setTestsRunning(false); afterContainer.current = () => { void runTests(target, language, quiet) }; await startContainer(false); return }
    else if (containerOn) await launch('run', 'test', 'container_tests', { rootPath: workspace.root, target, language, coverage: settings.testCoverage })
    else await launch('run', 'test', 'tests_run', { rootPath: workspace.root, target, language, dotenv: settings.loadDotEnv, coverage: settings.testCoverage })
    if (!quiet || drawerOpen) { setDrawer('tests'); setDrawerOpen(true) }
    if (!activeJob.current) setTestsRunning(false)
  }
  function runTestsFrom(which: 'all' | 'failed' | 'file') {
    if (which === 'all') { void runTests(null); return }
    if (which === 'file') {
      if (!active) return
      const found = testsIn(active.path, active.contents)
      void runTests(mode === 'Java' ? (found[0]?.id.split('#')[0] ?? null) : active.path, mode === 'Java' ? 'java' : 'python')
      return
    }
    const failed = testReport?.results.filter(result => result.status === 'failed' || result.status === 'error') ?? []
    if (!failed.length) return
    // pytest takes several ids; Maven/Gradle take one pattern, so run the first file's failures.
    const ids = testReport?.tool === 'pytest' ? failed.map(result => (result.file ?? result.group.replace(/\./g, '/') + '.py') + '::' + (result.group.split('.').filter(part => /^Test/.test(part)).map(part => part + '::').join('')) + result.name).join(' ')
      : testReport?.tool === 'unittest' && failed[0].file ? [failed[0].file, ...failed[0].group.split('.').filter(part => /^Test|Test$|Tests$/.test(part) && !/^test_/.test(part)), ...(failed[0].name.startsWith('test') ? [failed[0].name] : [])].join('::')
      : failed[0].group + '#' + failed[0].name
    void runTests(ids)
  }
  function jumpToTest(result: TestResult) {
    const byFile = result.file ?? files.find(file => file.path.replace(/\.(py|java)$/, '').replace(/\//g, '.').endsWith(result.group.split('.').filter(part => !/^Test[A-Z]/.test(part) || part.endsWith('Test')).join('.')))?.path
    // Prefer the line a failure points at inside the test file.
    const failureLine = byFile ? new RegExp(byFile.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + ':(\\d+)').exec(result.message)?.[1] : undefined
    if (byFile) jumpTo({ path: byFile, line: Number(failureLine ?? result.line ?? 1) })
  }

  const debugWhy = !desktop ? 'Debugging runs in the Still desktop app.' : mode !== 'Python' && mode !== 'Java' ? 'The debugger works with Python and Java files for now.' : undefined
  async function startDebug() {
    if (!active || debugWhy || activeJob.current) { if (debugWhy) notify(debugWhy); return }
    if (!await allowed('debug ' + fileName(active.path), 'Trust and debug')) return
    if (!await savedFirst(active)) return
    const items = breakpointItems()
    putDebug({ id: '', state: 'starting', stop: null, evals: [] })
    const options = { path: active.path, breakpoints: items, watches, stopOnEntry: false, args: runArgs[active.path] || null, pauseOn: settings.pauseOnExceptions }
    const onJob = (id: string) => { putDebug({ id, state: 'starting', stop: null, evals: [] }); setDrawer('debug'); setDrawerOpen(true) }
    await (remote
      ? launchWithEnv(active.path, { kind: 'debug', target: 'ssh' }, 'run', 'debug', 'ssh_debug_start', { ...options, hostId: workspace.remote, root: workspace.root }, { path: active.path }, onJob)
      : launchWithEnv(active.path, { kind: 'debug', target: 'local' }, 'run', 'debug', 'debug_start', { ...options, rootPath: workspace.root }, { path: active.path }, onJob))
    if (!activeJob.current) putDebug(null)
  }
  function debugSend(command: Record<string, unknown>) {
    const current = debugRef.current
    if (!current?.id) return
    void invoke('debug_send', { id: current.id, command }).catch(notify.fail)
  }
  function debugCommand(op: DebugOp) {
    const current = debugRef.current
    if (!current) return
    if (op === 'stop') {
      if (current.state === 'paused') debugSend({ op: 'stop' })
      if (activeJob.current) void invoke('stop_job', { id: activeJob.current.id }).catch(() => {})
      putDebug(null)
      return
    }
    if (current.state !== 'paused') return
    putDebug({ ...current, state: 'running' })
    debugSend({ op })
  }
  function changeBreakpoints(path: string, lines: number[]) {
    setBreakpoints(previous => {
      const next = { ...previous, [path]: [...new Set(lines)].sort((a, b) => a - b) }
      if (!next[path].length) delete next[path]
      // A running program learns about new breakpoints at once.
      if (debugRef.current?.state === 'paused') debugSend({ op: 'breakpoints', items: breakpointItems(next) })
      return next
    })
  }
  function changeWatches(next: string[]) {
    setWatches(next)
    if (debugRef.current?.state === 'paused') debugSend({ op: 'watches', items: next })
  }

  // F5 debug / continue, Shift+F5 stop, F9 breakpoint, F10 step over, F11 step into, Shift+F11 step out.
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (event.shiftKey && event.altKey && !event.ctrlKey && !event.metaKey && event.code === 'KeyF' && !overlayOpen('.modal-backdrop, .settings-backdrop')) { event.preventDefault(); void formatDocument(); return }
      if (event.altKey && !event.shiftKey && !event.ctrlKey && !event.metaKey && event.key === 'Enter' && (event.target as Element | null)?.closest?.('.cm-editor') && !(event.target as Element).closest('.nb') && !overlayOpen('.modal-backdrop, .settings-backdrop')) { event.preventDefault(); void showQuickFixes(); return }
      if ((event.ctrlKey || event.metaKey) && event.shiftKey && !event.altKey && event.code === 'KeyR' && (event.target as Element | null)?.closest?.('.cm-editor') && !(event.target as Element).closest('.nb') && !overlayOpen('.modal-backdrop, .settings-backdrop')) { event.preventDefault(); event.stopImmediatePropagation(); void showRefactors(); return }
      if (!/^F(5|9|10|11)$/.test(event.key) || event.ctrlKey || event.metaKey || event.altKey || overlayOpen('.modal-backdrop, .settings-backdrop')) return
      // Shift+F10 opens the menu of what has the focus.
      if (event.key === 'F10' && event.shiftKey) return
      event.preventDefault()
      const current = debugRef.current
      if (event.key === 'F5') { if (event.shiftKey) debugCommand('stop'); else if (current) debugCommand('continue'); else void startDebug() }
      else if (event.key === 'F9' && active && !active.diff) { const list = breakpoints[active.path] ?? []; changeBreakpoints(active.path, list.includes(cursor.line) ? list.filter(line => line !== cursor.line) : [...list, cursor.line]) }
      else if (event.key === 'F10') debugCommand('next')
      else if (event.key === 'F11') debugCommand(event.shiftKey ? 'out' : 'step')
    }
    addEventListener('keydown', keys, true)
    return () => removeEventListener('keydown', keys, true)
  })

  // A push goes on out of sight: a notice says so, and becomes the one about how it ended.
  const pushing = job?.kind === 'git' && job.action === 'push' && !jobSeen.current
  useEffect(() => {
    if (!pushing) return
    notify('Pushing ' + (branchRef.current ?? 'your commits') + '…', { kind: 'busy', detail: '', about: 'push' })
    return () => notices.drop('push')
  }, [pushing])

  /** Starts a job. `prepare` runs immediately before the invoke and adds arguments computed then
   *  (a launch ticket's proof read fresh from local storage). Resolves to the error, or null. */
  async function launch(kind: Job['kind'], action: string, command: string, args: object, extra: Pick<Job, 'path' | 'detail'> = {}, prepare?: () => Promise<object>, onJob?: (id: string) => void): Promise<string | null> {
    if (activeJob.current || !jobReady) { notify('The process runner is busy or still starting.'); return 'busy' }
    const current: Job = { id: crypto.randomUUID(), kind, action, started: Date.now(), ...extra }
    activeJob.current = current
    setJob(current)
    setOutput([])
    setSampleRun(false)
    onJob?.(current.id)
    if (focusMode) { setFocusOutput(true); setDrawer('output') }
    else showDrawer(action === 'debug' ? 'debug' : 'output')
    try {
      const fresh = prepare ? await prepare() : {}
      await invoke(command, { ...args, ...fresh, id: current.id })
      return null
    } catch (error) {
      if (activeJob.current?.id === current.id) {
        activeJob.current = null
        setJob(null)
        setOutput([{ kind: 'stderr', text: refusalCode(error) ? blockMessage({ code: refusalCode(error)! }, fileName(extra.path ?? '')) : errorText(error) }])
      }
      return errorText(error)
    }
  }

  /** Shows a notebook cell's whole output as plain text. Nothing is written to disk. */
  function openOutput(path: string, text: string) {
    const id = 'output:' + crypto.randomUUID()
    const name = fileName(path).replace(/\.ipynb$/i, '') + ' output.txt'
    commitTabs(previous => [...previous, { id, path: name, contents: '', saved: '', output: true, diff: { before: text, after: text } }])
    activate(id)
  }

  /** Asks Rust for a launch ticket for a file. Null means don't start: the reason has been shown,
   *  and where the person has to decide something, the run configuration is open. */
  async function prepareEnv(path: string, request: LaunchRequest): Promise<{ token: string; proofSalt: string | null } | null> {
    const file = fileName(path)
    for (let pass = 0; pass < 2; pass++) {
      let resolved
      try { resolved = await resolveLaunch(invoke, localStorage, runProject, path, request) } catch (error) { notify.fail(error); return null }
      // This project's own unfinished steps on old shared settings come first (they change Rust's
      // record, so the ticket is resolved again afterwards).
      const legacy = resolved.legacy
      if (pass === 0 && legacy?.action === 'finish-claim' && legacy.op) { await finishClaim(invoke, localStorage, runProject, path, legacy.op).catch(() => false); continue }
      if (pass === 0 && legacy?.action === 'remove' && (legacy.state === 'claimed' || legacy.state === 'deleted')) { removeLegacyPath(localStorage, runProject.root, path); continue }
      if (resolved.token && RUN_ALLOWED.includes(resolved.state)) {
        const warning = envWarning(resolved.state, file)
        const seen = path + '|' + resolved.state
        if (warning && !envWarned.current.has(seen)) { envWarned.current.add(seen); notify(warning) }
        return { token: resolved.token, proofSalt: resolved.proofSalt ?? null }
      }
      const block = resolved.block ?? { code: resolved.state }
      notify(blockMessage(block, file))
      if (block.code.startsWith('legacy-') || ['missing', 'session-ended', 'stale', 'unreadable', 'destination-changed'].includes(block.code)) setRunConfig({ path })
      return null
    }
    return null
  }

  /** The one way run, debug and profile (local, container and SSH) start with run variables: a
   *  ticket resolved just now, redeemed by the launch command itself. Refusals that only need a
   *  fresh ticket are retried once, visibly; nothing ever starts without its ticket. */
  async function launchWithEnv(path: string, request: LaunchRequest, kind: Job['kind'], action: string, command: string, args: object, extra: Pick<Job, 'path' | 'detail'>, onJob?: (id: string) => void): Promise<boolean> {
    if (!desktop) return false
    for (let attempt = 0; attempt < 2; attempt++) {
      // Defence in depth only (Rust decides): a pending or unreadable forget record stops here.
      const pending = forgetPendingState(localStorage, runProject)
      if (pending !== 'none') { notify(pending === 'pending' ? blockMessage({ code: 'forget-pending' }, fileName(path)) : 'Couldn’t confirm that this project isn’t being forgotten. Retry.'); return false }
      const env = await prepareEnv(path, request)
      if (!env) return false
      const error = await launch(kind, action, command, args, extra, async () => ({
        envToken: env.token,
        // Read from local storage now, immediately before the invoke (plain-text launches only).
        legacyProof: env.proofSalt ? await legacyProof(localStorage, runProject.root, path, env.proofSalt) : null,
      }), onJob)
      const code = error ? refusalCode(error) : null
      if (code && RETRY_ONCE.includes(code) && attempt === 0) { notify('The run settings had to be prepared again.'); continue }
      return error === null
    }
    return false
  }

  // `config` carries arguments just saved in the run configuration, before the state holding them
  // has re-rendered. Environment variables always come through launchWithEnv (a Rust ticket).
  async function run(buildOnly = false, config?: { args: string }) {
    if (!active || !runnable || runningRequest || activeJob.current) return
    if (!desktop) {
      if (focusMode) setFocusOutput(true); else showDrawer('output')
      notify('Run and Build use local runtimes in the Still desktop app.')
      return
    }
    if (remote && buildOnly) { notify('Check and compile run locally only. Use Run to execute the file on the server.'); return }
    if (!await allowed((buildOnly ? 'check ' : 'run ') + fileName(active.path), buildOnly ? 'Trust and check' : 'Trust and run')) return
    setRunningRequest(true)
    try {
      await store(active)
      setDiagnostics([])
      const args = (config ? config.args : runArgs[active.path]) || null
      // The ticket is resolved right before each launch (after any container start).
      if (remote) await launchWithEnv(active.path, { kind: 'run', target: 'ssh' }, 'run', 'run', 'ssh_run', { hostId: workspace.remote, root: workspace.root, path: active.path, args }, { path: active.path })
      else if (containerOn && !buildOnly) {
        if (container?.state !== 'running') { afterContainer.current = () => { void run(false, config) }; await startContainer(false); return }
        await launchWithEnv(active.path, { kind: 'run', target: 'container' }, 'run', 'run', 'container_run', { rootPath: workspace.root, path: active.path, args }, { path: active.path })
      }
      else await launchWithEnv(active.path, { kind: buildOnly ? 'build' : 'run', target: 'local' }, 'run', buildOnly ? 'build' : 'run', 'run_file', { rootPath: workspace.root, path: active.path, buildOnly, args }, { path: active.path })
    } catch (error) { notify.fail(error) }
    finally { setRunningRequest(false) }
  }

  async function askArguments() {
    if (!active || !runnable) return
    setRunConfig({ path: active.path })
  }

  async function updateStage(change: Change, index: boolean) {
    if (gitBusy) return
    setGitBusy(true)
    try { await api.stage(workspace.root, change, index); await refreshGit() }
    catch (error) { notify.fail(error) }
    finally { setGitBusy(false) }
  }

  async function stageAll(unstage: boolean) {
    if (gitBusy) return
    setGitBusy(true)
    try { await api.stageAll(workspace.root, unstage); await refreshGit() }
    catch (error) { notify.fail(error) }
    finally { setGitBusy(false) }
  }

  function discard(change: Change) {
    const untracked = change.worktree === '?'
    const openTabs = () => tabsRef.current.filter(tab => tab.path === change.path && !tab.diff)
    if (untracked) {
      // Moving it to the trash closes its tab: collect pending text first, and say if unsaved work goes too.
      const flush = flushPendingFor([change.path])
      if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    }
    const unsaved = untracked && openTabs().some(dirty)
    setDialog({
      title: (untracked ? 'Move ' : 'Discard changes to ') + fileName(change.path) + (untracked ? ' to the trash?' : '?'), danger: true,
      description: untracked ? 'This file is not tracked by Git. It will be moved to the system trash.' + (unsaved ? ' Its unsaved changes' + (openTabs().some(holdsVersions) ? ' and the other versions waiting' : '') + ' will be lost.' : '') : 'Your unstaged edits to this file will be lost. Staged changes are kept.',
      label: untracked ? 'Move to trash' : 'Discard changes',
      action: () => {
        if (!desktop) { notify('Discarding is available in the Still desktop app.'); return }
        setGitBusy(true)
        void ownChange(() => api.discard(workspace.root, change).then(async () => {
          await refreshGit()
          void refreshFiles(untracked ? forgetPath(change.path) : undefined)
          if (untracked) closeTabs(openTabs())
          commitTabs(previous => previous.filter(tab => !(tab.diff && !tab.compare && tab.path === change.path && !tab.staged)))
          await refreshOpenTabs(false, undefined, true)
        })).catch(notify.fail).finally(() => setGitBusy(false))
      },
    })
  }

  async function branchMenu(event: ReactMouseEvent) {
    const from = event.currentTarget as HTMLElement
    const box = from.getBoundingClientRect()
    let branches: Branches = { current: status.branch, local: status.branch ? [status.branch] : [], remote: [] }
    let url = ''
    if (desktop) try { [branches, url] = await Promise.all([api.branches(workspace.root), api.remoteUrl(workspace.root).catch(() => '')]) } catch (error) { notify.fail(error); return }
    const checkout = (branch: string, create = false) => {
      if (!tabsSaved('switching branches')) return
      setGitBusy(true)
      void ownChange(() => api.checkout(workspace.root, branch, create).then(async () => {
        await refreshGit(); void refreshLog(); void refreshFiles(); await refreshOpenTabs(false, undefined, true)
      })).catch(notify.fail).finally(() => setGitBusy(false))
    }
    const create = (name: string) => setDialog({ title: 'Create branch', description: 'Creates a branch from the current commit and switches to it.', input: name.replace(/\s+/g, '-'), placeholder: 'feature/new-idea', inputLabel: 'Branch name', label: 'Create and switch', action: name => checkout(name, true) })
    const at = { x: box.left, y: box.bottom + 4 }
    setMenu({ ...at, items: [], panel: onClose => <BranchMenu {...at} from={from} branches={branches} remoteLabel={/github\.com[:/]/i.test(url) ? 'On GitHub' : 'On the remote'} onCheckout={checkout} onCreate={create} onClose={onClose} /> })
  }

  function gitAction(action: 'commit' | 'pull' | 'push' | 'fetch') {
    if (!desktop) {
      if (action === 'commit' && commit.trim()) {
        api.previewCommit()
        setCommit('')
        void refreshGit()
        notify.done('Sample changes committed in this preview.')
      } else if (action !== 'commit') notify('Remote Git operations are available in the Still desktop app.')
      return
    }
    void launch('git', action, 'git_action', { rootPath: workspace.root, action, message: action === 'commit' ? commit : null }, { detail: action === 'commit' ? commit : undefined })
  }

  function packageAction(action: string, name?: string) {
    if (!desktop) { notify('Package changes are available in the Still desktop app.'); return }
    const start = async () => { if (await allowed('change its packages')) void launch('packages', action, 'package_action', { rootPath: workspace.root, action, name: name ?? null }) }
    if (action === 'remove' && name) setDialog({
      title: 'Remove ' + name + '?', description: 'This uninstalls the package from the active Python environment.', label: 'Remove package', danger: true, action: () => { void start() },
    })
    else void start()
  }

  /** Ctrl+T: symbols across the project. The language server knows them best; otherwise search for definitions. */
  async function findSymbols(query: string): Promise<PaletteItem[]> {
    if (!query) return []
    const server = Object.values(langServersRef.current).find((value): value is LanguageServer => typeof value === 'object' && (!active || lspLanguage(active.path)?.server === value.language))
      ?? Object.values(langServersRef.current).find((value): value is LanguageServer => typeof value === 'object')
    if (server) {
      try {
        const found = await workspaceSymbols(server, workspace.root, query)
        if (found.length) return found.map((item, index) => ({ id: 'symbol-' + index, label: item.name, detail: (item.container ? item.container + ' · ' : '') + item.path + ':' + item.line, path: item.path, action: () => jumpTo({ path: item.path, line: item.line, column: item.column }) }))
      } catch { /* fall back to searching */ }
    }
    const name = query.replace(/[^\w$]/g, '')
    if (!name) return []
    const pattern = `\\b(def|class|function|interface|struct|enum|trait|fn|func|record|type|const|let|var)\\s+[\\w$]*${name}[\\w$]*|(public|private|protected|static)[\\w<>\\[\\], ?]*\\s+[\\w$]*${name}[\\w$]*\\s*\\(`
    const result = await fs.search(pattern, { regex: true, caseSensitive: false, wholeWord: false })
    return result.matches.slice(0, 60).map((match, index) => {
      const symbol = new RegExp(`[\\w$]*${name}[\\w$]*`, 'i').exec(match.preview.trim())?.[0] ?? name
      return { id: 'symbol-' + index, label: symbol, detail: match.path + ':' + match.line + ' · ' + match.preview.trim().slice(0, 60), path: match.path, action: () => jumpTo({ path: match.path, line: match.line, column: match.column }) }
    })
  }

  // Counts openings and closings, so a slow list doesn't start a look after the palette is closed.
  const paletteOpening = useRef(0)
  function openPalette(query: string) {
    returnedFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null
    setPalette(query)
    const id = generation.current
    const opening = ++paletteOpening.current
    void fs.files().then(result => {
      if (generation.current !== id) return
      setFiles(onlyLoose(result))
      if (!workspace.file && opening === paletteOpening.current) startFinder(result.length)
    }).catch(error => { if (!remote) notify.fail(error) })
  }

  function closePalette() {
    paletteOpening.current++
    stopFinder()
    setPalette(null)
    const previous = returnedFocus.current
    requestAnimationFrame(() => {
      if (document.activeElement?.closest('[role="dialog"]')) return
      if (previous?.isConnected) previous.focus()
      else editor.current?.focus()
    })
  }

  function setDocView(view: DocView) {
    if (!active) return
    const id = active.id
    // Switching views unmounts the notebook: collect its pending text first, and stay if that fails.
    const flush = flushPendingFor([active.path])
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    commitTabs(previous => previous.map(tab => tab.id === id ? { ...tab, view } : tab))
    // The editor is made anew (or gone): the keyboard goes on in what shows now.
    let frames = 30
    const follow = () => {
      if (document.activeElement !== document.body || latest.current.selected !== id) return
      if (view === 'preview') document.querySelector<HTMLElement>('.pane.is-current :is(.doc-preview, .pdf-scroll, .image-view, .nb-editor .cm-content, .nb-markdown)')?.focus({ preventScroll: true })
      else editor.current?.focus()
      if (--frames) requestAnimationFrame(follow)
    }
    requestAnimationFrame(follow)
  }

  function cycleDocView() {
    if (!doc) return
    setDocView(docView === 'edit' ? 'split' : docView === 'split' ? 'preview' : 'edit')
  }

  function captureCode() {
    const captured = editor.current?.capture() ?? null
    if (captured) setShot(captured)
    else notify('This file is too long for one image. Select the lines you want, then try again.')
  }

  async function openLink(href: string) {
    if (/^(https?:|mailto:)/i.test(href)) {
      if (desktop) void invoke('open_external', { url: href }).catch(notify.fail)
      else window.open(href, '_blank', 'noopener')
      return
    }
    if (href.startsWith('#') || !active) return
    // A link to another file in the project, relative to this file.
    const parts = (parentPath(active.path) ? parentPath(active.path).split('/') : [])
    let target = href.split('#')[0]
    try { target = decodeURIComponent(target) } catch { /* a stray %: taken as written */ }
    for (const part of target.split('/')) {
      if (part === '..') parts.pop()
      else if (part && part !== '.') parts.push(part)
    }
    if (!parts.length) return
    const path = parts.join('/')
    const id = generation.current
    const [stamp] = tabsRef.current.some(tab => tab.id === path) ? [] : await fs.stamps([path]).catch(() => [])
    if (generation.current !== id) return
    if (stamp?.state === 'missing') notify('This link leads to “' + path + '”, which isn’t in the project.')
    else void openFile(path)
  }

  const cursorLine = useRef(1)
  cursorLine.current = cursor.line
  // ---- Choosing between versions of a file (conflicts.ts) ----
  const resolvingRef = useRef(new Set<string>())
  const [resolving, setResolving] = useState<ReadonlySet<string>>(new Set())
  const setResolvingNow = (id: string, on: boolean) => {
    const next = new Set(resolvingRef.current)
    if (on) next.add(id); else next.delete(id)
    resolvingRef.current = next
    setResolving(next)
  }
  /** Keeps one version (`keep`: a version's id, or null for the tab's own text). Every version thrown
   *  away is first copied to local history, and the copy is checked; if any copy fails, nothing
   *  changes and the person can try again or discard without a copy. The tab must still look as it did
   *  when the choice started. The result isn't saved: `saved` stays as it was. `then` runs once it's done. */
  async function resolveVersions(tabId: string, keep: string | null, withoutCopy = false, then?: () => void) {
    if (resolvingRef.current.has(tabId)) return
    const flush = flushPendingFor(tabsRef.current.filter(tab => tab.id === tabId).map(tab => tab.path))
    if (!flush.ok) { notify.fail(new FlushError(flush.failed).message); return }
    const tab = tabsRef.current.find(item => item.id === tabId)
    if (!tab || !hasConflict(tab)) return
    const snapshot = { contents: tab.contents, theirs: (tab.theirs ?? []).map(item => item.id) }
    const discarded = discardedBy(tab, keep)
    const sensitive = tab.everSensitive !== false
    const tooBig = discarded.some(text => new TextEncoder().encode(text).length > historyLimit)
    const askWithoutCopy = (why: string) => setDialog({
      title: 'Discard without a copy?', danger: true, label: 'Discard for good',
      description: why + ' The other version' + (discarded.length === 1 ? '' : 's') + ' of ' + fileName(tab.path) + ' would be gone for good.',
      action: () => { void resolveVersions(tabId, keep, true, then) },
    })
    if (!withoutCopy && discarded.length) {
      // Copies that can't be kept are known up front: ask before anything changes.
      if (remote || workspace.sample || !desktop) { askWithoutCopy('Local history isn\u2019t available for this project.'); return }
      if (sensitive) { askWithoutCopy('This file may hold secrets, so Still keeps no history of it.'); return }
      if (tooBig) { askWithoutCopy('A version is larger than 2 MB, the most local history keeps.'); return }
    }
    setResolvingNow(tabId, true)
    try {
      if (!withoutCopy) {
        // The disk's version too, when it's chosen: that choice can be undone and saved over it.
        const chosen = onDisk(tab)
        if (chosen && chosen.id === keep) await history.save(workspace.root, tab.path, chosen.text, false).catch(() => {})
        // Each copy is saved, then all are checked together: a save reports false for a copy equal to
        // the newest one, and two copies made in the same millisecond can share a name, so only reading
        // them back shows every version is really there. They're all among the newest few.
        let kept = true
        for (const text of discarded) if (!await history.save(workspace.root, tab.path, text, false).then(() => true, () => false)) kept = false
        if (kept) {
          const newest = await history.list(workspace.root, tab.path).catch(() => [])
          const texts = await Promise.all(newest.slice(0, discarded.length).map(item => history.read(workspace.root, tab.path, item.id).catch(() => null)))
          kept = discarded.every(text => texts.includes(text))
        }
        if (!kept) {
          setDialog({
            title: 'Couldn\u2019t keep a copy', label: 'Try again', description: 'Still couldn\u2019t copy a version of ' + fileName(tab.path) + ' to local history, so nothing changed.',
            action: () => { void resolveVersions(tabId, keep, false, then) },
            secondary: { label: 'Discard without a copy', action: () => askWithoutCopy('The copy failed.') },
          })
          return
        }
      }
      const now = tabsRef.current.find(item => item.id === tabId)
      const next = now && resolveConflict(now, keep, snapshot)
      if (!now || !next) { notify(fileName(tab.path) + ' changed while you were choosing. Look again, then choose.'); return }
      if (next.contents !== now.contents) showDisk(now, next.contents, { theirs: undefined })
      else commitTabs(previous => previous.map(item => item.id === tabId ? next : item))
    } finally { setResolvingNow(tabId, false) }
    refocus()
    then?.()
  }

  // ---- Files changed or deleted outside Still (OutsideChange.tsx) ----
  /** The tab whose Save is waiting for an answer, and the one being saved under another name. */
  const [saveAsk, setSaveAsk] = useState('')
  const [saveAsFor, setSaveAsFor] = useState('')
  /** Whether local history can keep every version a choice would discard. */
  const historyKeeps = (tab: Tab) => desktop && !remote && !workspace.sample && tab.everSensitive === false
    && [tab.contents, ...(tab.theirs ?? []).map(item => item.text)].every(text => new TextEncoder().encode(text).length <= historyLimit)
  function openCompare(tab: Tab) {
    const theirs = onDisk(tab)
    if (!theirs) return
    const id = 'compare:' + tab.path
    const compare: Tab = { id, path: tab.path, contents: '', saved: '', compare: true, diff: { before: theirs.text, after: tab.contents } }
    commitTabs(previous => previous.some(item => item.id === id) ? previous.map(item => item.id === id ? compare : item) : [...previous, compare])
    activate(id)
  }
  /** The button just pressed went away with its bar: typing goes on in the editor. */
  const refocus = () => { requestAnimationFrame(() => { if (document.activeElement === document.body) editor.current?.focus() }) }
  // A question whose file has nothing left to answer is over, so it can't come back later by itself.
  useEffect(() => {
    const asked = tabs.find(tab => tab.id === saveAsk)
    if (saveAsk && !(asked && onDisk(asked))) setSaveAsk('')
    if (saveAsFor && !tabs.some(tab => tab.id === saveAsFor)) setSaveAsFor('')
  }, [tabs, saveAsk, saveAsFor])
  /** A comparison follows its file: it shows the latest of both versions, and closes once one is chosen. */
  function followFiles() {
    for (const tab of tabs.filter(item => item.compare)) {
      const file = tabs.find(item => item.id === tab.path)
      const theirs = file && onDisk(file)
      if (!theirs) {
        const shown = latest.current.selected === tab.id
        closeTabs([tab])
        if (shown && file) activate(file.id)
      } else if (tab.diff!.before !== theirs.text || tab.diff!.after !== file.contents) {
        commitTabs(previous => previous.map(item => item.id === tab.id ? { ...item, diff: { before: theirs.text, after: file.contents } } : item))
      }
    }
  }
  useEffect(followFiles, [tabs])
  /** New files Still made but couldn't fill yet, so trying the same name again works. */
  const madeEmpty = useRef(new Set<string>())
  /** Saves a tab's text as a new file. The tab then shows the version on disk, or closes if its file is
   *  gone. Returns what went wrong, or null. */
  async function saveAs(tabId: string, path: string): Promise<string | null> {
    const flush = flushPendingFor(tabsRef.current.filter(tab => tab.id === tabId).map(tab => tab.path))
    if (!flush.ok) return new FlushError(flush.failed).message
    const tab = tabsRef.current.find(item => item.id === tabId)
    if (!tab) return 'This tab was closed.'
    const id = generation.current
    if (tab.gone && path === tab.path) {
      try { await store(tab, true); refocus(); return null } catch (error) { return errorText(error) }
    }
    try {
      if (!madeEmpty.current.has(path)) await fs.create(path)
      madeEmpty.current.add(path)
      await fs.save(path, tab.contents, '')
      madeEmpty.current.delete(path)
      const file = await fs.readChecked(path)
      if (generation.current !== id) return null
      // The text keeps its verdict: what might hold a secret in one file might in the other.
      const copy = fileTab(path, file.contents, undefined, file.sensitive || tab.everSensitive !== false)
      commitTabs(previous => previous.some(item => item.id === path) ? previous.map(item => item.id === path ? nextTab(item, { everSensitive: copy.everSensitive }) : item) : [...previous, copy])
    } catch (error) { return errorText(error) }
    expandParents(path)
    void refreshFiles(new Set([...latest.current.expanded, parentPath(path)].filter(Boolean)), id)
    void refreshGit(id)
    tellServers([{ path, type: 'created' }])
    const now = tabsRef.current.find(item => item.id === tabId)
    // Typed on during the save: that text is only in the tab, so it stays as it is.
    if (now && now.contents !== tab.contents) { notify.done('Saved ' + fileName(path) + '. ' + fileName(tab.path) + ' has newer edits, so its tab stays as it is.'); return null }
    const theirs = now && onDisk(now)
    if (now?.gone) { if (!holdsVersions(now)) closeTabs([now]) }
    else if (now && theirs) showDisk(now, theirs.text, { theirs: undefined })
    activate(path)
    return null
  }
  /** The bar above a pane whose file changed or was deleted outside Still. */
  function outsideBar(tab: Tab) {
    const file = tab.compare ? tabs.find(item => item.id === tab.path) : tab
    if (!file || (tab.diff && !tab.compare)) return null
    if (file.gone) return <DeletedBar path={file.path} onSave={() => { void saveNow(file).then(refocus) }} onSaveAs={() => setSaveAsFor(file.id)} onClose={() => closeTab(file)} />
    const theirs = onDisk(file)
    if (!theirs) return null
    const choices = { path: file.path, busy: resolving.has(file.id), onMine: () => { void resolveVersions(file.id, null) }, onDisk: () => { void resolveVersions(file.id, theirs.id) } }
    return tab.compare ? <CompareBar {...choices} theirs={theirs} history={historyKeeps(file)} onBoth={() => setSaveAsFor(file.id)} />
      : <ChangedBar {...choices} onCompare={() => openCompare(file)} />
  }

  /** A pane changed a tab's text. `base` is the text that pane last saw: for a notebook, an edit made
   *  against older text doesn't overwrite newer text but waits as a version to choose from (conflicts.ts). */
  function edited(tab: Tab, contents: string, base: string) {
    // A pane handing over text after its tab closed (it should have been collected first): never
    // dropped silently. A copy goes to local history where it can be kept.
    if (!tabsRef.current.some(item => item.id === tab.id)) {
      if (contents !== base) {
        if (!remote && !workspace.sample) keepHistory(tab.path, contents, tab.everSensitive !== false)
        notify('Changes to ' + fileName(tab.path) + ' arrived after its tab closed.' + (!remote && !workspace.sample && tab.everSensitive === false ? ' A copy is in its local history.' : ' They couldn\u2019t be kept.'))
      }
      return
    }
    // Committed at once, so a save in the same moment (a notebook flushing on Ctrl+S) sees the new text.
    commitTabs(previous => previous.map(item => item.id === tab.id ? applyEdit(item, contents, base) : item))
    // One timeline mark per burst of typing: a new mark after a pause or a jump elsewhere in the file.
    const now = Date.now(), line = cursorLine.current
    setEdits(previous => {
      const list = previous[tab.path] ?? []
      const last = list.at(-1)
      if (last && now - last.time < 90000 && Math.abs(last.line - line) < 12) return { ...previous, [tab.path]: [...list.slice(0, -1), { time: now, line }] }
      return { ...previous, [tab.path]: [...list, { time: now, line }].slice(-40) }
    })
  }

  function cycleTab(step: number) {
    const list = tabsRef.current
    if (!list.length) return
    const index = list.findIndex(tab => tab.id === latest.current.selected)
    activate(list[(index + step + list.length) % list.length].id)
  }

  useEffect(() => {
    const handle = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || dialog || menu) return
      // Ctrl+Shift+V pastes in a terminal.
      if (event.shiftKey && event.key.toLowerCase() === 'v' && (event.target as Element | null)?.closest?.('.xterm')) return
      if (overlayOpen('.settings-backdrop, .sheet')) return
      const key = event.key.toLowerCase()
      const shiftOnly = event.shiftKey && ['f', 'h', 'e', 'g', 'v', '`', '~', 'u', 'r', 'd', 'm', 'a', 'y', 'pageup', 'pagedown'].includes(key)
      // Plain Ctrl/Cmd+F outside the editor would open the web view's own find bar; send it to the editor instead.
      if (key === 'f' && !event.shiftKey && !event.altKey && !(event.target as Element | null)?.closest?.('.cm-editor, input, textarea, .xterm')) {
        event.preventDefault(); editor.current?.find(); return
      }
      // Code zoom: Ctrl+= / Ctrl+- / Ctrl+0, as in browsers and other editors.
      if (!event.altKey && ['=', '+', '-', '_', '0'].includes(key) && !(event.target as Element | null)?.closest?.('.xterm, input, textarea') && !viewerTakesZoom()) {
        event.preventDefault()
        zoomTo(key === '0' ? 14 : settings.editorFontSize + (key === '-' || key === '_' ? -1 : 1))
        return
      }
      // Overview: Ctrl/Cmd+Alt+O. (Ctrl+Shift+↑ stays with the editor for selecting lines above.)
      if (event.altKey && !event.shiftKey && key === 'o') {
        event.preventDefault()
        // Quick open would stay above the overview without the focus, and Escape would then close neither.
        if (palette !== null) closePalette()
        if (overview) closeOverview(); else openOverview()
        return
      }
      if (event.altKey || !(['k', 'p', 's', 'w', 'b', 'j', 'o', 't', 'enter', 'tab', ',', '.', '\\'].includes(key) || shiftOnly)) return
      if (overview && !['k', 'p', '.'].includes(key)) return
      if (key === 'enter' && palette !== null) return
      // Ctrl+Enter in a text box (SQL, a commit message, the assistant) belongs to that box, not Run.
      if (key === 'enter' && (event.target as Element | null)?.closest?.('textarea, input, select')) return
      event.preventDefault()
      if (key === 'p' || key === 'k') { palette !== null ? closePalette() : openPalette(event.shiftKey ? '>' : ''); return }
      if (palette !== null) return
      if (key === 'pageup' || key === 'pagedown') { event.stopPropagation(); moveTab(key === 'pageup' ? -1 : 1); return }
      if (key === 'tab') { cycleTab(event.shiftKey ? -1 : 1); return }
      if (key === '.') { toggleFocus(); return }
      if (key === '\\' && !event.shiftKey) { splitRight(); return }
      if (key === 't' && !event.shiftKey) { event.preventDefault(); openPalette('#'); return }
      if (key === 'v' && event.shiftKey) { cycleDocView(); return }
      // The island shortcuts toggle: press once to show, again to hide.
      if (key === 'f') { if (focusMode) setFocusMode(false); showSide('search', true) }
      if (key === 'e' && event.shiftKey) { if (focusMode) setFocusMode(false); showSide('explorer', true) }
      if (key === 'g' && event.shiftKey && !remote) { if (focusMode) setFocusMode(false); showSide('git', true) }
      if (key === 'u' && event.shiftKey && !remote) showSide('packages', true)
      // In the editor Ctrl+Shift+R is Refactor; elsewhere it shows Servers.
      if (key === 'r' && event.shiftKey && !(event.target as Element | null)?.closest?.('.cm-editor')) showSide('remote', true)
      if (key === 'y' && event.shiftKey) toggleMinimap()
      if (key === 'm' && event.shiftKey) toggleMaximize()
      if (key === 'a' && event.shiftKey) toggleChat()
      if (key === 'h' && event.shiftKey) goHome()
      if (key === '`' || key === '~') { setDrawer('terminal'); setDrawerOpen(true); if (desktop) { remote ? remoteSession() : newSession() } }
      if (key === ',') onSettings()
      if (key === 's') void (event.shiftKey ? saveAllCommand() : saveNow(active)).catch(notify.fail)
      if (key === 'o') { if (event.shiftKey) chooseFile(); else chooseFolder() }
      if (key === 'enter') void run(event.shiftKey)
      if (key === 'b') { if (focusMode) setFocusMode(false); if (maximized && maximized !== 'side') showSide(lastSide); else setSidebar(value => value ? null : lastSide) }
      if (key === 'j') {
        if (focusMode) { setFocusMode(false); showDrawer('terminal', true) }
        else if (drawerOpen) setDrawerOpen(false)
        else showDrawer('terminal', true)
      }
      if (key === 'w' && active) closeTab(active)
    }
    document.addEventListener('keydown', handle, true)
    return () => document.removeEventListener('keydown', handle, true)
  })

  // Entering focus mode: centre the line you're on in the very first frames, while the editor is still
  // fading in, so nothing jumps once it's visible. (The editor re-measures for the larger text first.)
  useLayoutEffect(() => {
    if (!focusMode) return
    editor.current?.reveal()
    const frame = requestAnimationFrame(() => { editor.current?.reveal(); requestAnimationFrame(() => editor.current?.reveal()) })
    return () => cancelAnimationFrame(frame)
  }, [focusMode])
  // When the focus output opens or closes, keep the line you are on in view (after its slide).
  const outputShown = useRef(focusOutput)
  useEffect(() => {
    if (outputShown.current === focusOutput) return
    outputShown.current = focusOutput
    if (!focusMode) return
    const id = setTimeout(() => editor.current?.reveal(), 260)
    return () => clearTimeout(id)
  }, [focusOutput, focusMode])

  useEffect(() => {
    if (!focusMode && !maximized) return
    const escape = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || overview || dialog || menu || palette !== null || shot) return
      if ((event.target as Element | null)?.closest?.('.xterm, .modal-backdrop, .console-input')) return
      if (focusMode && focusOutput) { setFocusOutput(false); return }
      if (maximized) { setMaximized(null); return }
      if (focusMode) { leaveFocus(); return }
      setFocusMode(false)
    }
    addEventListener('keydown', escape)
    return () => removeEventListener('keydown', escape)
  })

  // Code zoom shows its size for a moment, in the middle of the editor.
  const [zoomNote, setZoomNote] = useState<number | null>(null)
  const zoomTimer = useRef(0)
  function zoomTo(size: number) {
    const next = Math.max(9, Math.min(28, size))
    update({ editorFontSize: next })
    setZoomNote(next)
    clearTimeout(zoomTimer.current)
    zoomTimer.current = window.setTimeout(() => setZoomNote(null), 900)
  }

  function toggleChat() {
    if (focusMode) setFocusMode(false)
    setChatOpen(value => { if (!value) setChatFocus(count => count + 1); return !value })
  }

  // Leaving focus mode fades the page out briefly, then the islands come back in.
  const [focusLeaving, setFocusLeaving] = useState(false)
  const [unfocusing, setUnfocusing] = useState(false)
  const focusTimer = useRef<ReturnType<typeof setTimeout>>(undefined)
  function leaveFocus() {
    if (!focusMode || focusLeaving) return
    setFocusLeaving(true)
    focusTimer.current = setTimeout(() => {
      setFocusLeaving(false); setFocusMode(false); setFocusOutput(false); setUnfocusing(true)
      focusTimer.current = setTimeout(() => setUnfocusing(false), 420)
      requestAnimationFrame(() => editor.current?.focus())
    }, 150)
  }
  useEffect(() => () => clearTimeout(focusTimer.current), [])
  // With a sidebar closed, the pointer at that edge of the window shows an arrow (where the sidebar's
  // close button would be) that opens it again.
  const [edge, setEdge] = useState<{ side: 'left' | 'right'; top: number } | null>(null)
  const edgeState = useRef({ left: false, right: false, blocked: false })
  edgeState.current = { left: !sidebar, right: !(rightOpen && frame.width >= 900), blocked: focusMode || overview || Boolean(maximized) || Boolean(dialog) }
  useEffect(() => {
    const move = (event: MouseEvent) => {
      const state = edgeState.current
      const bench = document.querySelector('.bench')?.getBoundingClientRect()
      const side = state.blocked || !bench || event.clientY < bench.top || event.clientY > bench.bottom ? null
        : event.clientX < 22 && state.left ? 'left' : event.clientX > innerWidth - 22 && state.right ? 'right' : null
      // Keep it while the pointer is on the arrow itself.
      if (!side && (event.target as Element | null)?.closest?.('.edge-open')) return
      setEdge(previous => side ? (previous?.side === side ? previous : { side, top: bench!.top + 25 }) : null)
    }
    const leave = () => setEdge(null)
    addEventListener('mousemove', move)
    document.documentElement.addEventListener('mouseleave', leave)
    return () => { removeEventListener('mousemove', move); document.documentElement.removeEventListener('mouseleave', leave) }
  }, [])
  function toggleFocus() {
    if (focusMode) { leaveFocus(); return }
    setFocusMode(value => !value)
    setFocusOutput(false)
    setMaximized(null)
    setOverview(false)
    requestAnimationFrame(() => editor.current?.focus())
  }

  /** Fills the window with the island that has focus (the editor by default). */
  function toggleMaximize(which?: 'editor' | 'side' | 'terminal') {
    if (maximized && (!which || which === maximized)) { setMaximized(null); requestAnimationFrame(() => editor.current?.focus()); return }
    const inside = document.activeElement?.closest('.island')
    const target = which ?? (inside?.classList.contains('drawer') ? 'terminal' : inside?.classList.contains('side') ? 'side' : 'editor')
    // Nothing is open: there is nothing to fill the window with.
    if (target === 'editor' && !tabs.length) return
    setFocusMode(false)
    setOverview(false)
    if (target === 'terminal' && !drawerOpen) showDrawer('terminal', true)
    if (target === 'side' && !sidebar) showSide(lastSide)
    setMaximized(target)
  }

  // Closing the overview plays its animation first.
  const [overviewClosing, setOverviewClosing] = useState(false)
  const closingTimer = useRef<ReturnType<typeof setTimeout>>(undefined)
  function closeOverview() {
    if (overviewClosing) return
    setOverviewClosing(true)
    closingTimer.current = setTimeout(() => { setOverview(false); setOverviewClosing(false); requestAnimationFrame(() => editor.current?.focus()) }, 170)
  }
  useEffect(() => () => clearTimeout(closingTimer.current), [])
  function openOverview() {
    setOverview(true)
    if (!desktop) { setSpaces([{ id: 'home', label: 'Home', kind: 'home' }, { id: 'current', label: workspace.name, kind: remote ? 'server' : 'project', current: true }]); return }
    void home.state().then(state => {
      const others = state.projects.filter(project => !project.missing && project.path !== workspace.root && project.lastOpened)
        .sort((a, b) => (b.lastOpened ?? 0) - (a.lastOpened ?? 0)).slice(0, 3)
      setSpaces([
        { id: 'home', label: 'Home', kind: 'home' },
        { id: 'current', label: workspace.name, kind: remote ? 'server' : 'project', current: true, preview: remote ? ['$ ssh ' + workspace.hostName, '~ $ ls'] : undefined },
        ...others.map(project => ({ id: project.path, label: project.name, kind: 'project' as const })),
      ])
    }).catch(() => setSpaces([{ id: 'home', label: 'Home', kind: 'home' }, { id: 'current', label: workspace.name, kind: 'project', current: true }]))
  }

  const islands: Islands = { side: sidebar, graph: graphOpen, drawer: drawerOpen }
  const currentLayout = focusMode ? 'focus' : layouts.find(item => item.islands && item.islands.side === islands.side && item.islands.graph === islands.graph && item.islands.drawer === islands.drawer)?.id ?? null

  function applyLayout(id: string) {
    setMaximized(null)
    if (id === 'focus') { setFocusMode(true); setOverview(false); requestAnimationFrame(() => editor.current?.focus()); return }
    const chosen = id === 'custom' ? savedLayout() : layouts.find(item => item.id === id)?.islands
    if (!chosen) return
    setFocusMode(false)
    setOverview(false)
    if (chosen.side) showSide(chosen.side); else setSidebar(null)
    setGraphOpen(chosen.graph)
    if (chosen.drawer) showDrawer(drawer); else setDrawerOpen(false)
  }

  function toggleIsland(key: string) {
    if (key === 'graph') setGraphOpen(value => !value)
    else if (key === 'terminal') { if (drawerOpen) setDrawerOpen(false); else showDrawer('terminal') }
    else if (key === 'editor' || key.startsWith('tab:') || key === 'journal') return
    else { const side = key as Side; setSidebar(value => value === side ? null : side); setLastSide(side) }
  }

  function fullscreenIsland(key: string) {
    setOverview(false)
    setFocusMode(false)
    if (key === 'journal') { setJournalOpen(true); return }
    if (key.startsWith('tab:')) { activate(key.slice(4)); toggleMaximize('editor'); return }
    if (key === 'editor') { toggleMaximize('editor'); return }
    if (key === 'terminal') { toggleMaximize('terminal'); return }
    showSide(key as Side)
    setMaximized('side')
  }

  function jumpIsland(key: string) {
    setOverview(false)
    setFocusMode(false)
    setMaximized(null)
    if (key === 'editor') { requestAnimationFrame(() => editor.current?.focus()); return }
    if (key.startsWith('tab:')) { activate(key.slice(4)); return }
    if (key === 'journal') { setJournalOpen(true); return }
    // Files and Git open fullscreen from the overview.
    if (key === 'explorer') { setFilePreview(null); setFullView('files'); return }
    if (key === 'git') { setGitPreview(null); void refreshLog(); setFullView('git'); return }
    if (key === 'terminal') { showDrawer('terminal', true); return }
    showSide(key as Side)
  }

  const allThemes = [...presets, ...settings.customThemes]
  const commands: PaletteItem[] = [
    { id: 'home', label: 'Go to Home', shortcut: mod + '+Shift+H', icon: House, action: goHome },
    { id: 'folder', label: 'Open folder', shortcut: mod + '+O', icon: FolderOpen, action: chooseFolder },
    { id: 'open-file', label: 'Open a single file', shortcut: mod + '+Shift+O', icon: FileText, action: chooseFile },
    ...(workspace.file ? [{ id: 'whole-folder', label: 'Open this file’s folder as a project', icon: FolderOpen, action: openFolderAsProject }] : []),
    ...(keepsDeleted ? [{ id: 'deleted-files', label: 'Deleted files…', icon: History, action: () => setFullView('deleted') }] : []),
    { id: 'symbols', label: 'Go to symbol in project', shortcut: mod + '+T', icon: Search, action: () => openPalette('#') },
    ...(!remote ? [
      { id: 'stash', label: 'Git: stash changes', icon: GitBranch, action: () => { void stashChanges() } },
      { id: 'stash-pop', label: 'Git: bring back the latest stash', icon: GitBranch, action: () => { void runStash('pop') } },
      { id: 'stashes', label: 'Git: stashes…', icon: GitBranch, action: () => { void showStashes() } },
      { id: 'pulls', label: 'Git: pull requests', icon: GitBranch, action: () => setFullView('pulls') },
      { id: 'graph', label: 'Git: commit graph', icon: GitBranch, action: () => setFullView('graph') },
      ...(active && !active.diff && conflicts ? [{ id: 'merge', label: 'Git: resolve conflicts in the merge editor', icon: GitBranch, action: () => { setMergeFor(active.id); setFullView('merge') } }] : []),
    ] : []),
    ...(desktop && !remote && active && !active.diff ? [{ id: 'file-history', label: 'History of this file…', icon: History, action: () => openHistory(active.path) }] : []),
    { id: 'run-config', label: 'Run configuration…', icon: Play, action: askArguments },
    { id: 'minimap', label: mapWanted ? 'Hide the minimap' : 'Show the minimap', shortcut: mod + '+Shift+Y', icon: AlignLeft, action: toggleMinimap },
    { id: 'sticky', label: settings.stickyScroll ? 'Toggle sticky header (on)' : 'Toggle sticky header (off)', icon: AlignLeft, action: () => update({ stickyScroll: !settings.stickyScroll }) },
    ...(active && !active.diff && !active.binary ? [
      { id: 'refactor', label: 'Refactor…', icon: Wand2, action: () => { void showRefactors() } },
      { id: 'extract-variable', label: 'Extract variable…', icon: Wand2, action: () => { editor.current?.refactor('extract-variable') } },
      { id: 'inline-variable', label: 'Inline variable', icon: Wand2, action: () => { editor.current?.refactor('inline-variable') } },
      ...(mode === 'Python' ? [{ id: 'extract-method', label: 'Extract function…', icon: Wand2, action: () => { editor.current?.refactor('extract-method') } }] : []),
    ] : []),
    ...(!profileWhy ? [{ id: 'profile', label: 'Profile this file (flame graph)', icon: Flame, action: () => { void startProfile() } }, { id: 'profile-memory', label: 'Profile memory of this file', icon: Flame, action: () => { setProfile(previous => previous?.data.kind === 'memory' ? null : previous); setProfileMemory(true); setDrawer('profile'); setDrawerOpen(true) } }] : []),
    ...(!testsWhy ? [
      { id: 'tests-all', label: 'Run all tests', icon: FlaskConical, action: () => runTestsFrom('all') },
      { id: 'tests-file', label: 'Run the tests in this file', icon: FlaskConical, action: () => runTestsFrom('file') },
      ...(testReport?.results.some(result => result.status === 'failed' || result.status === 'error') ? [{ id: 'tests-failed', label: 'Run failed tests', icon: FlaskConical, action: () => runTestsFrom('failed') }] : []),
    ] : []),
    { id: 'overview', label: 'Overview of everything', shortcut: mod + '+Alt+O', icon: LayoutGrid, action: openOverview },
    { id: 'focus', label: focusMode ? 'Leave focus mode' : 'Focus mode', shortcut: mod + '+.', icon: Maximize2, action: toggleFocus },
    ...(active ? [{ id: 'split', label: 'Split editor right', shortcut: mod + '+\\', icon: Columns2, action: () => splitRight() }, { id: 'split-down', label: 'Split editor down', icon: Rows2, action: () => splitRight(active, 'bottom') }] : []),
    ...(panes.length > 1 ? [{ id: 'close-pane', label: 'Close this pane', icon: X, action: () => closePane(focusedRef.current) }] : []),
    { id: 'journal', label: 'Open journal', icon: BookOpen, action: () => setJournalOpen(true) },
    { id: 'chat', label: chatOpen ? 'Hide chat' : 'Chat with the assistant', shortcut: mod + '+Shift+A', icon: BookOpen, action: toggleChat },
    ...layouts.filter(item => item.islands).map(item => ({ id: 'layout-' + item.id, label: 'Layout: ' + item.label, icon: LayoutGrid, action: () => applyLayout(item.id) })),
    { id: 'new', label: 'New file', icon: FilePlus2, action: () => newFile() },
    ...(desktop || remote ? [{ id: 'new-folder', label: 'New folder', icon: FolderPlus, action: () => newFolder() }] : []),
    { id: 'save', label: 'Save active file', shortcut: mod + '+S', icon: Files, action: () => { void saveNow(active) } },
    { id: 'save-all', label: 'Save all files', shortcut: mod + '+Shift+S', icon: Files, action: () => { void saveAllCommand() } },
    { id: 'search', label: 'Find in files', shortcut: mod + '+Shift+F', icon: Search, action: () => showSide('search') },
    ...(runnable ? [
      { id: 'run', label: 'Run active file', shortcut: mod + '+Enter', icon: Play, action: () => { void run() } },
      { id: 'run-args', label: 'Run active file with arguments…', icon: Play, action: askArguments },
      ...(!remote ? [{ id: 'build', label: mode === 'Java' ? 'Compile active file' : 'Check active file', shortcut: mod + '+Shift+Enter', icon: Hammer, action: () => { void run(true) } }] : []),
    ] : []),
    ...(doc ? [{ id: 'doc-preview', label: (docView === 'preview' ? 'Edit ' : 'Preview ') + ({ markdown: 'Markdown', text: 'text', tex: 'LaTeX', svg: 'SVG', notebook: 'notebook' } as const)[doc] + ' file', shortcut: mod + '+Shift+V', icon: Eye, action: cycleDocView }] : []),
    ...(active && !active.diff && docView !== 'preview' ? [{ id: 'code-image', label: 'Create image of selected code', icon: Camera, action: captureCode }] : []),
    ...(tabs.length > 1 ? [{ id: 'move-tab-left', label: 'Move the tab left', shortcut: mod + '+Shift+PageUp', icon: ChevronLeft, action: () => moveTab(-1) }, { id: 'move-tab-right', label: 'Move the tab right', shortcut: mod + '+Shift+PageDown', icon: ChevronRight, action: () => moveTab(1) }] : []),
    { id: 'close-saved', label: 'Close saved tabs', icon: X, action: closeSavedTabs },
    { id: 'settings', label: 'Open settings', shortcut: mod + '+,', icon: Settings2, action: () => onSettings() },
    { id: 'appearance', label: 'Customize theme…', icon: Settings2, action: () => onSettings('appearance') },
    { id: 'toggle-theme', label: 'Toggle light and dark theme', icon: theme.kind === 'dark' ? Sun : Moon, action: onToggleTheme },
    ...allThemes.map(item => ({ id: 'theme-' + item.id, label: 'Theme: ' + item.name, detail: item.kind === 'dark' ? 'Dark' : 'Light', icon: item.kind === 'dark' ? Moon : Sun, action: () => update({ theme: item.id, followSystem: false }) })),
    { id: 'wrap', label: settings.wordWrap ? 'Turn off line wrapping' : 'Turn on line wrapping', icon: WrapText, action: () => update({ wordWrap: !settings.wordWrap }) },
    { id: 'diff-layout', label: settings.diffLayout === 'split' ? 'Show diffs inline' : 'Show diffs side by side', icon: settings.diffLayout === 'split' ? Rows2 : Columns2, action: () => update({ diffLayout: settings.diffLayout === 'split' ? 'inline' : 'split' }) },
    { id: 'explorer', label: 'Show explorer', shortcut: mod + '+Shift+E', icon: Files, action: () => showSide('explorer') },
    ...(!remote ? [
      { id: 'git', label: 'Show source control', shortcut: mod + '+Shift+G', icon: GitBranch, action: () => showSide('git') },
      { id: 'git-commit', label: 'Git: Commit staged changes', icon: GitBranch, action: () => { showSide('git'); if (commit.trim()) gitAction('commit') } },
      { id: 'git-pull', label: 'Git: Pull', icon: GitBranch, action: () => gitAction('pull') },
      { id: 'git-push', label: 'Git: Push', icon: GitBranch, action: () => gitAction('push') },
      { id: 'git-fetch', label: 'Git: Fetch', icon: GitBranch, action: () => gitAction('fetch') },
      { id: 'packages', label: 'Show packages', icon: Package, action: () => showSide('packages') },
    ] : []),
    { id: 'remote', label: 'Show servers (SSH)', icon: Server, action: () => showSide('remote') },
    { id: 'add-server', label: 'Add SSH server…', icon: Server, action: () => setEditingHost(blankHost) },
    { id: 'terminal', label: 'Show terminal', shortcut: mod + '+J', icon: TerminalSquare, action: () => showDrawer('terminal', true) },
    { id: 'new-terminal', label: 'New terminal', shortcut: mod + '+Shift+`', icon: SquareTerminal, action: () => { setDrawer('terminal'); setDrawerOpen(true); remote ? remoteSession() : newSession() } },
    { id: 'output', label: 'Show process output', icon: CodeXml, action: () => showDrawer('output') },
    { id: 'notifications', label: 'Notifications', icon: BellIcon, action: () => { if (focusMode) setFocusMode(false); requestAnimationFrame(() => notices.open()) } },
    { id: 'problems', label: 'Show compiler problems', icon: CircleAlert, action: () => showDrawer('problems') },
  ]
  const drawerTabs = [
    { key: 'terminal', label: 'Terminal', glyph: TerminalSquare },
    { key: 'output', label: 'Output', glyph: CodeXml },
    { key: 'problems', label: 'Problems', glyph: CircleAlert },
    { key: 'tests', label: 'Tests', glyph: FlaskConical },
    { key: 'debug', label: 'Debug', glyph: Bug },
    { key: 'profile', label: 'Profile', glyph: Flame },
    { key: 'database', label: 'Database', glyph: DatabaseIcon },
  ] as const
  const remoteActions = {
    onTerminal: (target: SshHost) => { setDrawer('terminal'); setDrawerOpen(true); newSession(target) },
    onOpenFolder: (target: SshHost) => setRemoteHost(target),
    onEdit: (target: SshHost) => setEditingHost(target),
    onDelete: (target: SshHost) => { void ssh.remove(target.id).then(refreshServers).catch(notify.fail) },
    onTest: (target: SshHost) => { notify('Connecting to ' + target.name + '…'); void ssh.test(target.id).then(result => notify('Connected: ' + result)).catch(notify.fail) },
  }

  const sideItems = ([
    { key: 'explorer', label: 'Files', keys: 'Shift+E', glyph: Files },
    { key: 'search', label: 'Search', keys: 'Shift+F', glyph: Search },
    ...(!remote ? [{ key: 'git', label: 'Git', keys: 'Shift+G', glyph: GitBranch }, { key: 'packages', label: 'Packages', keys: 'Shift+U', glyph: Package }] : []),
    { key: 'remote', label: 'Servers', keys: 'Shift+R', glyph: Server },
  ]) as { key: Side; label: string; keys: string; glyph: typeof Files }[]
  const testCache = useRef(new Map<string, { contents: string; report: TestReport | null; tests: { line: number; id: string; name: string; status?: string }[] }>())
  const testsFor = (tab: Tab) => {
    if (tab.diff || tab.binary || !desktop || (remote && !tab.path.endsWith('.py'))) return []
    const cached = testCache.current.get(tab.id)
    if (cached && cached.contents === tab.contents && cached.report === testReport) return cached.tests
    const tests = testsIn(tab.path, tab.contents).map(test => ({ ...test, status: resultFor(testReport, tab.path, test) }))
    testCache.current.set(tab.id, { contents: tab.contents, report: testReport, tests })
    return tests
  }
  // Ctrl+click and right-click can arrive before the pane they're in has become the current one,
  // so they run on the next tick, against what is current then.
  const later = useRef({ editorMenu, goToDefinition })
  later.current = { editorMenu, goToDefinition }
  function paneProps(tab: Tab, pane: string) {
    // Only one pane can keep a tab's editor state between visits: the first pane showing it.
    const primary = panes.find(item => tabOf(item) === tab.id) === pane
    return {
      path: tab.path, text: tab.contents, memory: primary ? tab.memory : undefined, diff: tab.diff, initialLine: tab.line,
      options: focusMode ? { ...optionsFor(tab), lineNumbers: false, highlightLine: true, centerCaret: settings.focusCenter } : optionsFor(tab), diagnostics,
      handle: (handle: EditorHandle | null) => paneHandle(pane, handle),
      onFocus: () => focusPane(pane),
      onViewport: (next: { top: number; height: number; lines: number; topLine: number }) => {
        viewports.set(pane, next)
      },
      onCursor: (next: Cursor) => { if (focusedRef.current === pane) setCursor(next) },
      onBlur: () => { if (settings.autoSave === 'blur') void store(tabsRef.current.find(item => item.id === tab.id)).catch(error => { if (!waiting(error) && !notices.reported('save:' + tab.id)) saveFailed(tab, error) }) },
      onEdit: (contents: string, base: string) => edited(tab, contents, base),
      base: !tab.diff && !remote ? heads[tab.path] ?? null : null,
      check: desktop && !remote && !tab.diff && language(tab.path) === 'Python' ? (text: string) => editorSupport.checkPython(workspace.root, text, tab.path, settings.lintWithRuff) : undefined,
      onIssues: (issues: LiveIssue[]) => {
        if (focusedRef.current !== pane) return
        const path = tab.path
        setLive(previous => previous && previous.path === path && JSON.stringify(previous.issues) === JSON.stringify(issues) ? previous : { path, issues })
      },
      onContextMenu: (event: ReactMouseEvent) => {
        if (focusedRef.current === pane) { editorMenu(event); return }
        focusPane(pane)
        const { clientX, clientY } = event
        setTimeout(() => later.current.editorMenu({ clientX, clientY } as ReactMouseEvent))
      },
      onDefinition: () => { focusPane(pane); setTimeout(() => { void later.current.goToDefinition() }) },
      suggest: settings.aiComplete && !tab.diff ? suggestInline : undefined,
      breakpoints: breakpoints[tab.path] ?? [],
      onBreakpoints: (lines: number[]) => changeBreakpoints(tab.path, lines),
      breakpointKinds: Object.fromEntries((breakpoints[tab.path] ?? []).flatMap((line): [number, 'condition' | 'log'][] => { const option = breakpointOptions[tab.path + ':' + line]; return option?.log ? [[line, 'log']] : option?.condition ? [[line, 'condition']] : [] })),
      onBreakpointMenu: (line: number, event: MouseEvent) => breakpointMenu(tab.path, line, event),
      onChangeMarker: (line: number, event: MouseEvent) => changeMarkerMenu(tab, pane, line, event),
      coverage: testReport?.coverage?.[tab.path] ?? null,
      debugLine: debug?.state === 'paused' && debug.stop && debug.stop.frameFile === tab.path ? debug.stop.frameLine : null,
      blame: blame && blame.path === tab.path ? blame.lines : null,
      tests: testsFor(tab),
      onRunTest: (id: string) => { void runTests(id, tab.path.endsWith('.java') ? 'java' : 'python') },
      server: serverOf(tab),
      serverUri: toUri(workspace.root, tab.path),
      blameMode: blameColumn ? 'all' as const : settings.inlineBlame ? 'line' as const : 'off' as const,
    }
  }
  const editorProps = active && !active.binary ? paneProps(active, focused) : null
  function previewFor(kind: DocKind, tab: Tab, pane: string, split = false) {
    if (kind === 'tex') return <TexPreview memory={tab.path + '#pdf'} text={tab.contents} result={texResults[tab.path] ?? null} compiling={texBusy.includes(tab.path)}
      onJump={line => { focusPane(pane); requestAnimationFrame(() => handles.current[pane]?.jump(line)) }} />
    if (kind === 'svg') return <SvgView text={tab.contents} memory={tab.path + '#svg'} />
    if (split) return <FollowingPreview viewports={viewports} pane={pane} text={tab.contents} kind={kind} onLink={openLink}
      onJumpLine={line => { focusPane(pane); requestAnimationFrame(() => handles.current[pane]?.jump(line)) }} />
    return <Preview text={tab.contents} kind={kind} onLink={openLink} />
  }
  function paneContent(tab: Tab, pane: string) {
    if (tab.binary === 'pdf') return <PanelBoundary key={tab.id} name="PDF"><PdfView data={binaries[tab.path] ?? null} label={fileName(tab.path)} memory={tab.path} problem={unreadable[tab.path]} /></PanelBoundary>
    if (tab.binary === 'image') return <PanelBoundary key={tab.id} name="Image"><ImageView data={binaries[tab.path] ?? null} path={tab.path} problem={unreadable[tab.path]} /></PanelBoundary>
    const props = paneProps(tab, pane)
    const kind = tab.diff ? null : docKind(tab.path)
    const view = kind ? tab.view ?? defaultDocView(kind) : 'edit'
    if (kind === 'notebook' && view === 'edit' && hasConflict(tab)) return <div className="conflict-raw">
      <div className="conflict-raw-bar" role="status">This notebook has other versions waiting. Choose one before saving.
        <button type="button" onClick={() => commitTabs(previous => previous.map(item => item.id === tab.id ? { ...item, view: 'preview' } : item))}>Resolve in Notebook view</button></div>
      <div className="conflict-raw-editor"><Editor {...props} /></div>
    </div>
    if (tab.output) return <Editor {...props} diff={undefined} text={tab.diff!.after} readOnly />
    if (!kind || view === 'edit') return <Editor {...props} />
    if (kind === 'notebook') return <PanelBoundary key={tab.id + pane} name="Notebook"><Notebook text={tab.contents} path={tab.path} rootPath={workspace.root} canRun={desktop && !remote} allow={() => allowed('run ' + fileName(tab.path), 'Trust and run')}
      why={!desktop ? 'Running cells works in the Still desktop app.' : 'Running cells works for local projects for now.'} onChange={(text, base) => edited(tab, text, base)}
      tabId={tab.id} theirs={tab.theirs} registerFlush={registerFlush} onOpenOutput={text => openOutput(tab.path, text)} onResolve={resolving.has(tab.id) ? undefined : keep => { void resolveVersions(tab.id, keep) }} /></PanelBoundary>
    const share = docSplits[tab.path] ?? 0.5
    return <div className={'doc-split' + (view === 'preview' ? ' preview-only' : '')} style={view === 'split' ? { gridTemplateColumns: `minmax(0, ${share}fr) minmax(0, ${1 - share}fr)` } : undefined}>
      {view === 'split' && <div className="doc-pane"><Editor {...props} /></div>}
      <div className="doc-pane doc-pane-preview"><PanelBoundary key={tab.id} name="Preview">{previewFor(kind, tab, pane, view === 'split')}</PanelBoundary></div>
      {view === 'split' && <div className="doc-divider" style={{ left: `calc(${share * 100}% - 4px)` }} role="separator" aria-orientation="vertical" aria-label="Drag to share the space between the source and the preview"
        title="Drag to resize · double-click to split evenly" onDoubleClick={() => setDocSplits(previous => ({ ...previous, [tab.path]: 0.5 }))}
        onPointerDown={event => {
          const box = (event.currentTarget.parentElement as HTMLElement).getBoundingClientRect()
          const target = event.currentTarget
          target.setPointerCapture(event.pointerId)
          target.classList.add('is-dragging')
          const move = (next: PointerEvent) => setDocSplits(previous => ({ ...previous, [tab.path]: Math.max(0.15, Math.min(0.85, (next.clientX - box.left) / box.width)) }))
          const up = () => { target.classList.remove('is-dragging'); target.removeEventListener('pointermove', move); target.removeEventListener('pointerup', up) }
          target.addEventListener('pointermove', move)
          target.addEventListener('pointerup', up)
        }} />}
    </div>
  }
  function toggleMinimap() { if (focusMode) setFocusMap(value => !value); else update({ minimap: !settings.minimap }) }
  function renderPane(pane: string) {
    const tab = tabs.find(item => item.id === tabOf(pane))
    const many = panes.length > 1
    // The map sits beside a plain code editor (not previews, PDFs or notebooks).
    const mappable = Boolean(tab && !tab.binary && (tab.diff || !docKind(tab.path) || (tab.view ?? defaultDocView(docKind(tab.path)!)) === 'edit'))
    const mapped = mappable && mapWanted
    return <div key={pane} data-pane={pane} className={'pane' + (pane === focused ? ' is-current' : '') + (many ? ' has-head' : '')} onMouseDown={() => focusPane(pane)}>
      {many && <div className="pane-head">
        <span className="pane-name" title={tab?.path}>{tab ? fileName(tab.path) + (tab.diff && !tab.output ? tab.compare ? ' · compare' : ' · diff' : '') : 'Empty pane'}{tab && dirty(tab) && <i className="unsaved-mark" aria-label="unsaved" />}</span>
        <IconButton glyph={X} label="Close pane" onClick={event => { event.stopPropagation(); closePane(pane) }} />
      </div>}
      {tab && outsideBar(tab)}
      {/* The editor makes room at once and the map slides into it; leaving, the editor fills back in at once
          (the current line's highlight with it) and the map slides away over it. */}
      <div className={'pane-body' + (mappable && mapped ? ' with-map' : '')}>{mappable && tab && (mapped || mapLeaving) && <div className={'pane-map' + (mapped && mapEntered ? ' is-shown' : '')} aria-hidden={!mapped}>
        <Minimap path={tab.path} text={tab.diff?.after ?? tab.contents} viewports={viewports} pane={pane} onScroll={fraction => handles.current[pane]?.scrollTo(fraction)} />
        <button className="pane-map-close" onClick={event => { event.stopPropagation(); toggleMinimap() }} title={'Hide the minimap (' + mod + '+Shift+Y)'} aria-label="Hide the minimap"><Icon glyph={X} size={11} /></button>
      </div>}{tab ? paneContent(tab, pane) : <div className="pane-empty">
        <p>Drag a tab here, or choose a file.</p>
        <div className="pane-empty-list">{tabs.filter(item => !item.diff).slice(0, 8).map(item => <button key={item.id} onClick={() => placeTab(item.id, pane, 'center')}>{fileName(item.path)}<span>{parentPath(item.path)}</span></button>)}</div>
        <button className="text-btn" onClick={() => openPalette('')}>Find a file… <kbd>{mod}+P</kbd></button>
      </div>}</div>
    </div>
  }
  // On narrow windows the graph island steps aside on its own; the setting is kept for when there is room again.
  const showRight = rightOpen && frame.width >= 900
  const showChat = showRight && rightView === 'chat'
  const showGraph = false
  // The grid always has the same tracks (sidebar, editor, canvas, chat × editor, drawer); a hidden island's track
  // is 0px. Keeping the track count fixed lets the browser animate the widths, so islands slide in and out.
  const gap = frame.width <= 720 ? 12 : 20
  const rightTrack = Math.min(rightWidth, Math.max(260, frame.width * 0.4))
  const sideShown = Boolean(sidebar) && (!maximized || maximized === 'side')
  const sideTrack = sideShown ? workspaceWidth + gap : 0
  const columns = maximized === 'side' ? 'minmax(0, 1fr) 0px 0px 0px'
    : [sideTrack + 'px', 'minmax(0, 1fr)', (showRight && !maximized ? rightTrack + gap : 0) + 'px', '0px'].join(' ')
  const rows = maximized === 'terminal' ? '0px minmax(0, 1fr)' : 'minmax(0, 1fr) ' + (drawerOpen && !maximized ? actualDrawerHeight + gap : 0) + 'px'
  const sideMounted = usePresence(Boolean(sidebar))
  const rightMounted = usePresence(showRight)
  const shownSide: Side = sidebar ?? lastSide
  const drawerMounted = usePresence(drawerOpen)
  const idleShown = usePresence(idle, 520)
  const marks = active ? edits[active.path] ?? [] : []
  // Re-measured when the order changes too (a restored or dragged tab moves the active one).
  const tabSlider = useSlider(selected + '|' + tabs.map(tab => tab.id).join('|') + sidebar + graphOpen + focusMode)
  const hints = useMemo(() => tabHints(tabs.map(tab => tab.path)), [tabs.map(tab => tab.path).join('|')])
  const tabNote = (tab: Tab) => tab.diff && !tab.output ? tab.compare ? ' · compare' : tab.staged ? ' · staged' : ' · diff' : ''
  useGlide(tabSlider.ref, tabs.map(tab => tab.id).join('|') + '\n' + selected + [...hints.values()].join('|'))
  const tabsOver = useTabOverflow(tabSlider.ref, selected, tabs.map(tab => tab.id).join('|'))
  const showOpenTabs = (from: HTMLElement) => setMenu({ x: 0, y: 0, items: [], panel: onClose => <OpenTabs from={from} selected={selected} tabs={tabs.map(tab => ({ id: tab.id, path: tab.path, note: tabNote(tab), unsaved: dirty(tab) }))}
    onPick={id => { activate(id); requestAnimationFrame(() => editor.current?.focus()) }} onCloseSaved={closeSavedTabs} onClose={onClose} /> })
  const drawerIndex = drawerTabs.findIndex(item => item.key === drawer)
  const sessionTabs = drawer === 'terminal' ? sessions : []
  const sessionLabel = (session: TerminalSession) => !session.exited && programs[session.id] || session.label
  const drawerRow = useDrawerFit(drawerIndex, drawerOpen + '|' + drawerMounted + '|' + drawer + '|' + sessionTabs.map(sessionLabel).join('|') + '|' + Math.min(problems.length, 99) + '|' + maximized + focusMode)
  const drawerShown = drawerRow.fit.tabs ? fittingTabs([...drawerTabs], Math.min(drawerRow.fit.tabs, drawerTabs.length), drawerIndex) : []
  const drawerSlider = useSlider(drawer + drawerOpen + sidebar + drawerShown.length)
  /** A menu whose lower edge is just above its button. */
  function menuAbove(from: HTMLElement, items: MenuEntry[]) {
    const box = from.getBoundingClientRect()
    setMenu({ x: box.left, y: box.top - 8 - items.reduce((sum, item) => sum + (item === 'separator' ? 11 : 28), 12), items, from, width: 200 })
  }
  const drawerItems = (list: readonly (typeof drawerTabs)[number][]): MenuEntry[] => list.map(item => ({ label: item.label + (item.key === 'problems' && problems.length ? ' (' + Math.min(99, problems.length) + ')' : ''), icon: item.key === drawer ? undefined : item.glyph, checked: item.key === drawer || undefined, action: () => showDrawer(item.key, true) }))
  const sessionMenu = (from: HTMLElement) => menuAbove(from, [
    ...sessions.map(session => ({ label: sessionLabel(session), checked: session.id === activeSession, action: () => { setActiveSession(session.id); requestAnimationFrame(() => terminal.current?.focus()) } })), 'separator',
    { label: 'New terminal', icon: Plus, action: () => { if (remote) remoteSession(); else newSession() } },
    { label: 'Close this terminal', icon: X, action: () => { void endSession(activeSession) } },
  ])
  const projectEntries = journalEntries.filter(entry => entry.root === workspace.root).slice(-5).reverse()
  // The open files in colour, for the overview. Only while it's open: colouring them all takes far too long to
  // do on each keystroke. Lines are drawn up to 1,000 characters, far past a card's edge.
  const cardCode = useMemo(() => new Map(!overview ? [] : tabs.map(tab => [tab.id,
    highlightToHtml((tab.diff ? tab.diff.after : tab.contents).split('\n', 34).join('\n'), tab.path.split('.').at(-1) ?? '', 1000)])), [overview, tabs])
  const excerpt = (text: string, count: number) => <pre>{text.split('\n').slice(0, count).join('\n')}</pre>
  const cards: OverviewCard[] = !overview ? [] : [
    // Every open file is a window, the one you're in first and larger.
    ...[...tabs].sort((a, b) => Number(b.id === selected) - Number(a.id === selected)).map(tab => ({
      key: 'tab:' + tab.id, kind: 'file' as const, title: fileName(tab.path) + (tab.diff && !tab.output ? tab.compare ? ' · compare' : ' · diff' : ''), note: tab.id === selected ? 'editing' : dirty(tab) ? 'unsaved' : parentPath(tab.path),
      wide: tab.id === selected, current: tab.id === selected, code: cardCode.get(tab.id) ?? '', body: null,
    })),
    ...(!tabs.length ? [{ key: 'editor', title: 'Editor', note: 'no file open', full: false, wide: true, current: true, body: <span className="ov-list"><span>Open a file with {mod}+P</span></span> }] : []),
    { key: 'explorer', kind: 'tool', title: 'Files', note: maximized === 'side' && sidebar === 'explorer' ? 'fullscreen' : undefined, full: false, body: <span className="ov-list">{(directories[''] ?? []).slice(0, 7).map(entry => <span key={entry.path}>{entry.name}{entry.directory ? '/' : ''}</span>)}</span> },
    remote
      ? { key: 'remote', kind: 'tool', title: 'Servers', full: false, body: <span className="ov-list"><span>{workspace.hostName}</span><span>{workspace.root}</span></span> }
      : { key: 'git', kind: 'tool', title: 'Git', note: status.branch ?? undefined, full: false, body: <span className="ov-list"><span>{status.changes.length} {status.changes.length === 1 ? 'change' : 'changes'}</span>{status.changes.slice(0, 5).map(change => <span key={change.path}>{change.worktree === '?' ? 'new' : 'changed'} · {fileName(change.path)}</span>)}</span> },
    { key: 'terminal', kind: 'tool', title: 'Terminal', hidden: !drawerOpen, body: excerpt(output.map(entry => entry.text).join('\n').split('\n').filter(Boolean).slice(-5).join('\n') || (sessions.length ? sessions.length + (sessions.length === 1 ? ' session open' : ' sessions open') : 'No output yet'), 5) },
    { key: 'journal', kind: 'tool', title: 'Journal', full: false, body: <span className="ov-list">{projectEntries.length ? projectEntries.map(entry => <span key={entry.id}>{clock(entry.time)} {entry.text}</span>) : <span>Nothing noted yet</span>}</span> },
  ]
  const openTab = (path: string) => tabsRef.current.find(tab => tab.path === path && !tab.diff && !tab.binary)
  /** Puts text from the assistant in an open tab, as a change one Ctrl+Z undoes. Only one editor's
   *  history gets it (the pane in use, if it shows the file); other panes follow the tab's text. */
  function putInTab(tab: Tab, contents: string, changes: Partial<Tab> = {}) {
    if (contents !== tab.contents) {
      const change = { from: tab.contents, to: contents }
      const shown = [handles.current[focusedRef.current], ...Object.values(handles.current)].find(handle => handle?.file === tab.path)
      if (shown) shown.applyOutside(change)
      else if (tab.memory) rememberOutside(tab.memory, change)
    }
    commitTabs(previous => previous.map(item => item.id === tab.id ? nextTab(item, { ...changes, contents }) : item))
  }
  /** After the assistant's change from `before` to `after` reached the disk (now `disk`): an open tab gets
   *  it too, beside anything typed meanwhile. If the same lines changed, the person's text stays. */
  function agentSaved(path: string, before: string, after: string, disk: string, sensitive: boolean) {
    const tab = openTab(path)
    if (!tab) return
    const contents = rebaseEdit(before, after, tab.contents)
    putInTab(tab, contents ?? tab.contents, { saved: disk, everSensitive: sensitive })
    if (contents === null) notify('The assistant saved ' + fileName(path) + ' while you were changing the same lines. Your version is still in the editor, unsaved.')
  }
  /** After the assistant saved a file: the journal, the file tree and Git. */
  function agentWrote(path: string, previous: string, contents: string) {
    const { added, removed } = lineChanges(previous, contents)
    if (record && !workspace.sample) journal.add({ kind: 'edit', project: workspace.name, root: workspace.root, path, text: 'Agent edited ' + fileName(path), detail: '+' + added + ' −' + removed, added, removed })
    void refreshFiles(); void refreshGit()
  }
  async function agentSave(path: string, contents: string, previous: string | null) {
    if (agent) return agent.write(path, contents, previous)
    const exists = await fs.read(path).then(() => true, () => false)
    if (!exists && previous) throw new Error('The file was deleted on disk, so it wasn’t saved.')
    if (!exists) await fs.create(path)
    await fs.save(path, contents, previous ?? '')
  }
  /** One save of a file at a time: this waits for one that's running, and the next waits for this. */
  async function oneSave<T>(path: string, save: () => Promise<T>) {
    while (saving.current.has(path)) await saving.current.get(path)!.catch(() => {})
    const task = save()
    const settled = task.then(() => {}, () => {})
    saving.current.set(path, settled)
    try { return await task } finally { if (saving.current.get(path) === settled) saving.current.delete(path) }
  }
  /** The assistant leaves a file alone while the person has a choice to make about it. */
  function refuseWhileWaiting(tab: Tab) {
    if (hasConflict(tab) || tab.gone) throw new Error(tab.path + (tab.gone ? ' was deleted' : ' changed') + ' outside Still, and the person hasn’t decided what to do with it yet, so nothing was applied.')
  }
  /** The assistant's approved change from `before` to `after`. The person may have typed, saved or closed
   *  the file since it was worked out, so the change is made to the file as it is now. The disk gets
   *  only the assistant's change: the person's own unsaved edits stay in the tab, unsaved. */
  async function agentEdit(path: string, before: string, after: string): Promise<'saved' | 'unsaved'> {
    if (!openTab(path)) {
      const disk = await (agent ? agent.read(path) : fs.read(path)).then(normalize, () => '')
      if (disk !== normalize(before) && !openTab(path)) throw new Error(path + ' changed while this edit was waiting, so nothing was applied. Read the file again.')
    }
    const tab = openTab(path)
    if (tab) refuseWhileWaiting(tab)
    if (!tab) {
      await agentSave(path, after, before)
      agentSaved(path, before, after, after, false)
      agentWrote(path, before, after)
      return 'saved'
    }
    const contents = rebaseEdit(before, after, tab.contents)
    if (contents === null) throw new Error('The person changed the same lines of ' + path + ' while this edit was waiting, so nothing was applied. Read the file again.')
    const disk = rebaseEdit(before, after, tab.saved)
    if (disk === null) {
      putInTab(tab, contents)
      notify('The assistant’s change to ' + fileName(path) + ' builds on your unsaved edits, so it’s in the editor but not saved yet.')
      return 'unsaved'
    }
    await agentSave(path, disk, tab.saved)
    // More may have been typed during the save.
    agentSaved(path, tab.contents, contents, disk, false)
    agentWrote(path, tab.saved, disk)
    return 'saved'
  }
  // The browser preview has no Rust: approved operations are kept here (its files are only samples).
  const previewOps = useRef(new Map<string, () => Promise<{ contents?: string | null }>>())
  // What each approved change to a protected file will do, to check it still fits the open tab.
  const plannedOps = useRef(new Map<string, { path: string; before: string; after: string }>())
  const agentHost: Omit<AgentHost, 'approve'> = {
    root: workspace.root,
    remote,
    activeFile: active && !active.diff ? { path: active.path, text: active.contents, selection: editor.current?.selection() || undefined, everSensitive: active.everSensitive !== false } : undefined,
    listFiles: async () => {
      if (agent) return agent.list()
      const { files, more } = await everyFile(fs)
      return { files: files.filter(path => !stillFileHint(path)), more }
    },
    check: async path => ({ sensitive: await markIfSensitive(path) }),
    read: async path => {
      // An open tab's unsaved text is used only if the tab has never been judged sensitive.
      const open = tabsRef.current.find(tab => tab.path === path && !tab.diff)
      if (open && open.everSensitive === false) return open.contents
      return agent ? agent.read(path) : fs.read(path)
    },
    search: async query => {
      if (!agent) {
        const result = await fs.search(query, { regex: false, caseSensitive: false, wholeWord: false })
        const matches = result.matches.filter(match => !sensitiveHint(match.path))
        return matches.length ? matches.slice(0, 200).map(match => `${match.path}:${match.line}: ${match.preview.trim()}`).join('\n') : 'No matches.'
      }
      const result = await agent.search(query)
      if (!result.matches.length) return 'No matches.'
      return result.matches.slice(0, 200).map(match => `${match.path}:${match.line}: ${match.preview.trim()}`).join('\n') + (result.truncated || result.matches.length > 200 ? '\n… more matches not shown' : '')
    },
    write: async (path, contents, before) => {
      if (isNotebookPath(path)) {
        const previous = tabsRef.current.find(tab => tab.path === path && !tab.diff)?.saved ?? before
        await agentSave(path, contents, previous)
        // A notebook with unsaved work keeps it; the assistant's text becomes a version to choose from.
        takeExternal(path, contents, 'agent', false)
        agentWrote(path, previous, contents)
        return 'saved'
      }
      return oneSave(path, () => agentEdit(path, before, normalize(contents)))
    },
    prepare: async (op, path, payload) => {
      if (agent) {
        const prepared = await agent.prepare(op, path, payload ?? null)
        if (prepared.id && prepared.after !== null) plannedOps.current.set(prepared.id, { path, before: prepared.before ?? '', after: prepared.after })
        return prepared
      }
      const before = await fs.read(path).catch(() => null)
      let after: string | null = op === 'write' ? payload?.contents ?? '' : null
      let status: 'ready' | 'not_found' | 'ambiguous' = 'ready'
      if (op === 'edit') {
        const count = before && payload?.oldText ? before.split(payload.oldText).length - 1 : 0
        status = count === 1 ? 'ready' : count > 1 ? 'ambiguous' : 'not_found'
        if (status === 'ready' && before !== null) after = before.replace(payload!.oldText!, () => payload!.newText ?? '')
      }
      if (op !== 'read' && status !== 'ready') return { id: null, status, before, after: null, sensitive: true }
      const id = crypto.randomUUID()
      previewOps.current.set(id, async () => {
        if (op === 'read') return { contents: before ?? '' }
        if (before === null) await fs.create(path)
        await fs.save(path, after ?? '', before ?? '')
        return {}
      })
      if (after !== null) plannedOps.current.set(id, { path, before: before ?? '', after })
      return { id, status, before: op === 'read' ? null : before ?? '', after: op === 'read' ? null : after, sensitive: true }
    },
    commit: async id => {
      const planned = plannedOps.current.get(id)
      plannedOps.current.delete(id)
      const run = async () => {
        if (agent) return agent.commit(id)
        const operation = previewOps.current.get(id)
        previewOps.current.delete(id)
        if (!operation) throw new Error('This approval is no longer valid.')
        return operation()
      }
      if (!planned || isNotebookPath(planned.path)) return run()
      const { path, before, after } = planned
      return oneSave(path, async () => {
        const open = openTab(path)
        try { if (open) refuseWhileWaiting(open) } catch (error) { await agentHost.drop(id).catch(() => {}); throw error }
        if (open && rebaseEdit(before, after, open.contents) === null) {
          await agentHost.drop(id).catch(() => {})
          throw new Error('You changed the same lines while this was waiting, so nothing was applied.')
        }
        const done = await run()
        agentSaved(path, before, after, normalize(after), true)
        return done
      })
    },
    drop: async id => { plannedOps.current.delete(id); if (agent) await agent.drop(id); else previewOps.current.delete(id) },
    wrote: (path, before, after) => {
      // Other files' tabs were updated with the save itself (commit).
      if (isNotebookPath(path)) takeExternal(path, after, 'agent', true)
      agentWrote(path, before, after)
    },
    run: async (command, signal) => {
      if (!desktop) return 'Commands run in the Still desktop app.'
      if (!await allowed('run this command', 'Trust and run')) throw new Error('This folder is restricted, so the command didn\u2019t run.')
      if (signal?.aborted) throw new Error('stopped')
      const stopId = crypto.randomUUID()
      const work: Promise<string | { code: number | null; stdout: string; stderr: string; timed_out: boolean }> = remote
        ? invoke('ssh_command', { id: workspace.remote, root: workspace.root, commandLine: command, stopId })
        : invoke('ai_run_command', { rootPath: workspace.root, commandLine: command, timeoutSecs: 180, id: stopId })
      const stop = () => { void (remote ? invoke('ssh_stop_command', { id: workspace.remote, stopId }) : invoke('ai_stop_command', { id: stopId })).catch(notify.fail) }
      const result = await untilStopped(work, signal, stop)
      if (typeof result === 'string') return result
      return [result.stdout && 'stdout:\n' + result.stdout, result.stderr && 'stderr:\n' + result.stderr, result.timed_out ? 'Stopped after 3 minutes.' : 'exit code ' + result.code].filter(Boolean).join('\n')
    },
    open: (path, line) => jumpTo({ path, line: line ?? 1 }),
  }
  const clearAgentOps = () => { plannedOps.current.clear(); if (agent) void agent.clear().catch(() => {}); else previewOps.current.clear() }

  const debugButton = runnable && active && mode === 'Python' && !remote && desktop && <IconButton glyph={Bug} className={'debug-btn' + (debug ? ' is-on' : '')} label={debug ? 'Debugging · Shift+F5 stops' : 'Debug (F5)'} disabled={Boolean(job) && !debug} onClick={() => { if (debug) debugCommand('stop'); else void startDebug() }} />
  const runButton = runnable && active && <RunButton running={job?.kind === 'run'} last={lastRun} title={'Run ' + (remote ? 'on ' + workspace.hostName + ' ' : '') + '(' + mod + '+Enter). Right-click for arguments.'} disabled={Boolean(job) || runningRequest || !jobReady}
    onClick={() => { void run() }} onContextMenu={event => { event.preventDefault(); askArguments() }} />

  return <div onContextMenu={readingMenu} className={'app bench-app' + (focusMode ? ' is-focus' : '') + (settings.centerCode && !sidebar ? ' code-centered' : '') + (focusLeaving ? ' focus-leaving' : '') + (settings.autoHideTopBar ? ' top-autohide' : '') + (idleShown && !idle ? ' is-waking' : '')} style={{ '--side-span': workspaceWidth + gap + 'px' } as React.CSSProperties}>
    <TitleBar onError={notify.fail} autoHide={settings.autoHideTopBar} onClose={desktop ? () => { void getCurrentWindow().close().catch(notify.fail) } : undefined}
      left={focusMode
        ? <span className="focus-path">{workspace.name}{active && active.path.split('/').map((part, index, all) => <span key={index}><i>/</i>{index === all.length - 1 ? <b>{part}</b> : part}</span>)}</span>
        : <>
          <button className={'brand' + (menu?.items === mainMenuItems.current ? ' is-open' : '')} onClick={event => { void openMainMenu(event.currentTarget) }} title="Menu" aria-haspopup="menu"><StillMark /><span className="brand-word" aria-label="Still"><i aria-hidden="true">[</i>still<i aria-hidden="true">]</i></span></button>
          <span className="chrome-slash">/</span>
          <button className="chrome-project" onClick={event => {
            const box = event.currentTarget.getBoundingClientRect()
            setMenu({ x: box.left, y: box.bottom + 4, items: [
              { label: 'Go to Home', icon: House, shortcut: mod + '+Shift+H', action: goHome },
              { label: 'Open another folder…', icon: FolderOpen, shortcut: mod + '+O', action: chooseFolder },
              ...(desktop && !remote ? [{ label: 'Reveal in file manager', icon: FolderSearch, action: () => { void home.reveal(workspace.root).catch(notify.fail) } }] : []),
              { label: 'Copy path', icon: Copy, action: () => copyText(workspace.root) },
              'separator',
              { label: 'Journal', icon: BookOpen, action: () => setJournalOpen(true) },
            ] })
          }} title={remote ? workspace.hostName + ':' + workspace.root : workspace.root}>
            {remote && <Icon glyph={Server} size={12} />}{workspace.name}
          </button>
        </>}
      right={focusMode
        ? <button className="quiet-link" onClick={() => setFocusMode(false)}>Esc to show everything</button>
        : <>
          <nav className="layout-toggles" aria-label="Show or hide parts of the window">
            <button aria-pressed={Boolean(sidebar)} className={sidebar ? 'is-on' : ''} onClick={() => { if (focusMode) setFocusMode(false); setSidebar(value => value ? null : lastSide) }}
              data-tip={(sidebar ? 'Hide' : 'Show') + ' sidebar · ' + mod + '+B'} aria-label="Sidebar"><LayoutIcon part="left" on={Boolean(sidebar)} />{status.changes.length > 0 && !remote && !sidebar && <i className="toggle-dot" />}</button>
            <button aria-pressed={drawerOpen} className={drawerOpen ? 'is-on' : ''} onClick={() => drawerOpen ? setDrawerOpen(false) : showDrawer('terminal', true)}
              data-tip={(drawerOpen ? 'Hide' : 'Show') + ' terminal and output · ' + mod + '+J'} aria-label="Terminal"><LayoutIcon part="bottom" on={drawerOpen} /></button>
            <button aria-pressed={showRight} className={showRight ? 'is-on' : ''} onClick={() => { if (focusMode) setFocusMode(false); setRightOpen(value => !value) }}
              data-tip={(showRight ? 'Hide' : 'Show') + ' the assistant'} aria-label="Right bar"><LayoutIcon part="right" on={showRight} /></button>
            <span className="nav-rule" />
            <button onClick={toggleFocus} data-tip={'Focus: only the code · ' + mod + '+.'} aria-label="Focus"><LayoutIcon part="focus" on={false} /></button>
            <button onClick={openOverview} data-tip={'Overview · ' + mod + '+Alt+O'} aria-label="Overview"><LayoutIcon part="overview" on={false} /></button>
          </nav>
          <IconButton glyph={Settings2} label={'Settings (' + mod + '+,)'} onClick={() => onSettings()} />
          {remote ? <span className="chrome-branch"><Icon glyph={Server} size={12} />{workspace.hostName}</span>
            : status.branch ? <button className="chrome-branch" onClick={event => { void branchMenu(event) }} title="Switch branch">{status.branch}</button> : null}
          {debugButton}
          {runButton}
        </>} />

    {focusMode && active && <div className="focus-ghost" aria-hidden="true">{fileName(active.path)}</div>}
    {focusMode && active && !active.diff && <aside className="focus-edits" aria-label="Edits this session">
      <span>Edits</span>
      <div className="focus-track">
        {marks.map((mark, index) => {
          const first = marks[0].time, span = Math.max(60000, Date.now() - first)
          return <button key={index} className={index === marks.length - 1 ? 'is-last' : ''} style={{ top: ((mark.time - first) / span) * 100 + '%' }}
            title={clock(mark.time) + ' · line ' + mark.line} aria-label={'Edit at ' + clock(mark.time) + ', line ' + mark.line} onClick={() => editor.current?.jump(mark.line)} />
        })}
      </div>
    </aside>}

    {edge && <button className={'edge-open is-' + edge.side} style={{ top: edge.top }} onClick={() => { if (edge.side === 'left') showSide(lastSide); else setRightOpen(true); setEdge(null) }}
      aria-label={edge.side === 'left' ? 'Show the sidebar (' + mod + '+B)' : 'Show the right bar'} title={edge.side === 'left' ? 'Show the sidebar (' + mod + '+B)' : 'Show the right bar'}>
      <Icon glyph={edge.side === 'left' ? ChevronRight : ChevronLeft} size={14} />
    </button>}
    <div className={'bench' + (resizing ? ' is-resizing' : '') + (unfocusing ? ' is-unfocusing' : '') + (maximized ? ' max-' + maximized : '') + (focusMode && focusOutput ? ' with-output' : '') + (maximized === 'editor' || (!sidebar && !showGraph && !drawerOpen && !showChat) ? ' solo' : '')} style={{ gridTemplateColumns: focusMode ? undefined : columns, gridTemplateRows: focusMode ? undefined : rows }}>
      <div className={'slot slot-side' + (sideShown ? ' is-open' : '')} aria-hidden={!sideShown || undefined}>
      {sideMounted && <aside className="island side tall" style={{ width: maximized === 'side' ? undefined : workspaceWidth }} aria-label={sideItems.find(item => item.key === shownSide)?.label + ' island'} inert={!sideShown || undefined}>
        <nav className="side-views">
          <div className="side-tabs" role="tablist" aria-label="Sidebar views" onKeyDown={event => { tabKeys(event) }}>{sideItems.map((item, index) => <button key={item.key} type="button" role="tab" tabIndex={tabStop(shownSide === item.key, index, sideItems.some(other => other.key === shownSide))} aria-selected={shownSide === item.key} className={shownSide === item.key ? 'is-active' : ''}
            onClick={() => showSide(item.key)} data-tip={item.label + ' · ' + mod + '+' + item.keys} aria-label={item.label + (item.key === 'git' && status.changes.length > 0 ? ', ' + Math.min(status.changes.length, 99) + ' changed' : '')}>
            <Icon glyph={item.glyph} size={14} />{item.key === 'git' && status.changes.length > 0 && <span className="nav-count">{Math.min(status.changes.length, 99)}</span>}
          </button>)}</div>
          <IconButton glyph={X} label={'Hide the sidebar (' + mod + '+B)'} onClick={() => setSidebar(null)} className="side-close" />
        </nav>
        <div className="side-body" key={'side-' + shownSide}>
        <PanelBoundary name={sideItems.find(item => item.key === shownSide)?.label ?? 'side'}>
        {shownSide === 'explorer' && <Explorer workspace={workspace} directories={shownDirectories} expanded={expanded} active={active?.path} coverage={coveragePercents} changes={status} symbols={symbols}
          onOpen={path => { void openFile(path) }} onExpand={toggleFolder} onNew={() => newFile()} onNewFolder={() => newFolder()} onWorkspace={chooseFolder}
          onRefresh={refreshExplorer} onJump={line => editor.current?.jump(line)} onContext={explorerMenu} onKey={explorerKey}
          onMove={(entry, folder) => { void moveEntry(entry, (folder ? folder + '/' : '') + entry.name) }} onEditorDrag={treeDrag} onEditorDrop={treeDrop} />}
        {shownSide === 'search' && <SearchPanel search={fs.search} remote={remote} focusKey={searchFocus} seed={searchSeed} onClear={() => setSearchSeed(null)} onOpen={(path, line, column, length) => jumpTo({ path, line, column, length })} />}
        {shownSide === 'git' && <SourceControl status={status} busy={Boolean(job) || gitBusy} error={gitError} commit={commit} committed={committed} log={log} onCommitText={setCommit}
          onDiff={(change, index) => { void openDiff(change, index) }} onContext={(event, change, index) => gitRowMenu(event, change, index, () => { void openDiff(change, index) })} onStage={(change, index) => { void updateStage(change, index) }} onAction={gitAction}
          onStageAll={unstage => { void stageAll(unstage) }} onDiscard={discard} onBranch={event => { void branchMenu(event) }}
          onInit={() => { void api.gitInit(workspace.root).then(() => refreshGit()).catch(notify.fail) }} onRefresh={() => { void refreshLog(); return refreshGit() }} onGraph={() => setFullView('graph')} rootPath={remote ? undefined : workspace.root} />}
        {shownSide === 'packages' && <PackagesPanel key={workspace.root} state={packageState} busy={Boolean(job)} onOpen={path => { void openFile(path) }}
          onSearch={api.search} onAction={packageAction} onRefresh={() => refreshPackages()} />}
        {shownSide === 'remote' && <RemotePanel overview={servers} onRefresh={refreshServers} {...remoteActions}
          hostId={workspace.remote ?? null} onOpenUrl={openLink} notify={notify}
          onMenu={(event, items) => setMenu({ x: event.clientX, y: event.clientY, items })} />}
        </PanelBoundary>
        </div>
        <SplitGrip vertical value={workspaceWidth} min={180} max={sideMax} change={setSideWidth} onActive={setResizing} />
      </aside>}
      </div>

      <main className="island main">
        <div className="tab-strip" onDoubleClick={event => { if (event.target === event.currentTarget || (event.target as Element).classList.contains('tab-scroll')) toggleMaximize('editor') }}>
          <div className="tab-scroll" ref={tabSlider.ref}
            onWheel={event => { if (!event.deltaX && !event.shiftKey) event.currentTarget.scrollLeft += event.deltaY }}>
            <div className="tab-list" role="tablist" aria-label="Open files" onKeyDown={event => { if (tabKeys(event)) stayInTabs.current = true }}>
            {tabs.map((tab, index) => <div key={tab.id} className={'tab' + (tab.id === selected ? ' is-active' : '') + (tab.gone ? ' is-gone' : '') + (tabDrag?.tab === tab.id ? ' is-dragging' : '') + (shownTabs.includes(tab) && tab.id !== selected ? ' is-shown' : '')} data-slide={tab.id === selected ? '' : undefined} data-glide={tab.id}
              onPointerDown={event => tabPointerDown(event, tab)}
              onAuxClick={event => { if (event.button === 1) closeTab(tab) }}
              onContextMenu={event => { event.preventDefault(); openTabMenu(event, tab) }}>
              <button role="tab" type="button" id={'file-tab-' + index} aria-controls="editor-panel" aria-selected={tab.id === selected} tabIndex={tabStop(tab.id === selected, index, Boolean(active))} aria-keyshortcuts="Delete" className="tab-select"
                aria-label={dirty(tab) ? [fileName(tab.path) + tabNote(tab), hints.get(tab.path)].filter(Boolean).join(' ') + ', unsaved' : undefined}
                title={tab.path} onClick={() => { if (!suppressTabClick.current) activate(tab.id) }}
                onKeyDown={event => {
                  if (event.key === 'F2' && !tab.diff && !tab.gone) { event.preventDefault(); renameEntry({ path: tab.path, name: fileName(tab.path), directory: false }); return }
                  if (event.key === 'Delete') { event.preventDefault(); closeTab(tab, true) }
                }}>
                {tab.diff && !tab.output && <Icon glyph={GitCompareArrows} size={13} />}
                <span>{fileName(tab.path)}{tabNote(tab)}</span>{hints.has(tab.path) && <small className="tab-hint">{hints.get(tab.path)}</small>}
              </button>
              {dirty(tab)
                // Unsaved: a small square that turns into the close X on hover (styles.css). Same safe close.
                ? <button type="button" aria-hidden="true" tabIndex={-1} className="icon-btn tab-close dirty" title={'Unsaved. Close ' + fileName(tab.path)} aria-label={'Unsaved. Close ' + fileName(tab.path)} onClick={() => closeTab(tab)}>
                    <i className="unsaved-mark tab-dot" /><Icon glyph={X} size={12} className="tab-x" />
                  </button>
                : <IconButton glyph={X} className="tab-close" aria-hidden="true" tabIndex={-1} label={'Close ' + fileName(tab.path)} size={12} onClick={() => closeTab(tab)} />}
            </div>)}
            </div>
            {tabSlider.bar}
            <IconButton glyph={Plus} className="tab-add" label="Find and open a file" onClick={() => openPalette('')} />
          </div>
          {tabsOver && <button type="button" className="more-btn tab-more" aria-haspopup="dialog" aria-label={'All ' + tabs.length + ' open tabs'} title="All open tabs" onClick={event => showOpenTabs(event.currentTarget)}>{tabs.length}<Icon glyph={ChevronDown} size={12} /></button>}
          {active && <div className="tab-tools">
            {!active.diff && conflicts > 0 && <button className="text-btn merge-open" onClick={() => { setMergeFor(active.id); setFullView('merge') }} title="Resolve the conflicts side by side: yours, the result, and the incoming version">Merge editor</button>}
            {remote && <span className="crumb-host" title={workspace.hostName + ':' + workspace.root + '/' + active.path}><Icon glyph={Server} size={12} />{workspace.hostName}</span>}
            {currentSymbol && !active.diff && <button className="crumb-symbol" onClick={() => editor.current?.jump(currentSymbol.line)} title="Jump to the start of this symbol">{currentSymbol.name}</button>}
            {active.diff && !active.compare && !active.output && <span className="crumb-symbol">{active.staged ? 'Staged changes' : 'Working tree'}</span>}
            {!active.diff && (cursor.selected ?? 0) > 0 && docView !== 'preview' && <IconButton glyph={Camera} label="Create image of selected code" onClick={captureCode} />}
            {doc && <div className="doc-switch" role="radiogroup" aria-label="Document view">
              <IconButton glyph={PenLine} label="Edit" role="radio" aria-checked={docView === 'edit'} className={docView === 'edit' ? 'is-on' : ''} onClick={() => setDocView('edit')} />
              <IconButton glyph={Columns2} label="Edit and preview side by side" role="radio" aria-checked={docView === 'split'} className={docView === 'split' ? 'is-on' : ''} onClick={() => setDocView('split')} />
              <IconButton glyph={Eye} label={'Preview (' + mod + '+Shift+V)'} role="radio" aria-checked={docView === 'preview'} className={docView === 'preview' ? 'is-on' : ''} onClick={() => setDocView('preview')} />
            </div>}
            {active.diff && !active.output && <IconButton glyph={settings.diffLayout === 'split' ? Rows2 : Columns2} label={settings.diffLayout === 'split' ? 'Show inline diff' : 'Show side-by-side diff'}
              onClick={() => update({ diffLayout: settings.diffLayout === 'split' ? 'inline' : 'split' })} />}
            {runnable && runArgs[active.path] && <span className="run-args" title="Program arguments">{runArgs[active.path]}</span>}
            {runnable && !remote && <IconButton glyph={Hammer} label={(mode === 'Java' ? 'Compile' : 'Check') + ' active file (' + mod + '+Shift+Enter)'} disabled={Boolean(job) || runningRequest || !jobReady} onClick={() => { void run(true) }} />}
            {active.diff && !active.output && <IconButton glyph={Files} label="Open working file" onClick={() => { void openFile(active.path) }} />}
          </div>}
          {(tabs.length > 0 || maximized === 'editor') && <MaximizeButton maximized={maximized === 'editor'} className="tab-max" label={(maximized === 'editor' ? 'Restore' : 'Fullscreen') + ' (' + mod + '+Shift+M)'} onClick={() => toggleMaximize('editor')} />}
        </div>

        <section className="editor-wrap" id="editor-panel" role="tabpanel" aria-labelledby={active ? 'file-tab-' + tabs.indexOf(active) : undefined}>
          {tabDrag && <div className="tab-drag-layer" aria-hidden="true">
            {tabDrag.target?.kind === 'pane' && <div className="drop-preview" style={{ left: tabDrag.target.box.left, top: tabDrag.target.box.top, width: tabDrag.target.box.width, height: tabDrag.target.box.height }}>
              <i style={zoneBox(tabDrag.target.zone)} />
            </div>}
            {tabDrag.target?.kind === 'strip' && !tabDrag.target.lifted && <div className="drop-caret" style={{ left: tabDrag.target.left - 1, top: tabDrag.target.top, height: tabDrag.target.height }} />}
            {!(tabDrag.target?.kind === 'strip' && tabDrag.target.lifted) && <div className="tab-ghost" style={{ transform: `translate(${tabDrag.x + 14}px, ${tabDrag.y + 12}px)` }}>{fileName(tabs.find(tab => tab.id === tabDrag.tab)?.path ?? '')}</div>}
          </div>}
          {fileDrag && <div className="tab-drag-layer" aria-hidden="true">
            <div className="drop-preview" style={{ left: fileDrag.target.box.left, top: fileDrag.target.box.top, width: fileDrag.target.box.width, height: fileDrag.target.box.height }}>
              <i style={active || panes.length > 1 ? zoneBox(fileDrag.target.zone) : zoneBox('center')} />
            </div>
          </div>}
          {active || panes.length > 1 ? <PaneGrid layout={layout} renderPane={renderPane} onLayout={setLayout} onResizing={setResizing} /> : <div className="empty-editor" data-pane={focused}>
            <div className="empty-inner">
              <p className="empty-title">{workspace.name}</p>
              <div className="empty-keys">
                <button onClick={() => openPalette('')}><span>Find a file</span><kbd>{mod}+P</kbd></button>
                <button onClick={() => openPalette('>')}><span>Run a command</span><kbd>{mod}+Shift+K</kbd></button>
                <button onClick={() => newFile()}><span>New file</span></button>
                <button onClick={() => showSide('search')}><span>Find in files</span><kbd>{mod}+Shift+F</kbd></button>
                <button onClick={() => showDrawer('terminal', true)}><span>Open terminal</span><kbd>{mod}+J</kbd></button>
                <button onClick={openOverview}><span>Overview</span><kbd>{mod}+Alt+O</kbd></button>
                <button onClick={goHome}><span>Back to Home</span><kbd>{mod}+Shift+H</kbd></button>
              </div>
            </div>
          </div>}
        </section>
        {zoomNote !== null && <div key={zoomNote} className="zoom-note" role="status">{zoomNote} px</div>}
      </main>

      <div className={'slot slot-right' + (showRight && !maximized ? ' is-open' : '')} aria-hidden={!showRight || undefined}>
      {rightMounted && <aside className="island right-island" style={{ width: rightTrack }} aria-label="Right bar" inert={!showRight || undefined}>
        <SplitGrip vertical value={-rightTrack} min={-Math.min(640, frame.width * 0.5)} max={-260} change={value => setRightWidth(Math.round(-value))} onActive={setResizing} />
        <nav className="right-views" aria-label="Right bar">
          <span className="right-title is-active"><Icon glyph={Sparkles} size={13} />Assistant</span>
          <span className="flex-1" />
          <IconButton glyph={X} label="Hide the right bar" onClick={() => setRightOpen(false)} />
        </nav>
        <div className="right-body">
          {(chatEverOpen || rightView === 'chat') && <div className="right-chat" hidden={rightView !== 'chat'}>
            <PanelBoundary name="Assistant"><Chat settings={{ provider: settings.aiProvider, model: settings.aiModel, effort: settings.aiEffort, ollamaUrl: settings.ollamaUrl, ollamaModel: settings.ollamaModel, autoApproveEdits: settings.aiAutoApprove, compatModels: settings.compatModels }}
              host={agentHost} clearOps={clearAgentOps} projectKey={(workspace.remote ?? '') + workspace.root} focusKey={chatFocus} quote={chatQuote} onQuoted={() => setChatQuote(null)} onNewFile={text => newFile('', text)} notify={notify} onMenu={(event, items, onLeave) => setMenu({ x: event.clientX, y: event.clientY, items, width: 210, onLeave })} onSettings={() => onSettings('ai')} onClose={() => setRightOpen(false)} /></PanelBoundary>
          </div>}
        </div>
      </aside>}
      </div>

      <div className={'slot slot-drawer' + (drawerOpen && (!maximized || maximized === 'terminal') ? ' is-open' : '')} aria-hidden={!drawerOpen || undefined}>
      {(drawerMounted || sessions.length > 0) && <section className="island drawer" style={{ height: maximized === 'terminal' ? undefined : actualDrawerHeight }} aria-label="Terminal island" inert={!drawerOpen || undefined}>
        <SplitGrip value={actualDrawerHeight} min={128} max={drawerMax} change={value => { setDrawerHeight(value); setDrawerAt(frame.height) }} onActive={setResizing} />
        <div className="drawer-nav" ref={drawerRow.ref}>
          {/* Everything at its full width, unseen: what fits is worked out from it. */}
          <div className="drawer-measure" aria-hidden="true">
            {drawerTabs.map(({ key, label }) => <span key={key} className="drawer-tab">{label}{key === 'problems' && problems.length > 0 && <span className="nav-count">{Math.min(99, problems.length)}</span>}</span>)}
            {sessionTabs.map(session => <SessionTab key={session.id} session={session} label={sessionLabel(session)} />)}
          </div>
          {drawerShown.length ? <div className="drawer-tabs" role="tablist" aria-label="Console views" ref={drawerSlider.ref} onKeyDown={event => { tabKeys(event) }}>
            {drawerShown.map(({ key, label }) => <button key={key} type="button" role="tab" tabIndex={drawer === key ? 0 : -1} aria-selected={drawer === key} data-slide={drawer === key ? '' : undefined}
              className={'drawer-tab' + (drawer === key ? ' is-active' : '')} onClick={() => showDrawer(key, true)}>
              {label}{key === 'problems' && problems.length > 0 && <span className="nav-count">{Math.min(99, problems.length)}</span>}
            </button>)}
            {drawerSlider.bar}
          </div> : <button type="button" className="more-btn drawer-pick" aria-haspopup="menu" title="Show another panel" onClick={event => menuAbove(event.currentTarget, drawerItems(drawerTabs))}>{drawerTabs[drawerIndex]?.label}<Icon glyph={ChevronDown} size={12} /></button>}
          {drawerShown.length > 0 && drawerShown.length < drawerTabs.length && <button type="button" className="more-btn" aria-haspopup="menu" onClick={event => menuAbove(event.currentTarget, drawerItems(drawerTabs.filter(item => !drawerShown.includes(item))))}>More<Icon glyph={ChevronDown} size={12} /></button>}
          {sessionTabs.length > 0 && (drawerRow.fit.sessions ? <div className="session-tabs" role="tablist" aria-label="Terminal sessions" onKeyDown={event => { tabKeys(event) }}>
            {sessions.map(session => <SessionTab key={session.id} session={session} label={sessionLabel(session)} active={session.id === activeSession}
              onPick={() => { setActiveSession(session.id); requestAnimationFrame(() => terminal.current?.focus()) }} onClose={() => { void endSession(session.id) }} />)}
          </div> : <div className="session-tabs"><button type="button" className="more-btn" aria-haspopup="menu" title="Show another terminal" onClick={event => sessionMenu(event.currentTarget)}>
            <span>{sessionLabel(sessions.find(item => item.id === activeSession) ?? sessions[0])}</span><Icon glyph={ChevronDown} size={12} /></button></div>)}
          <div className="drawer-actions">
            {drawer === 'terminal' && desktop && <IconButton glyph={Plus} label={'New terminal (' + mod + '+Shift+`)'} onClick={() => remote ? remoteSession() : newSession()} />}
            {/* One button: a triangle to run, a square to stop while something is running. */}
            {(job || (runnable && active)) && <button type="button" className="icon-btn" title={job ? 'Stop process' : 'Run ' + fileName(active!.path) + ' (' + mod + '+Enter)'} aria-label={job ? 'Stop process' : 'Run active file'}
              disabled={!job && (runningRequest || !jobReady)} onClick={() => { if (job) void invoke('stop_job', { id: job.id }).catch(notify.fail); else void run() }}><SwapIcon first={Play} second={Square} on={Boolean(job)} motion="stop" /></button>}
            {drawer !== 'problems' && <IconButton glyph={Trash2} label={drawer === 'terminal' ? 'Clear terminal' : 'Clear output'} onClick={() => {
              if (drawer === 'terminal') terminal.current?.clear()
              else { setOutput([]); setSampleRun(false) }
            }} />}
            <MaximizeButton maximized={maximized === 'terminal'} label={(maximized === 'terminal' ? 'Restore' : 'Fullscreen') + ' (' + mod + '+Shift+M)'} onClick={() => toggleMaximize('terminal')} />
            <IconButton glyph={X} label={'Hide (' + mod + '+J)'} onClick={() => { setDrawerOpen(false); editor.current?.focus() }} />
          </div>
        </div>
        <div className="drawer-body">
          <PanelBoundary name="Terminal" hidden={drawer !== 'terminal'}><Suspense fallback={null}>{desktop && sessions.map(session => <Terminal key={session.id} session={session} root={remote ? null : session.cwd ?? workspace.root} onMenu={(event, term) => terminalMenu(event, session, term)} visible={drawerOpen && drawer === 'terminal' && session.id === activeSession}
            theme={theme} fontSize={settings.terminalFontSize} fontFamily={settings.editorFont} cursor={settings.terminalCursor} shell={settings.terminalShell} scrollback={settings.terminalScrollback} copyOnSelect={settings.terminalCopyOnSelect} screenReader={settings.terminalScreenReader}
            onReady={value => { if (session.id === activeSession || !terminal.current) terminal.current = value }}
            onExit={id => putSessions(sessionsRef.current.map(item => item.id === id ? { ...item, exited: true } : item))} />)}</Suspense></PanelBoundary>
          {desktop && drawer === 'terminal' && !sessions.length && <div className="console-scroll"><button className="text-btn" onClick={() => remote ? remoteSession() : newSession()}><Icon glyph={Plus} size={13} />New terminal</button></div>}
          {!desktop && drawer === 'terminal' && <div className="console-scroll"><div className="console-banner"><Icon glyph={TerminalSquare} />The local shell is available in the Still desktop app.</div></div>}
          <PanelBoundary key={drawer} name={drawerTabs.find(item => item.key === drawer)?.label ?? 'lower'}>
          {drawer === 'output' && <Output entries={output} sample={sampleRun}
            onInput={job?.kind === 'run' ? text => { void invoke('job_input', { id: job.id, text }).catch(notify.fail) } : undefined} />}
          {drawer === 'problems' && <Problems items={problems} jump={jumpTo} />}
          {drawer === 'profile' && <ProfilePanel data={profile?.data ?? null} path={profile?.path ?? null} file={active?.path ?? null} memory={profileMemory} onMemory={setProfileMemory} running={profiling} canRun={!profileWhy && !job} why={profileWhy}
            onRun={memory => { void startProfile(memory) }} onOpen={(file, line) => { if (/^([A-Za-z]:)?[\\/]/.test(file)) notify('That function is in ' + file + ', outside the project.'); else jumpTo({ path: file, line }) }} />}
          {drawer === 'tests' && <TestsPanel report={testReport} running={testsRunning} canRun={!testsWhy && !job} why={testsWhy} onRun={runTestsFrom} onJump={jumpToTest} coverage={settings.testCoverage} onCoverage={value => update({ testCoverage: value })}
            onRunId={id => { void runTests(id, id.includes('#') || id.endsWith('.java') || !/\.py(::|$)/.test(id) && testLanguage === 'java' ? 'java' : 'python') }}
            watch={testWatch} onWatch={value => { setTestWatch(value); if (value) notify('Watching: the tests run again each time you save.') }} />}
          {drawer === 'debug' && <DebugPanel session={debug} canDebug={!debugWhy && Boolean(active) && !job} why={debugWhy} breakpointCount={Object.values(breakpoints).reduce((sum, lines) => sum + lines.length, 0)}
            watches={watches} onStart={() => { void startDebug() }} onCommand={debugCommand} onFrame={index => debugSend({ op: 'frame', index })}
            onEval={expression => debugSend({ op: 'eval', expression })} onWatches={changeWatches} onJump={(file, line) => jumpTo({ path: file, line })}
            output={<Output entries={output} sample={false} onInput={job?.kind === 'run' ? text => { void invoke('job_input', { id: job.id, text }).catch(notify.fail) } : undefined} />} />}
          </PanelBoundary>
          {(drawer === 'database' || dbVisited) && <div className="drawer-keep" hidden={drawer !== 'database'}>
            <PanelBoundary name="Database"><DatabasePanel root={workspace.root} remote={remote} focus={dbFocus} notify={notify}
              files={async () => (await fs.files()).filter(item => !item.directory).map(item => item.path)} readFile={path => fs.read(path)} /></PanelBoundary>
          </div>}
        </div>
      </section>}
      </div>
    </div>

    {focusMode && focusOutput && <section className="focus-output" aria-label="Output">
      <div className="focus-output-head">
        <span>Output{job?.kind === 'run' ? ' · running' : lastRun ? ' · ' + fileName(lastRun.path) + ' · ' + (lastRun.code === null ? 'stopped' : 'exit ' + lastRun.code) : ''}</span>
        {job && <button className="quiet-link" onClick={() => { void invoke('stop_job', { id: job.id }).catch(notify.fail) }}>Stop</button>}
        <button className="quiet-link" onClick={() => { setOutput([]); setSampleRun(false) }}>Clear</button>
        <button className="quiet-link" onClick={() => { setFocusOutput(false); editor.current?.focus() }}>Hide <kbd>Esc</kbd></button>
      </div>
      <div className="focus-output-body">
        <Output entries={output} sample={sampleRun} onInput={job?.kind === 'run' ? text => { void invoke('job_input', { id: job.id, text }).catch(notify.fail) } : undefined} />
      </div>
    </section>}

    {focusMode ? <footer className="status focus-foot" aria-label="Focus status">
      <span className="status-item focus-pos">{active ? 'Ln ' + cursor.line + ', Col ' + cursor.column : workspace.name}</span>
      <nav className="focus-files" aria-label="Open files">
        {tabs.filter(tab => !tab.diff).slice(0, 6).map(tab => <button key={tab.id} className={tab.id === selected ? 'is-active' : ''} aria-current={tab.id === selected ? 'page' : undefined} title={tab.path}
          onClick={() => activate(tab.id)}>{fileName(tab.path)}{dirty(tab) && <span className="dot" aria-label="unsaved" />}</button>)}
        <button className="focus-open" onClick={() => openPalette('')} title="Open another file">Open… <kbd>{mod}+P</kbd></button>
      </nav>
      <span className="focus-actions">
        <button className={'focus-toggle' + (focusOutput ? ' is-on' : '')} aria-pressed={focusOutput} onClick={() => setFocusOutput(value => !value)}>Output</button>
        {runButton}
      </span>
    </footer> : <footer className="status" aria-label="Workspace status">
      {!trusted && <RestrictedStatus onTrust={() => { void trustFolder() }} />}
      {remote ? <button className="status-item" onClick={() => showSide('remote')} title="Connected over SSH">{host ? (host.user ? host.user + '@' : '') + (host.address || host.host) : workspace.hostName}</button>
        : status.branch ? <button className="status-item" onClick={() => showSide('git')} title="Show source control">{status.branch}{status.changes.length > 0 && <span className="status-amber"> · {status.changes.length} changed</span>}</button> : null}
      <button className="status-item" onClick={() => showDrawer('problems')}>
        {problemCount} {problemCount === 1 ? 'error' : 'errors'} · {warningCount} {warningCount === 1 ? 'warning' : 'warnings'}
      </button>
      {maximized && <button className="status-item status-strong" onClick={() => setMaximized(null)}>Fullscreen · Esc or {mod}+Shift+M to restore</button>}
      {container?.config && <button className={'status-item' + (containerOn ? ' status-strong' : '')} onClick={containerMenu} title={container.note ?? (container.name + ' · ' + container.config)}>
        <span className={'status-dot' + (container.state === 'running' ? '' : ' inactive')} />Dev container{containerOn ? (container.state === 'running' ? ' · in use' : ' · not started') : container.state === 'running' ? ' · running' : ''}
      </button>}
      {job && <button className="status-item" onClick={() => showDrawer('output')}><span className="status-dot busy" />{job.kind === 'run' ? 'Running' : job.kind === 'git' ? 'Git ' + job.action : 'Packages'}…</button>}
      {settings.autoSave !== 'off' && <span className="status-item status-optional" title="Auto save is on">Auto save</span>}
      <div className="flex-1" />
      {active && <><span className="status-item">Ln {cursor.line}, Col {cursor.column}{cursor.selected ? ` (${cursor.selected} selected)` : ''}</span>
        <button className="status-item status-optional" onClick={() => onSettings('editor')} title="Indentation settings">Spaces: {tabSize}</button>
        <span className="status-item status-language">{active.binary === 'pdf' ? 'PDF' : active.binary === 'image' ? 'Image' : mode}</span>
        {activeServerLanguage && activeServer && activeServer !== 'none' && <button className={'status-item' + (activeServer === 'stopped' ? ' status-stopped' : ' status-optional')}
          title={typeof activeServer === 'object' ? activeServer.name + ' is running. Click to restart it.' : activeServer === 'stopped' ? 'The language server stopped. Click to start it again.' : 'Starting the language server…'}
          onClick={() => restartServer(activeServerLanguage)}><span className={'status-dot' + (activeServer === 'starting' ? ' busy' : activeServer === 'stopped' ? ' is-stopped' : serverBack === activeServerLanguage ? ' is-back' : '')} />
          <Roll id={serverBack === activeServerLanguage ? typeof activeServer === 'object' ? 'ready' : activeServer : ''} grow text={typeof activeServer === 'object' ? activeServer.name : activeServer === 'stopped' ? serverName(activeServerLanguage) + ' stopped · restart' : 'Starting…'} /></button>}</>}
      {!remote && <button className="status-item" title="Show runtimes and packages" onClick={() => showSide('packages')}>
        <span className={'status-dot' + (!runtime ? ' inactive' : '')} />{!desktop ? 'Browser preview' : runtime ? runtime + (mode === 'Python' && (runtimes?.pythonVenv || isVirtual(packageState)) ? ' · .venv' : '') : runtimes ? runtimeMissing : 'Detecting runtimes…'}
      </button>}
      <Bell />
    </footer>}

    {overview && <Overview title={workspace.name} cards={cards} spaces={spaces} layouts={[...layouts, ...(savedLayout() ? [{ id: 'custom', label: 'Saved' }] : [])]} layout={currentLayout}
      onJump={jumpIsland} onToggle={toggleIsland} onFullscreen={fullscreenIsland} onClose={closeOverview} closing={overviewClosing}
      onSpace={id => { setOverview(false); if (id === 'home') goHome(); else leave(() => { void home.open(id).then(onSwitch).catch(notify.fail) }, 'Switch project?') }}
      onNewSpace={() => { setOverview(false); chooseFolder() }}
      onLayout={id => applyLayout(id)}
      onSaveLayout={() => { try { localStorage.setItem('still.layout.custom', JSON.stringify(islands)) } catch { /* ignore */ } notify.done('Saved this layout. Pick it under Layouts as Saved.') }} />}
    {fullView === 'history' && historyFor && <FullView title={'History · ' + fileName(historyFor.path)} project={workspace.name} onClose={() => { setFullView(null); requestAnimationFrame(() => editor.current?.focus()) }}>
      <div className="full-side island side history-side">
        <nav className="side-views" role="tablist" aria-label="History" onKeyDown={event => { tabKeys(event) }}>
          {(['local', 'commits'] as const).map(kind => <button key={kind} role="tab" tabIndex={historyFor.tab === kind ? 0 : -1} aria-selected={historyFor.tab === kind} className={historyFor.tab === kind ? 'is-active' : ''} onClick={() => { setHistoryFor({ ...historyFor, tab: kind }); setHistoryPick(null) }}><span style={{ display: 'inline' }}>{kind === 'local' ? 'Saved versions' : 'Commits'}</span></button>)}
        </nav>
        <div className="history-list">
          {historyFor.tab === 'local' && (historyItems.local.length ? historyItems.local.map(item => <button key={item.id} className={'history-row' + (historyPick?.key === 'local:' + item.id ? ' is-active' : '')}
            onClick={() => { void history.read(workspace.root, historyFor.path, item.id).then(text => setHistoryPick({ key: 'local:' + item.id, label: 'Saved ' + new Date(item.time).toLocaleString(), before: text })).catch(notify.fail) }}>
            <b>{relativeTime(item.time)}</b><span>{new Date(item.time).toLocaleString(undefined, { weekday: 'short', hour: '2-digit', minute: '2-digit' })} · {(item.size / 1024).toFixed(1)} KB</span>
          </button>) : <p className="full-empty">No saved versions yet. Still keeps a copy each time you save, for a week.</p>)}
          {historyFor.tab === 'commits' && (historyItems.commits.length ? historyItems.commits.map(commit => <button key={commit.hash} className={'history-row' + (historyPick?.key === commit.hash ? ' is-active' : '')}
            onClick={() => { void history.showAt(workspace.root, commit.hash, commit.path).then(text => setHistoryPick({ key: commit.hash, label: commit.subject + ' · ' + commit.hash.slice(0, 7), before: text })).catch(notify.fail) }}>
            <b>{commit.subject}</b><span>{commit.author} · {relativeTime(commit.time * 1000)} · {commit.hash.slice(0, 7)}{commit.path !== historyFor.path ? ' · was ' + fileName(commit.path) : ''}</span>
          </button>) : <p className="full-empty">{status.branch ? 'This file has no commits yet.' : 'This project is not a Git repository.'}</p>)}
        </div>
      </div>
      <div className="full-main">
        {historyPick ? <>
          <div className="full-main-head"><b>{historyPick.label}</b><span className="muted">left: that version · right: now</span>
            <button className="text-btn primary" onClick={() => restoreVersion(historyFor.path, historyPick.before)}>Restore this version</button></div>
          <div className="full-editor"><Editor key={historyPick.key} path={historyFor.path} text={tabs.find(tab => tab.path === historyFor.path && !tab.diff)?.contents ?? ''}
            diff={{ before: historyPick.before, after: tabs.find(tab => tab.path === historyFor.path && !tab.diff)?.contents ?? '' }} options={{ ...editorOptions, layout: 'split' }} diagnostics={[]} onEdit={() => {}} onCursor={() => {}} handle={() => {}} /></div>
        </> : <p className="full-empty">Choose a version to compare it with the file as it is now.</p>}
      </div>
    </FullView>}
    {fullView === 'deleted' && <FullView title="Deleted files" project={workspace.name} onClose={() => { setFullView(null); requestAnimationFrame(() => editor.current?.focus()) }}>
      <DeletedFiles rootPath={workspace.root} project={workspace.name} options={editorOptions} notify={notify} ask={setDialog}
        tab={path => { const tab = tabsRef.current.find(tab => tab.path === path && !tab.diff); return { unsaved: Boolean(tab && dirty(tab)), sensitive: Boolean(tab?.everSensitive) } }}
        onRestored={(path, from) => { void restoredFile(path, from) }} />
    </FullView>}
    {fullView === 'pulls' && <FullView title="Pull requests" project={workspace.name} onClose={() => { setFullView(null); requestAnimationFrame(() => editor.current?.focus()) }}>
      <PullRequests rootPath={workspace.root} notify={notify} onLink={openLink} onCheckout={checkoutPr} />
    </FullView>}
    {fullView === 'files' && <FullView title="Files" project={workspace.name} onClose={() => { setFullView(null); requestAnimationFrame(() => editor.current?.focus()) }}>
      <div className="full-side island side">
        <Explorer workspace={workspace} directories={shownDirectories} expanded={expanded} active={filePreview?.path ?? active?.path} changes={status} symbols={[]}
          onOpen={path => { void fs.read(path).then(text => setFilePreview({ path, text })).catch(notify.fail) }} onExpand={toggleFolder} onNew={() => newFile()} onNewFolder={() => newFolder()} onWorkspace={chooseFolder}
          onRefresh={refreshExplorer} onJump={() => {}} onContext={explorerMenu} onKey={explorerKey}
          onMove={(entry, folder) => { void moveEntry(entry, (folder ? folder + '/' : '') + entry.name) }} onEditorDrag={treeDrag} onEditorDrop={treeDrop} />
      </div>
      <div className="full-main">
        {filePreview ? <>
          <div className="full-main-head"><b>{filePreview.path}</b><button className="text-btn primary" onClick={() => { setFullView(null); void openFile(filePreview.path) }}>Open in editor</button></div>
          <div className="full-editor"><Editor key={filePreview.path} path={filePreview.path} text={filePreview.text} readOnly options={{ ...editorOptions, changes: false, errors: false }} diagnostics={[]} onEdit={() => {}} onCursor={() => {}} handle={() => {}} /></div>
        </> : <p className="full-empty">Choose a file to preview it here. Open it in the editor when you want to change it.</p>}
      </div>
    </FullView>}
    {fullView === 'graph' && <FullView title="Commit graph" project={workspace.name} onClose={() => { setFullView(null); requestAnimationFrame(() => editor.current?.focus()) }}>
      <GitGraph rootPath={workspace.root} notify={notify} editorOptions={editorOptions} onOpenFile={path => { setFullView(null); void openFile(path) }} />
    </FullView>}
    {fullView === 'merge' && mergeFor && (() => {
      const tab = tabs.find(item => item.id === mergeFor)
      if (!tab) return null
      return <FullView title={'Merge · ' + fileName(tab.path)} project={workspace.name} onClose={() => { setFullView(null); requestAnimationFrame(() => editor.current?.focus()) }}>
        <MergeEditor rootPath={workspace.root} path={tab.path} text={tab.contents} editorOptions={editorOptions} onChange={text => edited(tab, text, tab.contents)}
          onResolved={() => { void (async () => {
            await store(tabsRef.current.find(item => item.id === tab.id))
            await api.stage(workspace.root, { path: tab.path, index: 'U', worktree: 'U' }, false)
            await refreshGit()
            notify.done(fileName(tab.path) + ' is resolved and staged.')
            setFullView(null)
          })().catch(notify.fail) }} />
      </FullView>
    })()}
    {fullView === 'git' && <FullView title="Git" project={workspace.name} onClose={() => { setFullView(null); requestAnimationFrame(() => editor.current?.focus()) }}>
      <div className="full-side island side">
        <SourceControl status={status} busy={Boolean(job) || gitBusy} error={gitError} commit={commit} committed={committed} log={log} onCommitText={setCommit}
          onDiff={previewChange} onContext={(event, change, index) => gitRowMenu(event, change, index, () => previewChange(change, index))}
          onStage={(change, index) => { void updateStage(change, index) }} onAction={gitAction}
          onStageAll={unstage => { void stageAll(unstage) }} onDiscard={discard} onBranch={event => { void branchMenu(event) }}
          onInit={() => { void api.gitInit(workspace.root).then(() => refreshGit()).catch(notify.fail) }} onRefresh={() => { void refreshLog(); return refreshGit() }} onGraph={() => setFullView('graph')} rootPath={remote ? undefined : workspace.root} />
      </div>
      <div className="full-main">
        {gitPreview ? <>
          <div className="full-main-head"><b>{gitPreview.path}</b><span className="muted">{gitPreview.staged ? 'Staged changes' : 'Working tree'}</span>
            <button className="text-btn" onClick={() => { setFullView(null); void openFile(gitPreview.path) }}>Open file</button></div>
          <div className="full-editor"><Editor key={gitPreview.path + gitPreview.staged} path={gitPreview.path} text={gitPreview.diff.after} diff={gitPreview.diff} options={{ ...editorOptions, layout: 'split' }} diagnostics={[]} onEdit={() => {}} onCursor={() => {}} handle={() => {}} /></div>
        </> : <p className="full-empty">{status.changes.length ? 'Choose a change to see what is different.' : 'Nothing has changed since the last commit.'}</p>}
      </div>
    </FullView>}
    {idleShown && <Idle leaving={!idle} sources={tabs.filter(tab => !tab.diff).map(tab => ({ path: tab.path, project: workspace.name, text: tab.contents, edited: edits[tab.path]?.at(-1)?.time }))} onWake={wake} />}
    {palette !== null && <Palette commands={commands} files={files} finder={finder} onMore={findMore} onOpen={path => { void openFile(path) }} start={palette} onClose={closePalette} symbols={findSymbols} />}
    {dialog && <Dialog dialog={dialog} close={() => setDialog(null)} />}
    {(() => {
      const asked = tabs.find(tab => tab.id === saveAsk), theirs = asked && onDisk(asked)
      if (!asked || !theirs) return null
      const kept = historyKeeps(asked)
      return <SaveChanged path={asked.path} theirs={theirs} history={kept} onClose={() => setSaveAsk('')} onSaveAs={() => setSaveAsFor(asked.id)} onCompare={() => openCompare(asked)}
        onReplace={() => { void resolveVersions(asked.id, null, !kept, () => { void saveNow(tabsRef.current.find(tab => tab.id === asked.id)) }) }} />
    })()}
    {(() => {
      const tab = tabs.find(item => item.id === saveAsFor)
      return tab && <SaveAs path={tab.path} project={workspace.name} replaced={Boolean(onDisk(tab))} onClose={() => setSaveAsFor('')} onSave={path => saveAs(tab.id, path)} />
    })()}
    {trustRequest && <TrustToRun root={workspace.root} request={trustRequest} onAnswer={answer => {
      const { done } = trustRequest
      setTrustRequest(null)
      if (answer) void trustFolder().then(done); else done(false)
    }} />}
    {runConfig && <RunConfigDialog file={fileName(runConfig.path)} path={runConfig.path} project={runProject} args={runArgs[runConfig.path] ?? ''} preview={!desktop} previewEnv={previewEnv.current[runConfig.path] ?? ''} onClose={() => setRunConfig(null)}
      onSave={(args, env, andRun) => {
        const path = runConfig.path
        // Only the browser preview keeps variables here (in this tab's memory); the desktop app's
        // are saved by Rust from the dialog.
        if (env !== null && !desktop) previewEnv.current[path] = env
        setRunArgs(previous => ({ ...previous, [path]: args }))
        setRunConfig(null)
        if (andRun && active?.path === path) void run(false, { args })
      }} />}
    {menu && (menu.panel ? menu.panel(closeMenu) : <Menu {...menu} onClose={closeMenu} />)}
    {newFileIn && <NewFileWindow {...newFileIn} project={workspace.file ? fileName(workspace.root.replaceAll('\\', '/')) : workspace.name} remote={remote} list={fs.list} onCreate={makeFile} onClose={() => setNewFileIn(null)} />}
    {journalOpen && <JournalSheet root={workspace.root} onClose={() => setJournalOpen(false)}
      onOpen={entry => { if (entry.root === workspace.root && entry.path) { setJournalOpen(false); void openFile(entry.path) } }} />}
    {closing && <CloseTerminal name={closing.name} onClose={() => setClosing(null)} onStop={() => closeSession(closing.id)} />}
    {shot && <CodeShot capture={shot} onClose={() => { setShot(null); editor.current?.focus() }} notify={notify} />}
    {editingHost && <HostDialog host={editingHost} onClose={() => setEditingHost(null)} onSaved={() => { void refreshServers() }} />}
    {remoteHost && <OpenRemoteDialog host={remoteHost} onClose={() => setRemoteHost(null)} onOpen={async path => {
      const root = await ssh.resolve(remoteHost.id, path)
      leave(() => onSwitch({ root, name: root.split('/').filter(Boolean).at(-1) ?? root, remote: remoteHost.id, hostName: remoteHost.name }), 'Switch project?')
    }} />}
  </div>
}

/** True while `open`, and for a moment after it turns false, so an island can slide away before it unmounts. */
/** A tab's text for things that go through all of it on every change (symbols, conflicts). In a large file it
 *  follows once the keys have paused, so typing doesn't wait for them. */
function usePausedText(id: string, text: string) {
  const last = useRef({ id, text })
  const [, follow] = useState(0)
  if (text.length < 200_000 || last.current.id !== id) last.current = { id, text }
  useEffect(() => {
    if (last.current.text === text) return
    const timer = setTimeout(() => { last.current = { id, text }; follow(count => count + 1) }, 250)
    return () => clearTimeout(timer)
  }, [id, text])
  return last.current.text
}

function usePresence(open: boolean, ms = 260) {
  const [present, setPresent] = useState(open)
  useEffect(() => {
    if (open) { setPresent(true); return }
    const timer = setTimeout(() => setPresent(false), ms)
    return () => clearTimeout(timer)
  }, [open, ms])
  return open || present
}

/** A fullscreen view over the workspace (Files, Git), like the canvas and the journal. */
type ViewportInfo = { top: number; height: number; lines: number; topLine: number }
type Viewports = { get: (pane: string) => ViewportInfo | null; subscribe: (listener: () => void) => () => void }

/** A side-by-side Markdown preview that follows its editor's scrolling. */
function FollowingPreview({ viewports, pane, ...props }: { viewports: Viewports; pane: string } & Omit<React.ComponentProps<typeof Preview>, 'syncLine'>) {
  const line = useSyncExternalStore(viewports.subscribe, () => viewports.get(pane)?.topLine ?? 1)
  return <Preview {...props} syncLine={line} />
}

function FullView({ title, project, onClose, children }: { title: string; project: string; onClose: () => void; children: React.ReactNode }) {
  const root = useRef<HTMLDivElement>(null)
  useExitAnimation(root)
  // Keys go to this screen, not to the editor behind it.
  useEffect(() => { if (!root.current?.contains(document.activeElement)) root.current?.focus() }, [])
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || overlayOpen('.modal-backdrop, .menu, .cm-panels')) return
      event.preventDefault(); onClose()
    }
    addEventListener('keydown', key)
    return () => removeEventListener('keydown', key)
  }, [onClose])
  return <div ref={root} className="graph-view full-view" role="dialog" aria-label={title} tabIndex={-1}>
    <div className="graph-head">
      <span className="graph-crumbs"><b>Still</b><i>/</i>{project}<i>/</i>{title}</span>
      <button className="quiet-link" onClick={onClose}>Esc to return</button>
    </div>
    <div className="full-body">{children}</div>
  </div>
}
