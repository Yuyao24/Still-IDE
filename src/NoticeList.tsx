// The notifications on screen, the bell in the bottom bar, and the list behind it.
import { useEffect, useLayoutEffect, useRef, useState, type FocusEvent, type MouseEvent } from 'react'
import { Check, CircleAlert, Info, TriangleAlert, X, type LucideIcon } from 'lucide-react'
import { motionReduced, playBell } from './iconMotion'
import { notices, useNotices, type Notice, type NoticeKind } from './notices'
import { Icon, IconButton, overlayOpen, useExitAnimation } from './ui'

const glyphs: Record<Exclude<NoticeKind, 'busy'>, LucideIcon> = { info: Info, done: Check, warn: TriangleAlert, error: CircleAlert }

/** How long one stays: longer when there is something to press. Errors stay until they are closed, and what is
 *  under way until it ends. */
const stay = (notice: Notice) => notice.kind === 'error' || notice.kind === 'busy' ? Infinity : notice.actions.length ? 12000 : 6000

const glide = 'cubic-bezier(.32, .72, 0, 1)'
const soft = 'cubic-bezier(.2, .8, .2, 1)'
/** Plays once from the first frame to how the element is anyway. */
const move = (node: Element | null, from: Keyframe, duration: number, easing = glide, delay = 0) =>
  node && !motionReduced() ? node.animate([from, {}], { duration, easing, delay, fill: 'backwards' }) : undefined

/** Where the cards were when the list opened: their messages move from there to their rows. */
const places = new Map<number, DOMRect>()

function Mark({ notice }: { notice: Notice }) {
  if (notice.kind !== 'busy' || notice.icon) return <Icon glyph={notice.icon ?? glyphs[notice.kind as keyof typeof glyphs]} />
  return <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
    <path d="M3 3h18v18H3z" opacity=".28" /><path className="note-round" pathLength="4" d="M3 3h18v18H3z" /></svg>
}

function Words({ notice, times, changed }: { notice: Notice; times?: boolean; changed?: boolean }) {
  return <div className={changed ? 'note-changed' : undefined}>
    <p>{notice.title}{times && notice.times > 1 && <span className="note-times" aria-label={notice.times + ' times'}>×{notice.times}</span>}</p>
    {notice.detail && <small>{notice.detail}</small>}
    {notice.actions.length > 0 && <div className="note-links">
      {notice.actions.map(action => <button key={action.label} type="button" onClick={() => notices.run(notice.id, action)}>{action.label}</button>)}
    </div>}
  </div>
}

function Toast({ notice, held, onClose }: { notice: Notice; held: boolean; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null)
  const line = useRef<HTMLElement>(null)
  // It rolls up where it was while the others close the gap, so its copy takes no room.
  useLayoutEffect(() => {
    const node = ref.current
    return () => {
      const parent = node?.parentElement
      if (!node || !parent || !node.isConnected) return
      const place = node.getBoundingClientRect()
      if (notices.get().open) { places.set(notice.key, place); return }
      if (motionReduced()) return
      const drawn = line.current && getComputedStyle(line.current).transform
      const copy = node.cloneNode(true) as HTMLElement
      copy.classList.add('is-exiting')
      copy.setAttribute('aria-hidden', 'true')
      Object.assign(copy.style, { position: 'absolute', left: '0', right: '0', height: place.height + 'px', bottom: parent.getBoundingClientRect().bottom - place.bottom + 'px', pointerEvents: 'none' })
      const rule = copy.querySelector<HTMLElement>('.note-line i')
      if (rule && drawn) rule.style.transform = drawn
      parent.append(copy)
      setTimeout(() => copy.remove(), 460)
    }
  }, [notice.key])

  // The line on top runs out with the time. Pointing at them, or being in them with the keyboard, stops the
  // clock for all; it goes on from there.
  const clock = useRef({ id: 0, left: 0 })
  useEffect(() => {
    const total = stay(notice)
    if (clock.current.id !== notice.id) clock.current = { id: notice.id, left: total }
    const { left } = clock.current
    const rule = line.current
    if (rule) rule.style.transform = left === Infinity || motionReduced() ? '' : `scaleX(${left / total})`
    if (held || left === Infinity) return
    const from = Date.now()
    const run = motionReduced() ? undefined : rule?.animate([{ transform: `scaleX(${left / total})` }, { transform: 'scaleX(0)' }], { duration: left, fill: 'forwards' })
    const timer = setTimeout(() => notices.hide(notice.id, false), left)
    // The place it has reached is kept, also for the copy that rolls up.
    return () => { clearTimeout(timer); clock.current.left = Math.max(1200, left - (Date.now() - from)); run?.cancel() }
  }, [held, notice.id])

  const open = (event: MouseEvent) => {
    // Not a press on something in it, nor the end of selecting its text; and only where there is a list.
    if ((event.target as Element).closest('button') || String(getSelection()) || !document.querySelector('.bell')) return
    notices.open()
  }
  return <div ref={ref} className={'toast is-' + notice.kind} role="group" aria-label={notice.title} data-key={notice.key} onClick={open}>
    <span className="note-card" /><span className="note-line"><i ref={line} /></span>
    <div className="note-in"><Mark key={notice.kind} notice={notice} /><Words key={notice.title} notice={notice} times changed={notice.id !== notice.key} />
      <IconButton glyph={X} size={13} label="Dismiss" onClick={onClose} /></div>
  </div>
}

/** At most three, the newest at the bottom. */
export function Toasts() {
  const { list, shown } = useNotices()
  const ref = useRef<HTMLDivElement>(null)
  const [over, setOver] = useState(false)
  const [inside, setInside] = useState(false)
  /** Where the keyboard was before it came here. */
  const before = useRef<HTMLElement | null>(null)
  const items = shown.flatMap(id => list.find(item => item.id === id) ?? [])
  useEffect(() => { if (!items.length) { setOver(false); setInside(false) } }, [items.length])

  // When the one with the focus goes, the next one has it, or whatever had it before.
  const focused = useRef(false)
  useLayoutEffect(() => {
    if (!focused.current || document.activeElement !== document.body) return
    const next = ref.current?.querySelector<HTMLElement>('.toast:not(.is-exiting) .icon-btn')
    if (next) next.focus()
    else { focused.current = false; if (before.current?.isConnected) before.current.focus(); before.current = null }
  }, [shown])
  // Whatever changed, the ones that stay glide from where they are seen now to their new place.
  const settled = useRef(new Map<string, { at: number; run?: Animation }>())
  useLayoutEffect(() => {
    const box = ref.current
    if (!box) return
    const end = box.getBoundingClientRect().bottom
    const next: typeof settled.current = new Map()
    for (const node of box.querySelectorAll<HTMLElement>('.toast:not(.is-exiting)')) {
      const last = settled.current.get(node.dataset.key!)
      const seen = end - node.getBoundingClientRect().bottom
      last?.run?.cancel()
      const at = end - node.getBoundingClientRect().bottom
      const off = last ? at - (last.at + seen - at) : 0
      next.set(node.dataset.key!, { at, run: Math.abs(off) > .5 ? move(node, { transform: `translateY(${off}px)` }, 400) : undefined })
    }
    settled.current = next
  }, [shown, list])
  return <div ref={ref} className="toasts" onMouseEnter={() => setOver(true)} onMouseLeave={() => setOver(false)}
    onFocus={(event: FocusEvent) => {
      const from = event.relatedTarget as HTMLElement | null
      if (from && !ref.current?.contains(from)) before.current = from
      focused.current = true
      setInside(true)
    }}
    onBlur={event => { if (event.relatedTarget && !ref.current?.contains(event.relatedTarget)) { focused.current = false; setInside(false) } }}>
    {items.map(notice => <Toast key={notice.key} notice={notice} held={over || inside} onClose={() => notices.hide(notice.id, true)} />)}
  </div>
}

/** Reads each new notification out. These two stay in the page, as screen readers only follow what was there
 *  before its text changed: errors interrupt, the rest wait their turn. */
export function Announcer() {
  const { list, arrived } = useNotices()
  const latest = arrived ? list[0] : undefined
  const text = latest ? [latest.title, latest.detail].filter(Boolean).join('. ') : ''
  // The same words again are read again only if they are a new piece of the page.
  return <div className="for-readers">
    <div role="status">{latest && latest.kind !== 'error' && <span key={latest.id}>{text}</span>}</div>
    <div role="alert">{latest?.kind === 'error' && <span key={latest.id}>{text}</span>}</div>
  </div>
}

/** Drawn on whole pixels, so it stays sharp beside the small text of the bottom bar. */
function BellIcon() {
  return <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1" strokeLinecap="square" aria-hidden="true">
    <g><path d="M3.5 10V6a3.5 3.5 0 0 1 7 0v4" /><path d="M2.5 10.5h9" /></g><path d="M6.5 12.5h1" />
  </svg>
}

export function Bell() {
  const { list, open, arrived } = useNotices()
  const ref = useRef<HTMLButtonElement>(null)
  const count = open ? 0 : list.filter(item => !item.seen).length
  const heard = useRef(arrived)
  useEffect(() => {
    if (heard.current === arrived) return
    heard.current = arrived
    playBell(ref.current)
  }, [arrived])
  const label = 'Notifications' + (count ? ', ' + count + ' new' : '')
  return <>
    <button ref={ref} type="button" className={'status-item bell' + (open ? ' is-open' : '')} title="Notifications" aria-label={label} aria-expanded={open} aria-haspopup="dialog"
      onClick={() => open ? notices.close() : notices.open()}><BellIcon />{count > 0 && <b>{Math.min(99, count)}</b>}</button>
    {open && <NoticeList bell={ref} />}
  </>
}

function NoticeList({ bell }: { bell: React.RefObject<HTMLButtonElement | null> }) {
  const { list } = useNotices()
  const ref = useRef<HTMLElement>(null)
  useExitAnimation(ref, 200)
  const rows = useRef<HTMLUListElement>(null)
  // The newest is at the bottom, where its card was, and in view.
  const newest = list[0]?.id
  useLayoutEffect(() => { if (rows.current) rows.current.scrollTop = rows.current.scrollHeight }, [newest])
  // The border grows from the cards on screen into the list. Their messages move to their rows, and the rest
  // appears around them.
  useLayoutEffect(() => {
    const node = ref.current
    const from = new Map(places)
    places.clear()
    if (!node || motionReduced()) return
    const end = node.getBoundingClientRect().bottom
    const card = node.querySelector('.note-card')
    if (from.size) move(card, { height: end - Math.min(...[...from.values()].map(place => place.top)) + 'px' }, 420)
    else move(card, { opacity: 0 }, 180, soft)
    move(node.querySelector('.note-head'), { opacity: 0, transform: 'translateY(8px)' }, 300, soft, from.size ? 180 : 0)
    move(node.querySelector(':scope > p'), { opacity: 0 }, 240, soft)
    const all = [...node.querySelectorAll<HTMLElement>('.note')].reverse()
    all.forEach((row, index) => {
      const place = from.get(Number(row.dataset.key))
      if (place) {
        move(row, { transform: `translateY(${place.bottom - row.getBoundingClientRect().bottom}px)` }, 420)
        move(row.querySelector('time'), { opacity: 0 }, 240, 'ease', 120)
      } else move(row, { opacity: 0, transform: 'translateY(6px)' }, 280, soft, (from.size ? 110 : 0) + Math.min(index, 8) * 40)
    })
  }, [])
  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null
    ref.current?.focus()
    const node = ref.current
    return () => {
      // Back to where it was opened from, unless the person went on somewhere else.
      if (document.activeElement === document.body || node?.contains(document.activeElement)) (opener?.isConnected && opener !== document.body ? opener : bell.current)?.focus()
    }
  }, [])
  useEffect(() => {
    const outside = (event: Event) => { const at = event.target as Node; if (!ref.current?.contains(at) && !bell.current?.contains(at)) notices.close() }
    const key = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || overlayOpen('.modal-backdrop, .menu, .palette')) return
      event.preventDefault(); event.stopPropagation(); notices.close()
    }
    addEventListener('mousedown', outside, true)
    addEventListener('keydown', key, true)
    return () => { removeEventListener('mousedown', outside, true); removeEventListener('keydown', key, true); notices.close() }
  }, [])
  return <section ref={ref} className="note-list" role="dialog" aria-label="Notifications" tabIndex={-1}>
    <span className="note-card" />
    <div className="note-head"><h2>Notifications</h2>{list.length > 0 && <button type="button" className="quiet-link" onClick={() => { notices.clear(); ref.current?.focus() }}>Clear all</button>}
      <IconButton glyph={X} label="Close" onClick={() => notices.close()} /></div>
    {list.length ? <ul ref={rows} data-scrolls>{[...list].reverse().map(notice => <li key={notice.id} data-key={notice.key} className={'note is-' + notice.kind}>
      <Mark notice={notice} /><Words notice={notice} times />
      <time dateTime={new Date(notice.time).toISOString()}>{new Date(notice.time).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</time>
    </li>)}</ul> : <p>Nothing to catch up on.</p>}
  </section>
}
