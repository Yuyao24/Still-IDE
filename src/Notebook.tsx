// Jupyter notebooks (.ipynb): code and Markdown cells, run one at a time in a Python kernel that
// keeps its variables between cells. Outputs (text, tables, images, errors) are saved back into
// the notebook, so it opens the same in Jupyter, VS Code or Colab.
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { undoDepth } from '@codemirror/commands'
import { EditorState, Transaction } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import DOMPurify from 'dompurify'
import { ChevronDown, ChevronUp, CirclePlay, Code2, Eraser, Play, Plus, RotateCcw, Square, Trash2, Type } from 'lucide-react'
import { cellExtensions } from './Editor'
import { renderMarkdown } from './Preview'
import { count, desktop } from './bridge'
import type { Theirs } from './conflicts'
import { Icon, IconButton } from './ui'
import { Roll, TurnButton } from './motion'

type Output =
  | { output_type: 'stream'; name: string; text: string | string[] }
  | { output_type: 'execute_result' | 'display_data'; data: Record<string, string | string[]>; execution_count?: number | null; metadata?: object }
  | { output_type: 'error'; ename: string; evalue: string; traceback: string[] }
interface Cell { id: string; cell_type: 'code' | 'markdown' | 'raw'; source: string; outputs: Output[]; execution_count: number | null; metadata: object }
interface Book { cells: Cell[]; metadata: Record<string, unknown>; nbformat: number; nbformat_minor: number }

const joined = (value: string | string[] | undefined) => Array.isArray(value) ? value.join('') : value ?? ''
const newId = () => Math.random().toString(36).slice(2, 10)

function parse(text: string): Book | string {
  if (!text.trim()) return { cells: [{ id: newId(), cell_type: 'code', source: '', outputs: [], execution_count: null, metadata: {} }], metadata: { kernelspec: { name: 'python3', display_name: 'Python 3', language: 'python' }, language_info: { name: 'python' } }, nbformat: 4, nbformat_minor: 5 }
  try {
    const raw = JSON.parse(text)
    if (!Array.isArray(raw.cells)) return "This file doesn't look like a Jupyter notebook."
    return {
      cells: raw.cells.map((cell: Record<string, unknown>) => ({
        id: typeof cell.id === 'string' ? cell.id : newId(), cell_type: cell.cell_type === 'markdown' || cell.cell_type === 'raw' ? cell.cell_type : 'code',
        source: joined(cell.source as string | string[]), outputs: Array.isArray(cell.outputs) ? cell.outputs as Output[] : [],
        execution_count: typeof cell.execution_count === 'number' ? cell.execution_count : null, metadata: (cell.metadata as object) ?? {},
      })),
      metadata: raw.metadata ?? {}, nbformat: raw.nbformat ?? 4, nbformat_minor: raw.nbformat_minor ?? 5,
    }
  } catch (error) { return 'The notebook could not be read: ' + String((error as Error).message ?? error) }
}

/** Back to nbformat 4: sources and text as lists of lines, as Jupyter writes them. */
function serialize(book: Book) {
  const lines = (text: string) => text.split(/(?<=\n)/)
  return JSON.stringify({
    cells: book.cells.map(cell => cell.cell_type === 'code'
      ? { cell_type: 'code', execution_count: cell.execution_count, id: cell.id, metadata: cell.metadata, outputs: cell.outputs.map(output => output.output_type === 'stream' ? { ...output, text: lines(joined(output.text)) } : output), source: lines(cell.source) }
      : { cell_type: cell.cell_type, id: cell.id, metadata: cell.metadata, source: lines(cell.source) }),
    metadata: book.metadata, nbformat: book.nbformat, nbformat_minor: Math.max(5, book.nbformat_minor),
  }, null, 1) + '\n'
}

/** Tells cells when they come near the part of the notebook on screen, and when they are far from it again. */
class Nearby {
  private observer?: IntersectionObserver
  private cells = new Map<Element, (near: boolean) => void>()
  constructor(private scroller: RefObject<HTMLElement | null>) {}
  watch(element: Element, tell: (near: boolean) => void) {
    if (typeof IntersectionObserver === 'undefined') { tell(true); return () => {} }
    this.observer ??= new IntersectionObserver(entries => { for (const entry of entries) this.cells.get(entry.target)?.(entry.isIntersecting) }, { root: this.scroller.current, rootMargin: '1000px 0px' })
    this.cells.set(element, tell)
    this.observer.observe(element)
    return () => { this.cells.delete(element); this.observer?.unobserve(element) }
  }
}

/** One cell's text. Only cells near the screen (or in use) have a real editor: hundreds of them make a large
 *  notebook slow. The others show their text in the same place and size, and `states` keeps their editor's
 *  state, so undo and the caret are still there when they come back. */
function CellEditor({ id, value, onChange, keys, onFocus, autoFocus, early, nearby, states }: { id: string; value: string; onChange: (text: string) => void; keys: { key: string; run: () => boolean }[]; onFocus: () => void; autoFocus?: boolean
  /** Near the start: has its editor from the first moment. */ early: boolean; nearby: Nearby; states: Map<string, EditorState> }) {
  const box = useRef<HTMLDivElement>(null)
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView | null>(null)
  const latest = useRef({ onChange, keys, onFocus })
  latest.current = { onChange, keys, onFocus }
  // Set while the cell follows outside text, so that change isn't reported back as the person's edit
  // (CodeMirror calls update listeners synchronously inside dispatch).
  const syncing = useRef(false)
  const [near, setNear] = useState(early)
  const [used, setUsed] = useState(Boolean(autoFocus))
  const takeFocus = useRef(Boolean(autoFocus))
  const kept = useRef<EditorState | null>(null)
  const real = near || used
  useEffect(() => box.current ? nearby.watch(box.current, setNear) : undefined, [nearby])
  useLayoutEffect(() => {
    if (!real || !host.current) return
    const editor = new EditorView({
      parent: host.current,
      state: kept.current ?? EditorState.create({ doc: value, extensions: cellExtensions('cell.py', text => { if (!syncing.current) latest.current.onChange(text) }, ['Shift-Enter', 'Mod-Enter', 'Alt-Enter', 'Escape'].map(key => ({ key, run: () => latest.current.keys.find(item => item.key === key)?.run() ?? false })), () => latest.current.onFocus()) }),
    })
    view.current = editor
    states.delete(id)
    if (takeFocus.current) { takeFocus.current = false; editor.focus() }
    return () => { kept.current = editor.state; states.set(id, editor.state); view.current = null; editor.destroy() }
  }, [real])
  // Text changed from outside (cleared, undone elsewhere): follow it.
  useLayoutEffect(() => {
    const editor = view.current
    if (!editor || editor.state.doc.toString() === value) return
    syncing.current = true
    try { editor.dispatch({ changes: { from: 0, to: editor.state.doc.length, insert: value }, annotations: Transaction.addToHistory.of(false) }) }
    finally { syncing.current = false }
  }, [value, real])
  return <div className="nb-editor" ref={box} onFocus={() => setUsed(true)} onBlur={event => {
    // Another window in front leaves the caret where it is.
    if (!event.currentTarget.contains(event.relatedTarget) && !event.currentTarget.contains(document.activeElement)) setUsed(false)
  }}>
    {real ? <div key="editor" ref={host} />
      // Reached with Tab from a long cell: becomes the editor, with the caret in it. (The last line needs something in it to have a height.)
      : <div key="text" className="nb-text" tabIndex={0} role="textbox" aria-multiline="true" onFocus={() => { takeFocus.current = true }}>{value + (value === '' || value.endsWith('\n') ? '\u200b' : '')}</div>}
  </div>
}

/** Outputs over `longOutput` lines show their first and last lines; the notebook file keeps all of them. */
const longOutput = 100, firstLines = 10, lastLines = 5

/** Where the lines after `count` line breaks begin, from the start or (exclusive end) from the end. */
function cut(text: string, count: number, fromEnd = false) {
  let at = fromEnd ? text.length : -1
  for (let found = 0; found < count; found++) at = fromEnd ? text.lastIndexOf('\n', at - 1) : text.indexOf('\n', at + 1)
  return at
}

/** Text a cell printed. `lead`: an error's name, shown in bold before the text. */
function TextOutput({ text: whole, className, lead, onOpen }: { text: string; className: string; lead?: string; onOpen?: (text: string) => void }) {
  const [all, setAll] = useState(false)
  const box = useRef<HTMLDivElement>(null)
  const text = whole.endsWith('\n') ? whole.slice(0, -1) : whole
  const lines = useMemo(() => { let found = 1; for (let at = text.indexOf('\n'); at >= 0; at = text.indexOf('\n', at + 1)) found++; return found }, [text])
  const bold = lead && <b>{lead}</b>
  if (lines <= longOutput) return <pre className={className}>{bold}{whole}</pre>
  // The button that was pressed goes away: focus moves to the one that takes its place.
  const show = (next: boolean) => { setAll(next); requestAnimationFrame(() => box.current?.querySelector('button')?.focus()) }
  const actions = <><button className="more-link" onClick={() => show(!all)}>{all ? 'Show less' : 'Show all'}</button>
    {onOpen && <button className="more-link" onClick={() => onOpen((lead ?? '') + whole)}>Open in a tab</button>}</>
  return <div className="nb-long" ref={box}>
    {all ? <><div className="nb-cut"><span>{count(lines)} lines</span>{actions}</div>
        <pre className={className} tabIndex={0} role="region" aria-label="The whole output">{bold}{whole}</pre></>
      : <><pre className={className + ' is-part'}>{bold}{text.slice(0, cut(text, firstLines))}</pre>
        <div className="nb-cut"><span>{count(lines - firstLines - lastLines)} lines hidden</span>{actions}</div>
        <pre className={className + ' is-part'}>{text.slice(cut(text, lastLines, true) + 1)}</pre></>}
  </div>
}

const OutputView = memo(function OutputView({ output, onOpen }: { output: Output; onOpen?: (text: string) => void }) {
  if (output.output_type === 'stream') return <TextOutput className={'nb-out nb-stream' + (output.name === 'stderr' ? ' is-err' : '')} text={joined(output.text)} onOpen={onOpen} />
  if (output.output_type === 'error') return <TextOutput className="nb-out nb-error" lead={output.ename} text={(output.evalue ? ': ' + output.evalue : '') + (output.traceback.length ? '\n' + output.traceback.map(line => line.replace(/\x1b\[[0-9;]*m/g, '')).join('\n') : '')} onOpen={onOpen} />
  const data = output.data
  if (data['image/png']) return <img className="nb-out nb-image" alt="Output" src={'data:image/png;base64,' + joined(data['image/png']).replace(/\s/g, '')} />
  if (data['image/svg+xml']) return <div className="nb-out nb-html" dangerouslySetInnerHTML={{ __html: DOMPurify.sanitize(joined(data['image/svg+xml']), { USE_PROFILES: { svg: true } }) }} />
  if (data['text/html']) return <div className="nb-out nb-html" dangerouslySetInnerHTML={{ __html: DOMPurify.sanitize(joined(data['text/html'])) }} />
  if (data['text/markdown']) return <div className="nb-out nb-html doc-markdown" dangerouslySetInnerHTML={{ __html: renderMarkdown(joined(data['text/markdown'])) }} />
  return <TextOutput className="nb-out nb-result" text={joined(data['text/plain'])} onOpen={onOpen} />
})

/** What a cell can ask of the notebook. */
interface CellActions {
  current: (index: number) => void; run: (cell: Cell) => void; edit: (cellId: string) => void; change: (cellId: string, change: (cell: Cell) => Cell) => void
  move: (index: number, by: number) => void; remove: (index: number) => void; insert: (at: number, type: Cell['cell_type']) => void
  finish: (cell: Cell, stay?: boolean) => void; next: (index: number) => void
}

/** One cell. Drawn again only when something about it changes, not at every key typed in another. */
const CellView = memo(function CellView({ cell, index, last, current, mark, running, editing, autoFocus, canRun, act, onOpen, nearby, states }: {
  cell: Cell; index: number; last: boolean; current: boolean; /** The number beside it. */ mark: string; running: boolean; editing: boolean; autoFocus: boolean; canRun: boolean
  /** Always the notebook's latest, without being a reason to draw again. */ act: RefObject<CellActions>; onOpen?: (text: string) => void; nearby: Nearby; states: Map<string, EditorState>
}) {
  const reads = cell.cell_type === 'markdown' && !editing
  const html = useMemo(() => !reads ? '' : cell.source.trim() ? renderMarkdown(cell.source) : '<p class="nb-empty">Empty Markdown cell. Double-click or press Enter to write.</p>', [reads, cell.source])
  const edit = () => act.current.edit(cell.id)
  return <section data-cell={cell.id} className={'nb-cell is-' + cell.cell_type + (current ? ' is-current' : '') + (running ? ' is-running' : '')} onMouseDown={() => act.current.current(index)} onFocus={() => act.current.current(index)}>
    <div className="nb-gutter">
      {cell.cell_type === 'code' && <>
        <button className="nb-run" title="Run this cell (Shift+Enter)" disabled={!canRun} onClick={() => act.current.run(cell)}><Icon glyph={running ? Square : Play} size={11} /></button>
        <span className="nb-count">{mark}</span>
      </>}
    </div>
    <div className="nb-body">
      {reads
        ? <div className="nb-markdown doc-markdown" role="group" aria-label="Markdown cell" aria-description="Press Enter to edit" tabIndex={0} onDoubleClick={edit} title="Double-click or press Enter to edit"
            onKeyDown={event => { if (event.key === 'Enter' && event.target === event.currentTarget && !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) { event.preventDefault(); edit() } }}
            dangerouslySetInnerHTML={{ __html: html }} />
        : <CellEditor id={cell.id} value={cell.source} autoFocus={autoFocus} early={index < 8} nearby={nearby} states={states} onFocus={() => act.current.current(index)} onChange={source => act.current.change(cell.id, value => ({ ...value, source }))} keys={[
            { key: 'Shift-Enter', run: () => { act.current.finish(cell); act.current.next(index); return true } },
            { key: 'Mod-Enter', run: () => { act.current.finish(cell, true); return true } },
            { key: 'Alt-Enter', run: () => { act.current.finish(cell); act.current.insert(index + 1, 'code'); return true } },
            { key: 'Escape', run: () => { if (cell.cell_type === 'markdown') { act.current.finish(cell, true); return true } return false } },
          ]} />}
      {cell.cell_type === 'code' && cell.outputs.length > 0 && <div className="nb-outputs">{cell.outputs.map((output, number) => <OutputView key={number} output={output} onOpen={onOpen} />)}</div>}
    </div>
    <div className="nb-tools">
      <IconButton glyph={cell.cell_type === 'code' ? Type : Code2} label={cell.cell_type === 'code' ? 'Make this a Markdown cell' : 'Make this a code cell'} onClick={() => act.current.change(cell.id, value => ({ ...value, cell_type: value.cell_type === 'code' ? 'markdown' : 'code', outputs: [] }))} />
      <IconButton glyph={ChevronUp} label="Move up" disabled={index === 0} onClick={() => act.current.move(index, -1)} />
      <IconButton glyph={ChevronDown} label="Move down" disabled={last} onClick={() => act.current.move(index, 1)} />
      <IconButton glyph={Trash2} label="Delete cell" onClick={() => act.current.remove(index)} />
    </div>
    <div className="nb-add">
      <button onClick={() => act.current.insert(index + 1, 'code')}><Icon glyph={Plus} size={11} />Code</button>
      <button onClick={() => act.current.insert(index + 1, 'markdown')}><Icon glyph={Plus} size={11} />Markdown</button>
    </div>
  </section>
})

const sourceNames: Record<Theirs['source'], string> = { disk: 'Version on disk', agent: 'Assistant\u2019s version', pane: 'Version from another view', restored: 'Version brought back from last time' }

/** A deleted cell, with where it was (after which cell, or at which place) and how many edits each other cell could
 *  undo at the time: edits made since are undone before the cell comes back. */
interface Deleted { cell: Cell; after: string | null; index: number; depths: Map<string, number> }
/** Kept outside the view, so a deleted cell can still be brought back after looking at another tab. */
const deletedCells = new Map<string, Deleted[]>()

/** `onChange(text, base)`: `base` is the text this view last had from the tab, so an edit made against
 *  older text can't overwrite newer text (see conflicts.ts). `theirs`: other versions waiting for a
 *  choice, shown in a banner; `onResolve` keeps one (null keeps the text on screen). `registerFlush`
 *  lets the editor collect edits still waiting for the debounce before it saves, closes or replaces. */
export function Notebook({ text, path, rootPath, canRun, allow, why, onChange, tabId, theirs, onResolve, registerFlush, onOpenOutput }: {
  text: string; path: string; rootPath: string; canRun: boolean; /** Asked before Python starts. */ allow?: () => Promise<boolean>; why?: string; onChange: (text: string, base: string) => void
  tabId?: string; theirs?: Theirs[]; onResolve?: (keep: string | null) => void; registerFlush?: (tabId: string, flush: () => void) => () => void
  /** Shows a long output in a tab of its own. */ onOpenOutput?: (text: string) => void
}) {
  const [book, setBook] = useState<Book | null>(() => { const first = parse(text); return typeof first === 'string' ? null : first })
  const [current, setCurrent] = useState(0)
  const [editing, setEditing] = useState<string | null>(null)
  const [kernel, setKernel] = useState<'off' | 'starting' | 'idle' | 'busy' | 'dead'>('off')
  const [version, setVersion] = useState('')
  const [queue, setQueue] = useState<string[]>([])
  const [focusId, setFocusId] = useState<string | null>(null)
  const id = useMemo(() => 'nb-' + Math.random().toString(36).slice(2), [])
  const cellList = useRef<HTMLDivElement>(null)
  const nearby = useMemo(() => new Nearby(cellList), [])
  /** The state of the cell editors that aren't there now. */
  const states = useMemo(() => new Map<string, EditorState>(), [])
  const openRef = useRef(onOpenOutput)
  openRef.current = onOpenOutput
  const openOutput = useCallback((text: string) => openRef.current?.(text), [])
  const counter = useRef(Math.max(0, ...(book?.cells.map(cell => cell.execution_count ?? 0) ?? [0])))
  /** The run that goes on although it was interrupted. */
  const [stuck, setStuck] = useState<number | null>(null)
  const stuckTimer = useRef<ReturnType<typeof setTimeout>>(undefined)
  useEffect(() => () => clearTimeout(stuckTimer.current), [])
  const bookRef = useRef(book)
  bookRef.current = book
  // The queue is read from kernel events, which can arrive before React re-renders, so the ref is
  // updated together with the state (never from a render).
  const queueRef = useRef<string[]>([])
  const setQueueNow = (next: string[]) => { queueRef.current = next; setQueue(next) }

  // Edits are written back to the tab (as notebook JSON) a moment after they stop.
  const changed = useRef(false)
  const pending = useRef<{ timer: ReturnType<typeof setTimeout>; book: Book } | null>(null)
  const onChangeRef = useRef(onChange)
  onChangeRef.current = onChange
  /** The text last exchanged with the tab: sent by this view, or received from it. Every edit names it
   *  as its base. */
  const sent = useRef(text)
  const emit = (next: Book) => {
    const out = serialize(next)
    const base = sent.current
    sent.current = out
    onChangeRef.current(out, base)
  }
  /** Hands the waiting edit to the tab now. */
  const flushNow = () => {
    const waiting = pending.current
    if (!waiting) return
    clearTimeout(waiting.timer)
    pending.current = null
    emit(waiting.book)
  }
  const flushRef = useRef(flushNow)
  flushRef.current = flushNow
  useEffect(() => {
    if (!book || !changed.current) return
    const timer = setTimeout(() => { pending.current = null; emit(book) }, 250)
    pending.current = { timer, book }
    return () => clearTimeout(timer)
  }, [book])
  // The editor asks for waiting edits before it saves, closes, switches view or replaces the text.
  // Unmounting hands them over first, then stops answering, then unregisters.
  const mounted = useRef(false)
  useEffect(() => {
    mounted.current = true
    const unregister = tabId && registerFlush ? registerFlush(tabId, () => { if (mounted.current) flushRef.current() }) : () => {}
    return () => { flushRef.current(); mounted.current = false; unregister() }
  }, [tabId, registerFlush])
  // Saving right after a run (or an edit) writes what's on screen: the waiting change goes to the tab first.
  useEffect(() => {
    const flush = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 's') return
      flushRef.current()
    }
    addEventListener('keydown', flush, true)
    return () => removeEventListener('keydown', flush, true)
  }, [])
  // The tab's text changed elsewhere (another pane, the disk, a choice between versions). Our own text
  // coming back is ignored. A waiting edit goes first, against the text it was made on, so it can't
  // overwrite the new text (it becomes a version to choose from); then the view shows the new text.
  // The kernel keeps running.
  useEffect(() => {
    if (text === sent.current) return
    flushRef.current()
    sent.current = text
    const next = parse(text)
    changed.current = false
    setBook(typeof next === 'string' ? null : next)
  }, [text])
  function update(next: (book: Book) => Book) { changed.current = true; setBook(previous => previous ? next(previous) : previous) }
  const setCell = (cellId: string, change: (cell: Cell) => Cell) => update(value => ({ ...value, cells: value.cells.map(cell => cell.id === cellId ? change(cell) : cell) }))

  useEffect(() => {
    if (!desktop) return
    const stop = listen<{ id: string; cell?: string; kind: string; name?: string; text?: string; mime?: string; data?: string; message?: string; traceback?: string[]; ok?: boolean }>('notebook-event', ({ payload }) => {
      if (payload.id !== id) return
      const cellId = payload.cell ?? ''
      if (payload.kind === 'exit') { setKernel('dead'); setQueueNow([]); return }
      if (payload.kind === 'stream') setCell(cellId, cell => {
        const last = cell.outputs.at(-1)
        if (last?.output_type === 'stream' && last.name === payload.name) return { ...cell, outputs: [...cell.outputs.slice(0, -1), { ...last, text: joined(last.text) + payload.text }] }
        return { ...cell, outputs: [...cell.outputs, { output_type: 'stream', name: payload.name ?? 'stdout', text: payload.text ?? '' }] }
      })
      if (payload.kind === 'result' || payload.kind === 'display') setCell(cellId, cell => ({ ...cell, outputs: [...cell.outputs, {
        output_type: payload.kind === 'result' ? 'execute_result' : 'display_data', metadata: {},
        data: { [payload.mime ?? 'text/plain']: payload.data ?? '', ...(payload.text && payload.mime !== 'text/plain' ? { 'text/plain': payload.text } : {}) },
        ...(payload.kind === 'result' ? { execution_count: cell.execution_count } : {}),
      } as Output] }))
      if (payload.kind === 'error') setCell(cellId, cell => ({ ...cell, outputs: [...cell.outputs, { output_type: 'error', ename: payload.name ?? 'Error', evalue: payload.message ?? '', traceback: payload.traceback ?? [] }] }))
      if (payload.kind === 'done') {
        const rest = queueRef.current.filter(item => item !== cellId)
        // An error stops the cells queued after it, as in Jupyter.
        setQueueNow(payload.ok ? rest : [])
        if (payload.ok && rest.length) send(rest[0]); else setKernel('idle')
      }
    })
    return () => { void stop.then(unlisten => unlisten()); void invoke('notebook_stop', { id }).catch(() => {}) }
  }, [])

  /** `again`: it was just stopped, whatever this render still says. */
  async function ensureKernel(again = false) {
    if (!again && (kernel === 'idle' || kernel === 'busy')) return true
    if (allow && !await allow()) return false
    setKernel('starting')
    try { setVersion(await invoke<string>('notebook_start', { rootPath, path, id })); setKernel('idle'); return true }
    catch (error) { setKernel('dead'); setVersion(String(error)); return false }
  }
  function send(cellId: string) {
    const cell = bookRef.current?.cells.find(item => item.id === cellId)
    if (!cell) return
    counter.current += 1
    const count = counter.current
    setCell(cellId, value => ({ ...value, outputs: [], execution_count: count }))
    setKernel('busy')
    void invoke('notebook_run', { id, cell: cellId, code: cell.source }).catch(() => setKernel('dead'))
  }
  async function run(cellIds: string[]) {
    const code = cellIds.filter(cellId => bookRef.current?.cells.find(cell => cell.id === cellId)?.cell_type === 'code')
    if (!code.length || !canRun) return
    if (!await ensureKernel()) return
    const busy = queueRef.current.length > 0
    setQueueNow([...queueRef.current, ...code.filter(item => !queueRef.current.includes(item))])
    if (!busy) send(code[0])
  }
  /** A restart shows that it goes on, and for a moment that it is over. */
  const [restarting, setRestarting] = useState<'now' | 'done' | null>(null)
  useEffect(() => {
    if (restarting !== 'done') return
    const timer = setTimeout(() => setRestarting(null), 2400)
    return () => clearTimeout(timer)
  }, [restarting])
  async function restart() {
    if (restarting === 'now') return
    setRestarting('now')
    await invoke('notebook_stop', { id }).catch(() => {})
    clearTimeout(stuckTimer.current); setStuck(null)
    setQueueNow([]); setKernel('off'); counter.current = 0
    setRestarting(await ensureKernel(true) ? 'done' : null)
  }
  async function interrupt() {
    const count = counter.current
    const ok = await invoke<boolean>('notebook_interrupt', { id }).catch(() => false)
    if (!ok) { await restart(); return }
    // Some calls can't be interrupted (waiting for another program on Windows, say): say what does stop them.
    clearTimeout(stuckTimer.current)
    stuckTimer.current = setTimeout(() => setStuck(count), 3000)
  }
  function insert(at: number, type: Cell['cell_type']) {
    const cell: Cell = { id: newId(), cell_type: type, source: '', outputs: [], execution_count: null, metadata: {} }
    update(value => ({ ...value, cells: [...value.cells.slice(0, at), cell, ...value.cells.slice(at)] }))
    setCurrent(at)
    setFocusId(cell.id)
    if (type === 'markdown') setEditing(cell.id)
  }
  /** Puts the keyboard in a cell: in its text, or on a Markdown cell as it reads. */
  function focusCell(cellId: string) {
    requestAnimationFrame(() => {
      const cell = cellList.current?.querySelector(`[data-cell="${CSS.escape(cellId)}"]`)
      cell?.querySelector<HTMLElement>('.nb-editor .cm-content, .nb-text, .nb-markdown')?.focus()
    })
  }
  /** Runs a cell, or shows a Markdown cell as it reads again. `stay`: the keyboard doesn't go on to another cell. */
  function finish(cell: Cell, stay = false) {
    if (cell.cell_type === 'markdown') { setEditing(null); if (stay) focusCell(cell.id) } else void run([cell.id])
  }
  function edit(cellId: string) { setEditing(cellId); setFocusId(cellId) }
  function move(index: number, by: number) {
    update(value => {
      const cells = value.cells.slice()
      const target = index + by
      if (target < 0 || target >= cells.length) return value
      ;[cells[index], cells[target]] = [cells[target], cells[index]]
      return { ...value, cells }
    })
    setCurrent(index + by)
  }

  const root = useRef<HTMLDivElement>(null)
  const deletedKey = rootPath + '\n' + (tabId ?? path)
  /** The cell editor an element is in, and its cell. */
  const editorOf = (element: Element) => {
    const dom = element.closest<HTMLElement>('.cm-editor'), cell = element.closest<HTMLElement>('.nb-cell')?.dataset.cell
    const editor = dom && EditorView.findFromDOM(dom)
    return editor && cell ? { cell, editor } : null
  }
  function remove(index: number) {
    const cells = bookRef.current?.cells ?? []
    if (cells.length < 2) return
    const cell = cells[index]
    const depths = new Map([...states].map(([id, state]) => [id, undoDepth(state)] as const).concat([...root.current?.querySelectorAll('.cm-editor') ?? []].flatMap(element => {
      const found = editorOf(element)
      return found ? [[found.cell, undoDepth(found.editor.state)] as const] : []
    })))
    deletedCells.set(deletedKey, [...deletedCells.get(deletedKey) ?? [], { cell, after: cells[index - 1]?.id ?? null, index, depths }].slice(-50))
    // Waiting to run: it never will. One that is running finishes first.
    if (queueRef.current.indexOf(cell.id) > 0) setQueueNow(queueRef.current.filter(item => item !== cell.id))
    update(value => ({ ...value, cells: value.cells.filter(item => item.id !== cell.id) }))
    setCurrent(Math.min(index, cells.length - 2))
    // The button that was pressed is gone; undo is heard from the notebook.
    root.current?.focus({ preventScroll: true })
  }
  /** Brings back the cell deleted last. False when there is none. */
  function restore() {
    const list = [...deletedCells.get(deletedKey) ?? []]
    const cells = bookRef.current?.cells ?? []
    let last = list.pop()
    // Already back another way (an earlier version of the file, the other pane).
    while (last && cells.some(cell => cell.id === last!.cell.id)) last = list.pop()
    deletedCells.set(deletedKey, list)
    if (!last) return false
    const { cell, after, index } = last
    const before = cells.findIndex(item => item.id === after)
    const at = after === null ? 0 : before >= 0 ? before + 1 : Math.min(index, cells.length)
    update(value => ({ ...value, cells: [...value.cells.slice(0, at), cell, ...value.cells.slice(at)] }))
    setCurrent(at)
    requestAnimationFrame(() => root.current?.querySelectorAll('.nb-cell')[at]?.scrollIntoView({ block: 'nearest' }))
    return true
  }
  /** Ctrl+Z brings a deleted cell back, unless the cell being edited has newer edits of its own to undo. */
  function undoDelete(event: React.KeyboardEvent) {
    if (!(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.key.toLowerCase() !== 'z') return
    const target = event.target as Element
    const editing = editorOf(target)
    if (!editing && target.closest('input, textarea, [contenteditable="true"]')) return
    const last = deletedCells.get(deletedKey)?.at(-1)
    if (!last || (editing && undoDepth(editing.editor.state) > (last.depths.get(editing.cell) ?? 0))) return
    if (restore()) { event.preventDefault(); event.stopPropagation() }
  }

  const act = useRef<CellActions>(null!)
  act.current = {
    current: setCurrent, run: cell => { void run([cell.id]) }, edit, change: setCell, move, remove, insert, finish,
    next: index => { if (!book || index === book.cells.length - 1) insert(index + 1, 'code'); else { setCurrent(index + 1); focusCell(book.cells[index + 1].id) } },
  }

  const versions = theirs ?? []
  const banner = versions.length > 0 && <div className="nb-conflict" role="alert">
    <p>This notebook changed somewhere else while you had unsaved changes. Both are kept: choose which to keep. The others are copied to local history first.</p>
    <div className="nb-conflict-actions">
      <button className="text-btn primary" disabled={!onResolve} onClick={() => { flushNow(); onResolve?.(null) }}>Keep mine</button>
      {versions.map(item => <button key={item.id} className="text-btn" disabled={!onResolve} title={new Date(item.at).toLocaleTimeString()}
        onClick={() => { flushNow(); onResolve?.(item.id) }}>Use {sourceNames[item.source].charAt(0).toLowerCase() + sourceNames[item.source].slice(1)}</button>)}
    </div>
  </div>
  if (!book) { const problem = parse(text); return <div className="nb">{banner}<p className="doc-message">{typeof problem === 'string' ? problem : ''} Use the Edit view to see the raw file.</p></div> }
  const status = !canRun ? why : kernel === 'off' ? 'Kernel starts when you run a cell' : kernel === 'starting' ? 'Starting Python…' : kernel === 'dead' ? (version.includes('not found') ? version : 'Kernel stopped. Run a cell to start it again.') : kernel === 'busy' && stuck === counter.current ? 'Still running. Restart the kernel to stop it (clears variables).' : (kernel === 'busy' ? 'Running… · ' : 'Idle · ') + version
  // Running a cell straight after is newer news than the restart.
  const phase = restarting === 'done' && kernel !== 'idle' ? null : restarting

  return <div className="nb" ref={root} tabIndex={-1} onKeyDownCapture={undoDelete}>
    <div className="nb-bar">
      <button className="text-btn primary" disabled={!canRun || kernel === 'starting'} onClick={() => { void run(book.cells.map(cell => cell.id)) }}><Icon glyph={CirclePlay} size={13} />Run all</button>
      <IconButton glyph={Square} label="Interrupt" disabled={kernel !== 'busy'} onClick={() => { void interrupt() }} />
      <TurnButton glyph={RotateCcw} back label="Restart the kernel (clears variables)" busy={restarting === 'now'} failed={kernel === 'dead' || kernel === 'off'} disabled={!canRun || restarting === 'now'} onClick={() => { void restart() }} />
      <IconButton glyph={Eraser} label="Clear all outputs" onClick={() => update(value => ({ ...value, cells: value.cells.map(cell => ({ ...cell, outputs: [], execution_count: null })) }))} />
      <span className={'nb-status is-' + (restarting === 'now' ? 'busy' : kernel) + (restarting === 'done' ? ' is-back' : '')}><i /><Roll id={phase ?? ''} text={phase === 'now' ? 'Restarting…' : phase === 'done' ? 'Restarted, variables cleared' : status ?? ''} /></span>
      {restarting && <span className={'nb-track is-' + restarting} aria-hidden="true" />}
    </div>
    {banner}
    <div className="nb-cells" ref={cellList}>
      {book.cells.map((cell, index) => {
        const running = queue[0] === cell.id && kernel === 'busy'
        return <CellView key={cell.id} cell={cell} index={index} last={index === book.cells.length - 1} current={index === current} running={running}
          mark={running ? '[*]' : queue.includes(cell.id) ? '[…]' : cell.execution_count ? `[${cell.execution_count}]` : '[ ]'}
          editing={editing === cell.id} autoFocus={focusId === cell.id} canRun={canRun} act={act} onOpen={onOpenOutput && openOutput} nearby={nearby} states={states} />
      })}
    </div>
  </div>
}
