import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { overlayOpen } from './ui'

export interface OverviewCard { key: string; title: string; note?: string; wide?: boolean; hidden?: boolean; current?: boolean; full?: boolean; fullLabel?: string; body: ReactNode; code?: string; kind?: 'file' | 'tool' }
export interface OverviewSpace { id: string; label: string; kind: 'home' | 'project' | 'server'; current?: boolean; preview?: string[] }
export interface OverviewLayout { id: string; label: string }

interface Props {
  title: string
  cards: OverviewCard[]
  spaces: OverviewSpace[]
  layouts: OverviewLayout[]
  layout: string | null
  onJump: (key: string) => void
  onToggle: (key: string) => void
  onFullscreen: (key: string) => void
  onSpace: (id: string) => void
  onNewSpace: () => void
  onLayout: (id: string) => void
  onSaveLayout: () => void
  onClose: () => void
  /** Plays the closing animation (the parent unmounts the overview when it's done). */
  closing?: boolean
}

/** Everything in the workspace at once, like a desk seen from above: the open files in a row (the one
 *  you're in largest, the rest scrolling sideways), and the tools in a row beneath. */
export function Overview(props: Props) {
  const grid = useRef<HTMLDivElement>(null)
  const strip = useRef<HTMLDivElement>(null)
  const files = props.cards.filter(card => card.kind !== 'tool')
  const tools = props.cards.filter(card => card.kind === 'tool')
  // The other files scroll sideways beside the current one, gliding: a wheel (or a vertical swipe) eases
  // toward where it's heading; a sideways trackpad swipe scrolls natively. The ends fade instead of cutting off.
  const [edges, setEdges] = useState({ left: false, right: false })
  useEffect(() => {
    const row = strip.current
    if (!row) return
    let target = row.scrollLeft, frame = 0
    const mark = () => setEdges({ left: row.scrollLeft > 2, right: row.scrollLeft < row.scrollWidth - row.clientWidth - 2 })
    const glide = () => {
      const gap = target - row.scrollLeft, before = row.scrollLeft
      if (Math.abs(gap) < 1.5) { row.scrollLeft = target; frame = 0; mark(); return }
      // Ease, but always by at least a whole pixel: engines that keep scroll positions in whole pixels would
      // otherwise drop the last sub-pixel steps and stop a few pixels short, the last file still under the fade.
      const step = gap * 0.2
      row.scrollLeft += Math.sign(step) * Math.max(1, Math.abs(step))
      // At an end the strip can't move further (rounding can leave the target a pixel past it): stop there.
      if (row.scrollLeft === before) { target = before; frame = 0; mark(); return }
      frame = requestAnimationFrame(glide)
    }
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey || row.scrollWidth <= row.clientWidth) return
      if (Math.abs(event.deltaX) >= Math.abs(event.deltaY)) { cancelAnimationFrame(frame); frame = 0; return }
      event.preventDefault()
      const step = event.deltaMode === 1 ? event.deltaY * 32 : event.deltaY
      target = Math.max(0, Math.min(row.scrollWidth - row.clientWidth, (frame ? target : row.scrollLeft) + step))
      if (!frame) frame = requestAnimationFrame(glide)
    }
    const scroll = () => { if (!frame) target = row.scrollLeft; mark() }
    mark()
    row.addEventListener('wheel', wheel, { passive: false })
    row.addEventListener('scroll', scroll, { passive: true })
    return () => { cancelAnimationFrame(frame); row.removeEventListener('wheel', wheel); row.removeEventListener('scroll', scroll) }
  }, [])
  // Choosing a window: it grows toward the screen while the rest fades, then the view switches.
  const [chosen, setChosen] = useState<string | null>(null)
  const choose = (key: string, action: (key: string) => void) => {
    if (chosen) return
    setChosen(key)
    setTimeout(() => action(key), 190)
  }
  useEffect(() => {
    const current = grid.current?.querySelector<HTMLButtonElement>('.ov-card.is-current') ?? grid.current?.querySelector<HTMLButtonElement>('.ov-card')
    current?.focus({ preventScroll: true })
  }, [])
  // One listener for as long as the overview is open. Replaced on each render, it could be swapped while a key
  // press was on its way to it, and that press (Escape) was lost.
  const close = useRef(props.onClose)
  useLayoutEffect(() => { close.current = props.onClose })
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (overlayOpen('.modal-backdrop, .menu')) return
      if (event.key === 'Escape' || ((event.ctrlKey || event.metaKey) && event.key === 'ArrowDown')) { event.preventDefault(); event.stopPropagation(); close.current() }
    }
    addEventListener('keydown', key, true)
    return () => removeEventListener('keydown', key, true)
  }, [])

  function move(event: React.KeyboardEvent, key: string) {
    if (event.key === 'Delete' || event.key === 'Backspace') { event.preventDefault(); props.onToggle(key); return }
    if (event.key.toLowerCase() === 'f' && !event.ctrlKey && !event.metaKey) { event.preventDefault(); props.onFullscreen(key); return }
    const direction = { ArrowRight: [1, 0], ArrowLeft: [-1, 0], ArrowDown: [0, 1], ArrowUp: [0, -1] }[event.key]
    if (!direction || event.ctrlKey || event.metaKey) return
    event.preventDefault()
    // Move to the nearest card in that direction, by position on screen.
    const from = (event.currentTarget as HTMLElement).getBoundingClientRect()
    const centre = (box: DOMRect) => [box.left + box.width / 2, box.top + box.height / 2]
    const [fx, fy] = centre(from)
    let best: HTMLButtonElement | null = null, score = Infinity
    for (const card of grid.current?.querySelectorAll<HTMLButtonElement>('.ov-card') ?? []) {
      if (card === event.currentTarget) continue
      const [x, y] = centre(card.getBoundingClientRect())
      const along = (x - fx) * direction[0] + (y - fy) * direction[1]
      if (along <= 1) continue
      const across = Math.abs((x - fx) * direction[1]) + Math.abs((y - fy) * direction[0])
      if (along + across * 2 < score) { score = along + across * 2; best = card }
    }
    best?.focus()
  }

  function slot(card: OverviewCard, index: number) {
    return <div key={card.key} className={'ov-slot' + (card.wide ? ' wide' : '') + (chosen === card.key ? ' is-chosen' : chosen ? ' is-fading' : '')} style={{ animationDelay: 30 + Math.min(index, 10) * 24 + 'ms' }}>
      <button className={'ov-card ov-window' + (card.kind === 'file' ? ' is-file' : ' is-tool') + (card.hidden ? ' is-hidden' : '') + (card.current ? ' is-current' : '')}
        onClick={() => choose(card.key, props.onJump)} onKeyDown={event => move(event, card.key)}
        aria-label={card.title + (card.hidden ? ', hidden' : '') + '. Enter to open, F to fill the window.'}>
        <span className="ov-card-head"><b>{card.title}</b><span>{card.hidden ? 'hidden' : card.note}</span></span>
        <span className="ov-card-body">{card.code !== undefined ? <pre dangerouslySetInnerHTML={{ __html: card.code }} /> : card.body}</span>
      </button>
      <span className="ov-label">{card.title}</span>
      {card.full !== false && <button className="ov-full" tabIndex={-1} onClick={() => choose(card.key, props.onFullscreen)}>{card.fullLabel ?? 'Fullscreen'}</button>}
    </div>
  }

  return <div className={'overview' + (chosen ? ' is-leaving' : '') + (props.closing ? ' is-closing' : '')} role="dialog" aria-label="Overview">
    <nav className="ov-spaces" aria-label="Workspaces">
      {props.spaces.map((space, index) => <button key={space.id} className={'ov-space' + (space.current ? ' is-current' : '')} style={{ animationDelay: index * 20 + 'ms' }}
        aria-current={space.current ? 'page' : undefined} onClick={() => space.current ? props.onClose() : props.onSpace(space.id)}>
        <span className={'ov-thumb kind-' + space.kind}>
          {space.kind === 'home' && <><i /><i /><i /></>}
          {space.kind === 'project' && <><i /><i /></>}
          {space.kind === 'server' && (space.preview ?? ['$ ssh ' + space.label]).map(line => <span key={line}>{line}</span>)}
        </span>
        <span className="ov-space-name">{space.label}</span>
      </button>)}
      <button className="ov-new" aria-label="Open another folder" title="Open another folder" onClick={props.onNewSpace}>+</button>
    </nav>

    <div className="ov-title">
      <h1>{props.title}</h1>
      <span>Click a window to open it · F fills the screen · Delete hides or shows · Esc returns</span>
    </div>

    <div className="ov-windows ov-desk" ref={grid}>
      <div className="ov-files">
        {files[0] && slot(files[0], 0)}
        {files.length > 1 && <div className={'ov-strip' + (edges.left ? ' fade-left' : '') + (edges.right ? ' fade-right' : '')} ref={strip}>{files.slice(1).map((card, index) => slot(card, index + 1))}</div>}
      </div>
      <div className="ov-tools">{tools.map((card, index) => slot(card, files.length + index))}</div>
    </div>

    <nav className="ov-layouts" aria-label="Layouts">
      <span className="ov-layouts-label">Layouts</span>
      {props.layouts.map(item => <button key={item.id} className={props.layout === item.id ? 'is-active' : ''} aria-pressed={props.layout === item.id} onClick={() => props.onLayout(item.id)}>{item.label}</button>)}
      <span className="ov-rule" />
      <button onClick={props.onSaveLayout}>Save current</button>
    </nav>
  </div>
}
