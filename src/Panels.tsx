import { useEffect, useLayoutEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent, type MouseEvent } from 'react'
import {
  ArrowDownToLine, ArrowUpFromLine, Box, Braces, ChevronDown, ChevronRight, CircleAlert, CodeXml, FilePlus2, Folder, FolderOpen, FolderPlus,
  GitBranch, GitCommitHorizontal, GitPullRequestArrow, History, Minus, Package, Plus, RefreshCw, Search, Server, Undo2, type LucideIcon,
} from 'lucide-react'
import { type Change, type Commit, type Entry, type GitStatus, type PackageMatch, type Packages, type Workspace, count, desktop, fileName, history as gitHistory, parentPath } from './bridge'
import { FileIcon, Icon, IconButton, SpinButton, useExitAnimation } from './ui'
import { Roll, Tick, Unfold, useGlide, useMoment } from './motion'
import { bestFiles, score, type Finder } from './fileFinder'
import { stillFileHint } from './sensitive'
import { Lanes, RefLabel, layout as graphLayout, type GraphCommit } from './GitGraph'

export interface SymbolItem { name: string; line: number; kind: 'class' | 'function' | 'heading' }

export function symbolsFor(text: string, path: string): SymbolItem[] {
  const python = /^\s*(?:(?:async\s+)?(def)|class)\s+([\w]+)/
  const script = /^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:(function)\s*\*?\s*(\w+)|(class|interface|type|enum)\s+(\w+)|(?:const|let)\s+(\w+)\s*=\s*(?:async\s*)?(?:\([^)]*\)|\w+)\s*=>)/
  const java = /^\s*(?:(?:public|private|protected|static|final|abstract)\s+)*(?:(class|interface|record)\s+(\w+)|[\w<>\[\],.?]+\s+(\w+)\s*\()/
  return text.split('\n').flatMap((line, index): SymbolItem[] => {
    const lineNumber = index + 1
    if (path.endsWith('.py')) {
      const match = python.exec(line)
      return match ? [{ name: match[2], line: lineNumber, kind: match[1] ? 'function' : 'class' }] : []
    }
    if (path.endsWith('.java')) {
      const match = java.exec(line)
      return match ? [{ name: match[2] ?? match[3], line: lineNumber, kind: match[1] ? 'class' : 'function' }] : []
    }
    if (/\.(m?[jt]sx?|cjs)$/.test(path)) {
      const match = script.exec(line)
      if (!match) return []
      const name = match[2] ?? match[4] ?? match[5]
      return name ? [{ name, line: lineNumber, kind: match[3] ? 'class' : 'function' }] : []
    }
    const heading = path.endsWith('.md') && /^#{1,6}\s+(.+)/.exec(line)
    return heading ? [{ name: heading[1], line: lineNumber, kind: 'heading' }] : []
  })
}

interface ExplorerProps {
  workspace: Workspace | null
  directories: Record<string, Entry[]>
  expanded: Set<string>
  active?: string
  changes: GitStatus
  symbols: SymbolItem[]
  onOpen: (path: string) => void
  onExpand: (path: string) => void
  onNew: () => void
  onNewFolder: () => void
  onWorkspace: () => void
  /** Resolves when it is done, to false when it didn't work. */
  onRefresh: () => unknown
  onJump: (line: number) => void
  onContext: (event: MouseEvent, entry: Entry | null) => void
  onKey: (event: KeyboardEvent, entry: Entry) => void
  /** Drag a file or folder onto a folder to move it there. */
  onMove?: (entry: Entry, folder: string) => void
  /** A file dragged out of the tree over an editor (null when it leaves), and dropped on one. */
  onEditorDrag?: (entry: Entry | null, x: number, y: number) => void
  onEditorDrop?: (entry: Entry, x: number, y: number) => void
  /** Share of lines the tests ran, per file (after a run with coverage). */
  coverage?: Record<string, number>
}

export function Explorer(props: ExplorerProps) {
  // The outline starts folded away; one click opens it.
  const [outline, setOutline] = useState(false)
  const [rootOpen, setRootOpen] = useState(true)
  useEffect(() => setRootOpen(true), [props.workspace?.root])
  const changes = useMemo(() => new Map(props.changes.changes.map(change => [change.path, change])), [props.changes])
  // ---- Dragging a row onto a folder (pointer events, so it works the same in every webview) ----
  const [drag, setDrag] = useState<{ entry: Entry; x: number; y: number; folder: string | null } | null>(null)
  const suppressClick = useRef(false)
  const propsRef = useRef(props)
  propsRef.current = props
  function rowPointerDown(event: React.PointerEvent, entry: Entry) {
    if (event.button !== 0 || !props.onMove) return
    const start = { x: event.clientX, y: event.clientY }
    let current: { entry: Entry; x: number; y: number; folder: string | null } | null = null
    let hover: { folder: string; since: number } | null = null
    const folderAt = (x: number, y: number) => {
      const row = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-folder]')
      if (!row || !row.closest('.tree-scroll')) return null
      const folder = row.dataset.folder ?? ''
      // Not into itself, its own folder, or somewhere inside it.
      if (folder === entry.path || folder.startsWith(entry.path + '/') || folder === parentPath(entry.path)) return null
      return folder
    }
    const overEditor = (x: number, y: number) => !entry.directory && Boolean(document.elementFromPoint(x, y)?.closest('[data-pane]'))
    const move = (next: PointerEvent) => {
      if (!current && Math.hypot(next.clientX - start.x, next.clientY - start.y) < 6) return
      const folder = folderAt(next.clientX, next.clientY)
      current = { entry, x: next.clientX, y: next.clientY, folder }
      setDrag(current)
      propsRef.current.onEditorDrag?.(folder === null && overEditor(next.clientX, next.clientY) ? entry : null, next.clientX, next.clientY)
      // Hovering a closed folder for a moment opens it.
      const row = document.elementFromPoint(next.clientX, next.clientY)?.closest<HTMLElement>('[data-folder-row]')
      const path = row?.dataset.folderRow
      if (path && path !== hover?.folder) hover = { folder: path, since: Date.now() }
      else if (path && hover && Date.now() - hover.since > 650 && !propsRef.current.expanded.has(path)) { propsRef.current.onExpand(path); hover = { folder: path, since: Infinity } }
      if (!path) hover = null
    }
    const finish = () => { window.removeEventListener('pointermove', move); window.removeEventListener('pointerup', up); window.removeEventListener('keydown', key, true); setDrag(null); propsRef.current.onEditorDrag?.(null, 0, 0) }
    const up = () => {
      finish()
      if (!current) return
      suppressClick.current = true
      setTimeout(() => { suppressClick.current = false }, 0)
      if (current.folder !== null) propsRef.current.onMove?.(entry, current.folder)
      else if (overEditor(current.x, current.y)) propsRef.current.onEditorDrop?.(entry, current.x, current.y)
    }
    const key = (next: globalThis.KeyboardEvent) => { if (next.key === 'Escape') { next.preventDefault(); next.stopPropagation(); current = null; finish() } }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up)
    window.addEventListener('keydown', key, true)
  }
  // ---- The keyboard: one Tab stop, the arrow keys move and open, letters go to a name ----
  const tree = useRef<HTMLDivElement>(null)
  const [stop, setStop] = useState<string | null>(null)
  /** The row with the focus, so the next one can take over if its file goes away. */
  const held = useRef<{ row: HTMLElement; at: number } | null>(null)
  const typed = useRef({ text: '', at: 0 })
  const treeRows = () => [...tree.current?.querySelectorAll<HTMLElement>('[role="treeitem"]') ?? []]
  const shows = (path: string) => { for (let folder = parentPath(path); folder; folder = parentPath(folder)) if (!props.expanded.has(folder)) return false; return rootOpen && Boolean(props.directories[parentPath(path)]?.some(item => item.path === path)) }
  const tabStop = stop !== null && (stop === '' || shows(stop)) ? stop : props.active && shows(props.active) ? props.active : ''
  useLayoutEffect(() => {
    if (!held.current || held.current.row.isConnected || document.activeElement !== document.body) return
    const list = treeRows()
    list[Math.min(held.current.at, list.length - 1)]?.focus()
  }, [props.directories, props.expanded])
  function treeKey(event: React.KeyboardEvent) {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return
    const list = treeRows()
    const at = list.indexOf((event.target as Element).closest('[role="treeitem"]') as HTMLElement)
    if (at < 0) return
    const row = list[at], open = row.getAttribute('aria-expanded'), level = (item?: HTMLElement) => Number(item?.getAttribute('aria-level') ?? 0)
    const go = (item?: HTMLElement) => { event.preventDefault(); item?.focus() }
    if (event.key === 'ArrowDown') go(list[at + 1])
    else if (event.key === 'ArrowUp') go(list[at - 1])
    else if (event.key === 'Home') go(list[0])
    else if (event.key === 'End') go(list.at(-1))
    else if (event.key === 'ArrowRight') { if (open === 'false') { event.preventDefault(); row.click() } else go(level(list[at + 1]) > level(row) ? list[at + 1] : undefined) }
    else if (event.key === 'ArrowLeft') { if (open === 'true') { event.preventDefault(); row.click() } else go(list.slice(0, at).filter(item => level(item) < level(row)).at(-1)) }
    else if (event.key.length === 1 && event.key !== ' ') {
      const now = Date.now(), before = now - typed.current.at < 700 ? typed.current.text : ''
      const text = before + event.key.toLowerCase()
      typed.current = { text, at: now }
      // The same letter again goes on to the next name that starts with it.
      const same = [...text].every(letter => letter === text[0]), word = same ? text[0] : text
      const from = same ? at + 1 : at
      go([...list.slice(from), ...list.slice(0, from)].find(item => item.dataset.name?.toLowerCase().startsWith(word)))
    }
  }
  /** The folder clicked last ('' is the project): only that one unfolds. */
  const clicked = useRef<string | null>(null)
  function rows(path: string, depth: number) {
    return props.directories[path]?.map((item, index, all): React.ReactNode => {
      const expanded = props.expanded.has(item.path)
      const change = changes.get(item.path)
      const mark = change?.worktree === '?' ? 'U' : (change?.worktree.trim() || change?.index.trim())
      return <div key={item.path}>
        <button type="button" className={'tree-row' + (props.active === item.path ? ' is-active' : '') + (drag && drag.folder !== null && item.directory && drag.folder === item.path ? ' is-drop' : '') + (drag?.entry.path === item.path ? ' is-dragged' : '')}
          style={{ paddingLeft: 11 + depth * 15, paddingRight: 9 }} title={item.path}
          data-folder={item.directory ? item.path : parentPath(item.path)} data-folder-row={item.directory ? item.path : undefined}
          onPointerDown={event => rowPointerDown(event, item)}
          onClickCapture={event => { if (suppressClick.current) { event.preventDefault(); event.stopPropagation() } }}
          role="treeitem" aria-level={depth + 2} aria-posinset={index + 1} aria-setsize={all.length} tabIndex={tabStop === item.path ? 0 : -1} data-name={item.name}
          aria-expanded={item.directory ? expanded : undefined}
          aria-selected={props.active === item.path}
          onFocus={event => { setStop(item.path); held.current = { row: event.currentTarget, at: treeRows().indexOf(event.currentTarget) } }} onBlur={() => { held.current = null }}
          onContextMenu={event => { event.preventDefault(); props.onContext(event, item) }}
          onKeyDown={event => props.onKey(event, item)}
          onClick={() => { if (item.directory) { clicked.current = item.path; props.onExpand(item.path) } else props.onOpen(item.path) }}>
          <span className={'tree-chev' + (item.directory && expanded ? ' is-open' : '')}>{item.directory && <Icon size={12} glyph={ChevronRight} />}</span>
          {item.directory ? <Icon glyph={expanded ? FolderOpen : Folder} className="file-muted" /> : <FileIcon path={item.path} />}
          <span className="tree-name">{item.name}</span>
          {!item.directory && stillFileHint(item.name) && <small className="tree-tag" title="A copy Still kept while saving. It may hold the contents of a protected file; the assistant never sees it.">Still backup</small>}
          {props.coverage?.[item.path] !== undefined && <span className={'tree-coverage' + (props.coverage[item.path] < 50 ? ' is-low' : props.coverage[item.path] >= 80 ? ' is-high' : '')} title={props.coverage[item.path] + '% of lines run by the tests'}>{props.coverage[item.path]}%</span>}
          {mark && <span className={'tree-mark' + (mark === 'U' ? ' untracked' : '')}>{mark}</span>}
        </button>
        {item.directory && expanded && props.directories[item.path] && <Unfold clicked={() => clicked.current === item.path}>{rows(item.path, depth + 1)}</Unfold>}
      </div>
    })
  }

  return <>
    <div className="side-head">
      <h2 className="section-label">Files</h2>
      <div className="flex items-center gap-0.5">
        <IconButton glyph={FilePlus2} label="New file" onClick={props.onNew} disabled={!props.workspace} />
        <IconButton glyph={FolderPlus} label="New folder" onClick={props.onNewFolder} disabled={!props.workspace || (!desktop && !props.workspace.remote)} />
        <SpinButton glyph={RefreshCw} label="Refresh files" onClick={props.onRefresh} disabled={!props.workspace} />
        <IconButton glyph={FolderOpen} label="Open another folder" onClick={props.onWorkspace} />
      </div>
    </div>
    <div className="tree-scroll" onContextMenu={event => { if (event.target === event.currentTarget) { event.preventDefault(); props.onContext(event, null) } }}>
      {props.workspace && <>
        <div ref={tree} role="tree" aria-label="Files" onKeyDown={treeKey}>
        <button role="treeitem" aria-level={1} aria-posinset={1} aria-setsize={1} aria-selected={false} tabIndex={tabStop === '' ? 0 : -1} data-name={props.workspace.name} onFocus={() => setStop('')} className={'project-row' + (drag?.folder === '' ? ' is-drop' : '')} data-folder="" onClick={() => { clicked.current = ''; setRootOpen(open => !open) }} aria-expanded={rootOpen} title={props.workspace.remote ? props.workspace.hostName + ':' + props.workspace.root : props.workspace.root}
          onContextMenu={event => { event.preventDefault(); props.onContext(event, null) }}>
          <span className={'tree-chev' + (rootOpen ? ' is-open' : '')}><Icon glyph={ChevronRight} size={12} /></span><Icon glyph={props.workspace.remote ? Server : Folder} className="project-folder" />
          <span className="truncate">{props.workspace.name}</span>
        </button>
        {rootOpen && props.directories[''] && <Unfold clicked={() => clicked.current === ''}>{rows('', 0)}</Unfold>}
        </div>
        {drag && <div className="tree-drag-ghost" style={{ left: drag.x + 12, top: drag.y + 10 }}>
          {drag.entry.name}{drag.folder !== null ? <span> → {drag.folder ? drag.folder.split('/').at(-1) : props.workspace.name}</span> : null}
        </div>}
        {rootOpen && props.directories['']?.length === 0 && <p className="help px-5 py-1">This folder is empty.</p>}
      </>}
    </div>
    <section className="symbols-panel">
      <button className="outline-head" onClick={() => setOutline(value => !value)} aria-expanded={outline}>
        <Icon glyph={outline ? ChevronDown : ChevronRight} size={12} /><span className="section-label">Outline</span>
      </button>
      {outline && (props.symbols.length ? props.symbols.map(symbol => <button key={symbol.line} className="outline-symbol" onClick={() => props.onJump(symbol.line)}>
        <Icon glyph={symbol.kind === 'class' ? Braces : CodeXml} size={13} /><span className="truncate">{symbol.name}</span>
      </button>) : <p className="help px-4 pb-1">No symbols in this file.</p>)}
    </section>
  </>
}

interface GitProps {
  status: GitStatus
  busy: boolean
  error: string
  commit: string
  /** Counts the commits made here: each shows a tick on the button for a moment. */
  committed: number
  log: Commit[]
  onCommitText: (message: string) => void
  onDiff: (change: Change, index: boolean) => void
  onStage: (change: Change, index: boolean) => void
  onStageAll: (unstage: boolean) => void
  onDiscard: (change: Change) => void
  /** Right-click on a changed file. */
  onContext: (event: MouseEvent, change: Change, index: boolean) => void
  onAction: (action: 'commit' | 'pull' | 'push' | 'fetch') => void
  onBranch: (event: MouseEvent) => void
  onInit: () => void
  /** Resolves when it is done, to false when it didn't work. */
  onRefresh: () => unknown
  /** Opens the commit graph (all branches). */
  onGraph?: () => void
  /** The project folder, for drawing the branch lines beside the history (desktop). */
  rootPath?: string
}

const statusLabel: Record<string, string> = { M: 'Modified', A: 'Added', D: 'Deleted', R: 'Renamed', C: 'Copied', U: 'Conflict', '?': 'Untracked' }

export function SourceControl(props: GitProps) {
  const [history, setHistory] = useState(true)
  // The history drawn as a tree: each commit on its branch's line, with merges and forks joined up.
  const [tree, setTree] = useState<GraphCommit[] | null>(null)
  const head = props.log[0]?.hash ?? ''
  useEffect(() => {
    if (!history || !props.rootPath || !desktop) return
    let live = true
    void gitHistory.graph(props.rootPath, 80).then(commits => { if (live) setTree(commits) }).catch(() => { if (live) setTree(null) })
    return () => { live = false }
  }, [history, props.rootPath, head, props.status.branch])
  const lanes = useMemo(() => tree ? graphLayout(tree) : null, [tree])
  const indexed = props.status.changes.filter(change => change.index.trim() && change.index !== '?')
  const changed = props.status.changes.filter(change => change.worktree.trim())
  const box = useRef<HTMLDivElement>(null)
  const done = useMoment(props.committed, 1300) !== null
  // Staged files move up to their list and a new commit lands on top of the history.
  useGlide(box, [...indexed.map(change => 's:' + change.path), '|', ...changed.map(change => 'c:' + change.path), '|', history, head, tree?.[0]?.hash, tree?.length, props.status.branch, props.error].join('\n'), 'translateY(-10px)', 'translateX(14px)')
  function group(label: string, changes: Change[], index: boolean) {
    const list = index ? 's:' : 'c:', other = index ? 'c:' : 's:'
    return <section className="panel-group">
      <h3 data-glide={list}>{label}<span className="flex items-center gap-1">{changes.length > 0 && <IconButton glyph={index ? Minus : Plus} size={13} className="small"
        label={index ? 'Unstage all' : 'Stage all'} disabled={props.busy} onClick={() => props.onStageAll(index)} />}<Roll id={changes.length} text={String(changes.length)} /></span></h3>
      {changes.length ? changes.map(change => {
        const code = (index ? change.index : change.worktree).trim()
        return <div className="panel-row" key={change.path} data-glide={list + change.path} data-glide-from={other + change.path} onContextMenu={event => { event.preventDefault(); props.onContext(event, change, index) }}>
          <button className="panel-row-main" onClick={() => props.onDiff(change, index)} title={'View diff for ' + change.path}>
            <FileIcon path={change.path} size={13} /><span>{fileName(change.path)}</span>
            <span className="help">{parentPath(change.path)}</span>
          </button>
          {!index && <IconButton glyph={Undo2} size={13} className="row-action" label={(change.worktree === '?' ? 'Move to trash: ' : 'Discard changes: ') + change.path}
            disabled={props.busy} onClick={() => props.onDiscard(change)} />}
          <IconButton glyph={index ? Minus : Plus} size={14} className="row-action" label={(index ? 'Unstage ' : 'Stage ') + change.path}
            disabled={props.busy} onClick={() => props.onStage(change, index)} />
          <span className={'status-code code-' + (code === '?' ? 'U' : code)} title={statusLabel[code] ?? code}>{code === '?' ? 'U' : code}</span>
        </div>
      }) : <p className="help" data-glide={list + '|none'}>No files</p>}
    </section>
  }
  return <>
    <div className="side-head"><h2 className="section-label">Git</h2>
      <div className="flex items-center gap-0.5">
        {props.status.branch && <IconButton glyph={GitPullRequestArrow} label="Fetch from remotes" disabled={props.busy} onClick={() => props.onAction('fetch')} />}
        <SpinButton glyph={RefreshCw} label="Refresh Git status" onClick={props.onRefresh} />
      </div>
    </div>
    <div className="sidebar-content git-panel" ref={box}>
      {props.error ? <p className="help">{props.error}</p> : props.status.branch ? <>
        <button className="branch-button" onClick={props.onBranch} disabled={props.busy} title="Switch or create a branch">
          <Icon glyph={GitBranch} size={13} /><span className="truncate">{props.status.branch}</span><Icon glyph={ChevronDown} size={12} />
        </button>
        <form onSubmit={event => { event.preventDefault(); props.onAction('commit') }}>
          <label className="field-label" htmlFor="commit-message">Commit message</label>
          <textarea id="commit-message" className="field resize-y" placeholder="Describe the changes" rows={2} value={props.commit} onChange={event => props.onCommitText(event.target.value)}
            onKeyDown={event => { if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) { event.preventDefault(); event.stopPropagation(); props.onAction('commit') } }} />
          <button className={'text-btn primary commit-btn mt-1 w-full' + (done && !indexed.length ? ' is-done' : '')} type="submit" disabled={!props.commit.trim() || !indexed.length || props.busy}>
            {done && !indexed.length ? <Roll id="done" text="Committed" icon={<Tick />} />
              : <Roll id="commit" text={'Commit' + (indexed.length ? ' ' + indexed.length + (indexed.length === 1 ? ' file' : ' files') : '')} icon={<Icon glyph={GitCommitHorizontal} size={14} />} />}</button>
        </form>
        <div className="mt-2 grid grid-cols-2 gap-2">
          <button className="text-btn" disabled={props.busy} onClick={() => props.onAction('pull')}><Icon glyph={ArrowDownToLine} size={13} /> Pull</button>
          <button className="text-btn" disabled={props.busy} onClick={() => props.onAction('push')}><Icon glyph={ArrowUpFromLine} size={13} /> Push</button>
        </div>
        {group('Staged changes', indexed, true)}
        {group('Changes', changed, false)}
        <section className="panel-group">
          <div className="history-head" data-glide="history">
            <button className="outline-head px-0" onClick={() => setHistory(value => !value)} aria-expanded={history}>
              <Icon glyph={history ? ChevronDown : ChevronRight} size={12} /><Icon glyph={History} size={13} /><span className="section-label">History</span>
            </button>
            {props.onGraph && <button className="quiet-link history-graph" onClick={props.onGraph} title="Every branch's commits, with the lines between them">Graph</button>}
          </div>
          {history && (tree && lanes && tree.length ? <div className="commit-tree">{tree.map((commit, index) => <button key={commit.hash} data-glide={'h:' + commit.hash} className="tree-commit" onClick={props.onGraph}
            title={commit.subject + '\n' + commit.short + ' · ' + commit.author + ' · ' + commit.when + '\nClick for the full graph'}>
            <Lanes row={lanes.rows[index]} width={Math.min(lanes.width, 6)} />
            <span className="tree-commit-text truncate">{commit.refs.filter(ref => ref !== 'HEAD').slice(0, 2).map(ref => <RefLabel key={ref} name={ref} />)}{commit.subject}</span>
            <span className="tree-commit-when">{commit.when.replace(/ ago$/, '')}</span>
          </button>)}</div> : props.log.length ? props.log.map(commit => <div key={commit.hash} data-glide={'h:' + commit.hash} className="commit-row" title={commit.subject + '\n' + commit.author + ' · ' + commit.when}>
            <span className="truncate">{commit.subject}</span>
            <span className="help">{commit.hash} · {commit.author} · {commit.when}</span>
          </div>) : <p className="help">No commits yet.</p>)}
        </section>
      </> : <div className="empty-panel">
        <p className="help">This folder is not a Git repository.</p>
        {desktop && <button className="text-btn primary mt-2" onClick={props.onInit}><Icon glyph={GitBranch} size={13} /> Initialize repository</button>}
      </div>}
    </div>
  </>
}

interface PackageProps {
  state: Packages | null
  busy: boolean
  /** Resolves when it is done, to false when it didn't work. */
  onRefresh: () => unknown
  onOpen: (path: string) => void
  onSearch: (name: string) => Promise<PackageMatch[]>
  onAction: (action: string, name?: string) => void
}

export const isVirtual = (state: Packages | null) => Boolean(state?.environment?.includes('virtual environment'))

export function PackagesPanel(props: PackageProps) {
  const [query, setQuery] = useState('')
  const [results, setResults] = useState<PackageMatch[] | null>(null)
  const [waiting, setWaiting] = useState(false)
  const [error, setError] = useState('')
  const [selected, setSelected] = useState('')
  const pending = useRef(0)
  async function search(event: FormEvent) {
    event.preventDefault()
    if (!query.trim() || waiting) return
    const id = ++pending.current
    setWaiting(true)
    setError('')
    setResults(null)
    try { const found = await props.onSearch(query.trim()); if (id === pending.current) setResults(found) }
    catch (error) { if (id === pending.current) setError(String(error)) }
    finally { if (id === pending.current) setWaiting(false) }
  }
  const installed = props.state?.installed.filter(item => !query || item.name.toLowerCase().includes(query.trim().toLowerCase())) ?? []
  const python = Boolean(props.state?.environment) || !desktop
  return <>
    <div className="side-head"><h2 className="section-label">Packages</h2><SpinButton glyph={RefreshCw} label="Refresh packages" onClick={props.onRefresh} /></div>
    <div className="sidebar-content">
      <form onSubmit={search}>
        <label className="field-label" htmlFor="pypi-search">Find on PyPI</label>
        <div className="flex items-center gap-1">
          <input id="pypi-search" type="search" className="field" placeholder="Package name" value={query} onChange={event => {
            pending.current++; setWaiting(false); setQuery(event.target.value); setResults(null); setError(''); setSelected('')
          }} />
          <IconButton type="submit" glyph={Search} label="Search packages" disabled={!query.trim() || waiting} />
        </div>
      </form>
      {waiting && <p className="help mt-2">Searching PyPI…</p>}
      {error && <p className="form-notice is-error" role="alert">{error}</p>}
      {results && <section className="panel-group">
        <h3>Search results</h3>
        {results.length ? results.map(item => <div key={item.name} className="mb-2">
          <div className="panel-row">
            <button className="panel-row-main" onClick={() => setSelected(selected === item.name ? '' : item.name)}>
              <Icon glyph={Package} size={13} /><span>{item.name}</span><span className="help">{item.version}</span>
            </button>
            <IconButton label={'Install ' + item.name} glyph={Plus} size={14} disabled={!python || props.busy} onClick={() => props.onAction('install', item.name)} />
          </div>
          {selected === item.name && item.summary && <p className="help pl-2">{item.summary}</p>}
        </div>) : <p className="help">No matching package.</p>}
      </section>}
      <section className="panel-group">
        <h3>Manifests</h3>
        {props.state?.manifests.length ? props.state.manifests.map(path => <div className="panel-row" key={path}>
          <button className="panel-row-main" onClick={() => props.onOpen(path)} title={'Open ' + path}><FileIcon path={path} size={13} /><span>{path}</span></button>
          {path !== 'pyproject.toml' && <IconButton glyph={ArrowDownToLine} size={14} disabled={props.busy || (path === 'requirements.txt' && !python)}
            label={path === 'requirements.txt' ? 'Install requirements' : path === 'pom.xml' ? 'Resolve Maven dependencies' : 'Inspect Gradle dependencies'}
            onClick={() => props.onAction(path === 'requirements.txt' ? 'requirements' : path === 'pom.xml' ? 'maven' : 'gradle')} />}
        </div>) : <p className="help">{props.state ? 'No supported manifests found.' : 'Checking workspace…'}</p>}
      </section>
      <section className="panel-group">
        <h3>Installed Python packages</h3>
        {props.state?.environment && <p className="help mb-2">{props.state.environment}</p>}
        {props.state?.environment && !isVirtual(props.state) && <button className="text-btn mb-2 w-full" disabled={props.busy} onClick={() => props.onAction('venv')}
          title="Runs python -m venv .venv in this project"><Icon glyph={Box} size={13} /> Create virtual environment</button>}
        {props.state?.warning && <p className="help mb-2 flex gap-1"><Icon glyph={CircleAlert} />{props.state.warning}</p>}
        {installed.map(item => <div className="panel-row" key={item.name}>
          <div className="panel-row-main" title={item.name}><Icon glyph={Package} size={13} /><span>{item.name}</span><span className="help">{item.version}</span></div>
          <IconButton label={'Remove ' + item.name} glyph={Minus} size={14} onClick={() => props.onAction('remove', item.name)} disabled={props.busy} />
        </div>)}
        {!installed.length && <p className="help">{!desktop ? 'Available in the desktop app.' : !props.state ? 'Checking environment…' : props.state.environment ? 'No matching installed packages.' : 'Python 3 is unavailable.'}</p>}
      </section>
    </div>
  </>
}

export interface PaletteItem {
  id: string
  label: string
  detail?: string
  shortcut?: string
  icon?: LucideIcon
  path?: string
  action: () => void
}

interface PaletteProps {
  commands: PaletteItem[]
  files: Entry[]
  /** What Quick open finds beyond `files`, in a large project. */
  finder: Finder
  onMore: () => void
  onOpen: (path: string) => void
  start: string
  onClose: () => void
  symbols?: (query: string) => Promise<PaletteItem[]>
}

export function Palette({ commands, files, finder, onMore, onOpen, start, onClose, symbols }: PaletteProps) {
  const [query, setQuery] = useState(start)
  // The chosen row, by name: files that join the list later must not move the choice to another one.
  const [picked, setPicked] = useState<string | null>(null)
  const input = useRef<HTMLInputElement>(null)
  const more = useRef<HTMLButtonElement>(null)
  const active = useRef<HTMLButtonElement>(null)
  const backdrop = useRef<HTMLDivElement>(null)
  useExitAnimation(backdrop, 140)
  const search = query.trim().toLowerCase()
  const onlyCommands = search.startsWith('>')
  const onlySymbols = search.startsWith('#')
  const term = onlyCommands || onlySymbols ? search.slice(1).trim() : search
  // Symbols (# or Ctrl+T) come from the language server or a search of the project, as you type.
  const [found, setFound] = useState<{ query: string; items: PaletteItem[] } | null>(null)
  useEffect(() => {
    if (!onlySymbols || !symbols) return
    let current = true
    const timer = setTimeout(() => { void symbols(term).then(items => { if (current) setFound({ query: term, items }) }).catch(() => { if (current) setFound({ query: term, items: [] }) }) }, 140)
    return () => { current = false; clearTimeout(timer) }
  }, [onlySymbols, term])
  const filtered = (items: PaletteItem[]) => items.map(item => ({ item, score: Math.min(score(term, item.label), item.detail ? score(term, item.detail) + 15 : Infinity) }))
    .filter(item => item.score < Infinity).sort((a, b) => a.score - b.score).slice(0, 70).map(({ item }) => item)
  const symbolMatches = onlySymbols ? found?.items ?? [] : []
  const commandMatches = onlySymbols ? [] : filtered(commands)
  const onlyFiles = !onlyCommands && !onlySymbols
  const paths = useMemo(() => files.map(file => file.path).concat(finder.files), [files, finder.files])
  const best = useMemo(() => onlyFiles ? bestFiles(paths, term, 70) : [], [paths, term, onlyFiles])
  const fileMatches: PaletteItem[] = best.map(path => ({ id: path, label: fileName(path), detail: parentPath(path), path, action: () => onOpen(path) }))
  const items = onlySymbols ? symbolMatches : onlyCommands ? commandMatches : fileMatches.concat(commandMatches)
  const nameOf = (item: PaletteItem) => (item.path ? 'file ' : 'command ') + item.id
  const index = Math.max(0, items.findIndex(item => nameOf(item) === picked))
  useEffect(() => { active.current?.scrollIntoView({ block: 'nearest' }) }, [index])
  function choose(item: PaletteItem) {
    onClose()
    item.action()
  }
  function rows(values: PaletteItem[], label: string, offset: number) {
    return !!values.length && <>
      <p className="section-label palette-group">{label}</p>
      {values.map((item, number) => {
        const selected = offset + number === index
        return <button id={'palette-option-' + (offset + number)} key={item.id} ref={selected ? active : undefined} className={'palette-result' + (selected ? ' is-selected' : '')}
          onMouseMove={() => setPicked(nameOf(item))} onClick={() => choose(item)} role="option" aria-selected={selected} tabIndex={-1}>
          {item.path ? <FileIcon path={item.path} /> : item.icon && <Icon glyph={item.icon} />}
          <span className="shrink-0">{item.label}</span>
          {item.detail && <small>{item.detail}</small>}
          {item.shortcut && <kbd className="ml-auto">{item.shortcut}</kbd>}
        </button>
      })}
    </>
  }
  return <div ref={backdrop} className="modal-backdrop" onMouseDown={event => { if (event.target === event.currentTarget) onClose() }}>
    <section className="palette" role="dialog" aria-modal="true" aria-label="Command palette">
      <div className="palette-input">
        <Icon glyph={Search} size={17} />
        <input ref={input} autoFocus spellCheck={false} placeholder="Type a file name or command…" value={query} onChange={event => { setQuery(event.target.value); setPicked(null) }}
          role="combobox" aria-autocomplete="list" aria-expanded="true" aria-controls="palette-results" aria-label="Search files and commands"
          aria-activedescendant={items[index] ? 'palette-option-' + index : undefined}
          onKeyDown={event => {
            if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
              event.preventDefault(); if (items.length) setPicked(nameOf(items[(index + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length]))
            } else if (event.key === 'Enter' && items[index]) {
              event.preventDefault(); choose(items[index])
            } else if (event.key === 'Escape') onClose()
            else if (event.key === 'Tab') { event.preventDefault(); more.current?.focus() }
          }} />
        <button onClick={onClose} title="Close palette" tabIndex={-1}><kbd>Esc</kbd></button>
      </div>
      <div className="palette-results">
        <div id="palette-results" role="listbox" aria-label="Results">
          {rows(symbolMatches, 'Symbols', 0)}
          {rows(fileMatches, 'Files', 0)}
          {rows(commandMatches, 'Commands', fileMatches.length)}
        </div>
        {!items.length && !(onlyFiles && finder.state === 'looking') && <p className="help p-3">{onlySymbols ? (!term ? 'Type the name of a function, class or variable.' : found?.query === term ? 'No symbols match.' : 'Searching…') : 'No matching files or commands.'}</p>}
        {onlyFiles && finder.state !== 'done' && <p className="more-note" role="status">
          {finder.state === 'looking' ? 'Looking through the rest of this project…' : <>
            {finder.state === 'stopped' ? `Looked through the first ${count(finder.looked)} files.` : 'Couldn’t look through the rest of this project.'}
            <button ref={more} type="button" className="more-link" onClick={() => { input.current?.focus(); onMore() }}
              onKeyDown={event => { if (event.key === 'Tab') { event.preventDefault(); input.current?.focus() } else if (event.key === 'Escape') onClose() }}>
              {finder.state === 'stopped' ? 'Keep looking' : 'Try again'}</button>
          </>}
        </p>}
      </div>
      <div className="palette-footer"><span><kbd>↑</kbd> <kbd>↓</kbd> Navigate <kbd className="ml-2">↵</kbd> Open</span><span><kbd>&gt;</kbd> Commands <kbd className="ml-2">#</kbd> Symbols</span></div>
    </section>
  </div>
}

