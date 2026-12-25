// The notifications on screen, the bell in the bottom bar, and the list behind it.
import { useEffect, useLayoutEffect, useRef, useState, type FocusEvent } from 'react'
import { Check, CircleAlert, Info, TriangleAlert, X, type LucideIcon } from 'lucide-react'
import { playBell } from './iconMotion'
import { notices, useNotices, type Notice, type NoticeKind } from './notices'
import { Icon, IconButton, overlayOpen, useExitAnimation } from './ui'

const glyphs: Record<NoticeKind, LucideIcon> = { info: Info, done: Check, warn: TriangleAlert, error: CircleAlert }

/** How long one stays: longer when there is something to press. Errors stay until they are closed. */
const stay = (notice: Notice) => notice.kind === 'error' ? Infinity : notice.actions.length ? 12000 : 6000

function Words({ notice, times }: { notice: Notice; times?: boolean }) {
  return <div>
    <p>{notice.title}{times && notice.times > 1 && <span className="note-times" aria-label={notice.times + ' times'}>×{notice.times}</span>}</p>
    {notice.detail && <small>{notice.detail}</small>}
    {notice.actions.length > 0 && <div className="note-links">
      {notice.actions.map(action => <button key={action.label} type="button" onClick={() => notices.run(notice.id, action)}>{action.label}</button>)}
    </div>}
  </div>
}

function Toast({ notice, held, onClose }: { notice: Notice; held: boolean; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null)
  useExitAnimation(ref)
  // Pointing at them, or being in them with the keyboard, stops the clock for all; it goes on from there.
  const left = useRef(stay(notice))
  useEffect(() => {
    if (held || left.current === Infinity) return
    const from = Date.now()
    const timer = setTimeout(() => notices.hide(notice.id, false), left.current)
    return () => { clearTimeout(timer); left.current = Math.max(1200, left.current - (Date.now() - from)) }
  }, [held, notice.id])
  return <div ref={ref} className={'toast is-' + notice.kind} role="group" aria-label={notice.title}>
    <Icon glyph={notice.icon ?? glyphs[notice.kind]} /><Words notice={notice} times />
    <IconButton glyph={X} size={13} label="Dismiss" onClick={onClose} />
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
  return <div ref={ref} className="toasts" onMouseEnter={() => setOver(true)} onMouseLeave={() => setOver(false)}
    onFocus={(event: FocusEvent) => {
      const from = event.relatedTarget as HTMLElement | null
      if (from && !ref.current?.contains(from)) before.current = from
      focused.current = true
      setInside(true)
    }}
    onBlur={event => { if (event.relatedTarget && !ref.current?.contains(event.relatedTarget)) { focused.current = false; setInside(false) } }}>
    {items.map(notice => <Toast key={notice.id} notice={notice} held={over || inside} onClose={() => notices.hide(notice.id, true)} />)}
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
  useExitAnimation(ref, 120)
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
    <div className="note-head"><h2>Notifications</h2>{list.length > 0 && <button type="button" className="quiet-link" onClick={() => { notices.clear(); ref.current?.focus() }}>Clear all</button>}
      <IconButton glyph={X} label="Close" onClick={() => notices.close()} /></div>
    {list.length ? <ul>{list.map(notice => <li key={notice.id} className={'note is-' + notice.kind + (notice.seen ? '' : ' is-new')}>
      <Icon glyph={notice.icon ?? glyphs[notice.kind]} /><Words notice={notice} times />
      <time dateTime={new Date(notice.time).toISOString()}>{new Date(notice.time).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</time>
    </li>)}</ul> : <p>Nothing to catch up on.</p>}
  </section>
}
