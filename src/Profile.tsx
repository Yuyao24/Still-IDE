// The profiler's results: a flame graph (each bar a function, as wide as the time spent in it and
// everything it called; callers above callees) and a table of where time went in each function
// itself. Click a bar to zoom into it; double-click a bar or a row to open that line.
import { useMemo, useState } from 'react'
import { Flame, Play, TriangleAlert } from 'lucide-react'
import { tabKeys } from './focus'
import { Icon } from './ui'

/** What tracemalloc found: the lines holding the most memory at the end, and the peak. */
export interface MemoryData { kind: 'memory'; elapsed: number; current: number; peak: number; top: { file: string; line: number; size: number; count: number; mine: boolean; code: string }[] }
const bytes = (value: number) => value >= 1048576 ? (value / 1048576).toFixed(1) + ' MB' : value >= 1024 ? (value / 1024).toFixed(1) + ' KB' : value + ' B'

export interface ProfileData {
  kind?: 'time'
  elapsed: number
  interval: number
  frames: { name: string; file: string; line: number; mine: boolean }[]
  samples: { stack: number[]; count: number }[]
}
interface Node { key: string; frame: number; total: number; self: number; children: Map<string, Node> }

function build(data: ProfileData): Node {
  const root: Node = { key: 'root', frame: -1, total: 0, self: 0, children: new Map() }
  for (const sample of data.samples) {
    root.total += sample.count
    let node = root
    for (const id of sample.stack) {
      const key = String(id)
      let child = node.children.get(key)
      if (!child) { child = { key: node.key + '/' + key, frame: id, total: 0, self: 0, children: new Map() }; node.children.set(key, child) }
      child.total += sample.count
      node = child
    }
    node.self += sample.count
  }
  return root
}

const ROW = 22
/** The flame graph laid out as positioned bars: x and width as fractions of the zoomed node. */
function bars(node: Node, total: number) {
  const out: { node: Node; depth: number; x: number; width: number }[] = []
  const walk = (current: Node, depth: number, x: number) => {
    const sorted = [...current.children.values()].sort((a, b) => b.total - a.total)
    let offset = x
    for (const child of sorted) {
      const width = child.total / total
      if (width > 0.002) out.push({ node: child, depth, x: offset, width })
      walk(child, depth + 1, offset)
      offset += width
    }
  }
  walk(node, 0, 0)
  return out
}

function hue(text: string) {
  let hash = 0
  for (const char of text) hash = (hash * 31 + char.charCodeAt(0)) | 0
  return Math.abs(hash) % 40
}

/** The profiler's header: which kind of profile (Time or Memory, as quiet tabs), what it found, and Run again. */
function ProfileHead({ memory, running, canRun, onRun, onMode, children, extra, first }: { memory: boolean; running: boolean; canRun: boolean; onRun: (memory: boolean) => void; onMode: (memory: boolean) => void; children: React.ReactNode; extra?: React.ReactNode; /** Nothing recorded yet: the page has its own button. */ first?: boolean }) {
  return <div className="dbg-bar prof-head">
    <span className="prof-modes" role="tablist" aria-label="Kind of profile" onKeyDown={event => { tabKeys(event, true) }}>
      <button role="tab" tabIndex={memory ? -1 : 0} aria-selected={!memory} className={!memory ? 'is-active' : ''} disabled={!canRun || running} onClick={() => onMode(false)} title="Where the time goes (flame graph)">Time</button>
      <button role="tab" tabIndex={memory ? 0 : -1} aria-selected={memory} className={memory ? 'is-active' : ''} disabled={!canRun || running} onClick={() => onMode(true)} title="Which lines hold memory">Memory</button>
    </span>
    <span className="dbg-status">{children}</span>
    {extra}
    {!first && <button className="text-btn prof-run" disabled={!canRun || running} onClick={() => onRun(memory)}><Icon glyph={Play} size={12} />{running ? 'Running…' : 'Run again'}</button>}
  </div>
}

interface PanelProps {
  path: string | null; running: boolean; canRun: boolean; why?: string
  onRun: (memory: boolean) => void; onOpen: (file: string, line: number) => void
}

/** `memory`: the Memory tab is open. Recording memory slows a program a lot, so that tab says so and
 *  waits for a click, unless it has a result already. */
export function ProfilePanel({ data, file, memory, onMemory, ...rest }: PanelProps & { data: ProfileData | MemoryData | null; /** The file a run would record. */ file: string | null; memory: boolean; onMemory: (memory: boolean) => void }) {
  const recorded = data?.kind === 'memory' ? data : null
  const timed = data && data.kind !== 'memory' ? data : null
  const onMode = (next: boolean) => {
    if (next === memory) return
    onMemory(next)
    if (!next && !timed) rest.onRun(false)
  }
  if (!memory) return <TimePanel {...rest} data={timed} onMode={onMode} />
  if (recorded) return <MemoryPanel {...rest} data={recorded} onMode={onMode} />
  return <div className="profile">
    <ProfileHead memory first running={rest.running} canRun={rest.canRun} onRun={rest.onRun} onMode={onMode}>{rest.running ? 'Running and recording allocations…' : rest.canRun ? file : rest.why}</ProfileHead>
    {!rest.running && <div className="prof-warning"><Icon glyph={TriangleAlert} size={14} /><div>
      <p>Recording memory makes a program much slower, often 10 to 20 times, and it needs more memory while it runs. The results are still right.</p>
      <button className="text-btn primary" disabled={!rest.canRun} onClick={() => rest.onRun(true)}><Icon glyph={Play} size={12} />Record memory</button>
    </div></div>}
  </div>
}

function MemoryPanel({ data, path, running, canRun, onRun, onMode, onOpen }: PanelProps & { data: MemoryData; onMode: (memory: boolean) => void }) {
  const largest = Math.max(1, ...data.top.map(item => item.size))
  return <div className="profile">
    <ProfileHead memory running={running} canRun={canRun} onRun={onRun} onMode={onMode}>{running ? 'Running and recording allocations…' : `${path ?? ''} · peak ${bytes(data.peak)} · ${bytes(data.current)} still held at the end · ${data.elapsed.toFixed(data.elapsed < 1 ? 2 : 1)} s, slowed by recording`}</ProfileHead>
    <div className="profile-body">
      <p className="flame-hover">Lines that allocated the memory still held when the program ended, largest first. Double-click a row to open the line.</p>
      <table className="profile-table memory-table">
        <thead><tr><th scope="col">Where</th><th scope="col">Code</th><th scope="col">Held</th><th scope="col">Blocks</th></tr></thead>
        <tbody>{data.top.map((item, index) => <tr key={index} className={item.mine ? 'is-mine' : ''} onDoubleClick={() => onOpen(item.file, item.line)}>
          <td>{item.file.split(/[\\/]/).slice(-2).join('/')}:{item.line}</td>
          <td className="memory-code">{item.code}</td>
          <td><span className="memory-bar" style={{ width: Math.max(2, item.size / largest * 64) + 'px' }} />{bytes(item.size)}</td>
          <td>{item.count}</td>
        </tr>)}</tbody>
      </table>
    </div>
  </div>
}

function TimePanel({ data, path, running, canRun, why, onRun, onMode, onOpen }: PanelProps & { data: ProfileData | null; onMode: (memory: boolean) => void }) {
  const tree = useMemo(() => data ? build(data) : null, [data])
  const [focus, setFocus] = useState<string | null>(null)
  const [hover, setHover] = useState<Node | null>(null)
  const zoomed = useMemo(() => {
    if (!tree) return null
    if (!focus) return tree
    const find = (node: Node): Node | null => node.key === focus ? node : [...node.children.values()].reduce<Node | null>((found, child) => found ?? find(child), null)
    return find(tree) ?? tree
  }, [tree, focus])
  const laid = useMemo(() => zoomed ? bars({ ...zoomed, children: zoomed === tree ? zoomed.children : new Map([[zoomed.key, zoomed]]) }, zoomed.total || 1) : [], [zoomed, tree])
  const seconds = (count: number) => data ? (count / Math.max(1, tree?.total ?? 1)) * data.elapsed : 0
  const top = useMemo(() => {
    if (!data || !tree) return []
    const selfBy = new Map<number, number>()
    const totalBy = new Map<number, number>()
    for (const sample of data.samples) {
      const last = sample.stack.at(-1)
      if (last !== undefined) selfBy.set(last, (selfBy.get(last) ?? 0) + sample.count)
      for (const id of new Set(sample.stack)) totalBy.set(id, (totalBy.get(id) ?? 0) + sample.count)
    }
    return [...selfBy.entries()].sort((a, b) => b[1] - a[1]).slice(0, 12).map(([id, self]) => ({ id, frame: data.frames[id], self, total: totalBy.get(id) ?? self }))
  }, [data, tree])
  const label = (node: Node) => data?.frames[node.frame]
  const depth = laid.reduce((max, bar) => Math.max(max, bar.depth + 1), 0)
  const shown = hover ? label(hover) : null
  return <div className="profile">
    <ProfileHead memory={false} running={running} canRun={canRun} onRun={onRun} onMode={onMode} extra={focus && <button className="text-btn" onClick={() => setFocus(null)}>Show everything</button>}>
      {running ? 'Running under the profiler…' : !data ? (canRun ? 'Runs the file and samples where time goes, about 500 times a second.' : why)
        : `${path ?? ''} · ${data.elapsed.toFixed(2)} s, about a fifth slower than usual · ${tree?.total ?? 0} samples`}
    </ProfileHead>
    {!data ? <p className="dbg-empty tests-empty"><Icon glyph={Flame} size={13} /> {canRun ? 'Profile a Python file to see a flame graph of where its time goes.' : why}</p> : <div className="profile-body">
      <div className="flame" style={{ height: Math.max(depth, 1) * ROW + 4 }} onMouseLeave={() => setHover(null)}>
        {laid.map(bar => {
          const frame = label(bar.node)
          if (!frame) return null
          const mine = frame.mine
          return <button key={bar.node.key} className={'flame-bar' + (mine ? ' is-mine' : '')}
            style={{ left: bar.x * 100 + '%', width: `calc(${bar.width * 100}% - 1px)`, top: bar.depth * ROW, ['--flame-hue' as string]: mine ? 20 + hue(frame.file) : 0 }}
            onMouseEnter={() => setHover(bar.node)} onClick={() => setFocus(bar.node.key)} onDoubleClick={() => onOpen(frame.file, frame.line)}
            title={`${frame.name} · ${frame.file}:${frame.line}`}>
            <span>{frame.name}</span>
          </button>
        })}
      </div>
      <p className="flame-hover">{shown && hover ? <><b>{shown.name}</b> · {shown.file}:{shown.line} · {seconds(hover.total).toFixed(3)} s with what it calls ({Math.round(hover.total / Math.max(1, zoomed?.total ?? 1) * 100)}%) · {seconds(hover.self).toFixed(3)} s in itself</> : 'Hover a bar for details; click to zoom in, double-click to open the line.'}</p>
      <table className="profile-table">
        <thead><tr><th scope="col">Function</th><th scope="col">Where</th><th scope="col">Itself</th><th scope="col">With calls</th></tr></thead>
        <tbody>
          {top.map(row => <tr key={row.id} onDoubleClick={() => onOpen(row.frame.file, row.frame.line)} className={row.frame.mine ? 'is-mine' : ''}>
            <td>{row.frame.name}</td><td>{row.frame.file.split(/[\\/]/).slice(-2).join('/')}:{row.frame.line}</td>
            <td>{seconds(row.self).toFixed(3)} s</td><td>{seconds(row.total).toFixed(3)} s</td>
          </tr>)}
        </tbody>
      </table>
    </div>}
  </div>
}
