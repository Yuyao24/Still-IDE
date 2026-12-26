import { type InputHTMLAttributes, useEffect, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode, type RefObject } from 'react'
import { Braces, Check, Coffee, Copy, Eye, EyeOff, FileCode2, FileCog, FileImage, FileJson, FileTerminal, FileText, Globe, Hash, X, type LucideIcon } from 'lucide-react'
import { returnFocus } from './focus'
import { maximizeGlyph, playClick, playMaximize } from './iconMotion'
import { Icon } from './icon'
import { TurnButton, usedPointer } from './motion'

export { Icon, IconContext } from './icon'

export function IconButton({ glyph, label, className = '', size, onClick, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { glyph: LucideIcon; label: string; size?: number }) {
  return <button type="button" className={'icon-btn ' + className} title={label} aria-label={label}
    onClick={event => { playClick(event.currentTarget, glyph); onClick?.(event) }} {...props}><Icon glyph={glyph} size={size} /></button>
}

/** Two icons in one place, changing from the first to the second as `second` does: the sun turns away as the
 *  moon turns in, a triangle becomes a square, a tick draws itself (styles.css, .swap-icon). */
export function SwapIcon({ first, second, on, motion, size }: { first: LucideIcon; second: LucideIcon; on: boolean; motion: 'turn' | 'stop' | 'tick'; size?: number }) {
  return <span className={'swap-icon is-' + motion + (on ? ' is-second' : '')}><Icon glyph={first} size={size} /><Icon glyph={second} size={size} /></span>
}

/** Copy, showing a tick for a moment once it has worked. */
export function CopyIcon({ copied, size }: { copied: boolean; size?: number }) {
  return <SwapIcon first={Copy} second={Check} on={copied} motion="tick" size={size} />
}

/** The button that makes a part fill the window and puts it back, however that was done (click or keyboard). */
export function MaximizeButton({ maximized, label, className = '', onClick }: { maximized: boolean; label: string; className?: string; onClick: () => void }) {
  const ref = useRef<HTMLButtonElement>(null)
  const shown = useRef(maximized)
  useEffect(() => {
    if (shown.current === maximized) return
    shown.current = maximized
    playMaximize(ref.current, maximized)
  }, [maximized])
  return <button ref={ref} type="button" className={'icon-btn ' + className} title={label} aria-label={label} onClick={onClick}><Icon glyph={maximizeGlyph(maximized)} /></button>
}

const fileGlyphs: Record<string, [LucideIcon, string]> = {
  py: [FileCode2, 'file-python'], java: [Coffee, 'file-java'], kt: [Coffee, 'file-java'],
  js: [FileCode2, 'file-script'], mjs: [FileCode2, 'file-script'], cjs: [FileCode2, 'file-script'], jsx: [FileCode2, 'file-script'],
  ts: [FileCode2, 'file-script'], tsx: [FileCode2, 'file-script'], rs: [FileCode2, 'file-script'], go: [FileCode2, 'file-script'],
  c: [FileCode2, 'file-script'], h: [FileCode2, 'file-script'], cpp: [FileCode2, 'file-script'], cs: [FileCode2, 'file-script'],
  json: [FileJson, 'file-muted'], toml: [Braces, 'file-muted'], yaml: [FileCog, 'file-muted'], yml: [FileCog, 'file-muted'],
  xml: [Braces, 'file-muted'], gradle: [FileCog, 'file-muted'], html: [Globe, 'file-muted'], css: [Hash, 'file-muted'],
  sh: [FileTerminal, 'file-muted'], bash: [FileTerminal, 'file-muted'], ps1: [FileTerminal, 'file-muted'],
  png: [FileImage, 'file-muted'], jpg: [FileImage, 'file-muted'], svg: [FileImage, 'file-muted'], md: [FileText, 'file-doc'],
}

export function FileIcon({ path, size }: { path: string; size?: number }) {
  const extension = path.split('.').at(-1)?.toLowerCase() ?? ''
  const [glyph, className] = fileGlyphs[extension] ?? [FileText, 'file-muted']
  return <Icon glyph={glyph} size={size} className={className} />
}

export interface MenuItem {
  label: string
  icon?: LucideIcon
  shortcut?: string
  danger?: boolean
  disabled?: boolean
  checked?: boolean
  /** A submenu, shown to the side on hover or with the right arrow key. */
  items?: MenuEntry[]
  action?: () => void
}
export type MenuEntry = MenuItem | 'separator'

/** A small popup menu anchored at a point. Arrow keys move, Enter chooses, → opens a submenu, ← and Escape go back. */
/** An icon button for something that takes a moment (a refresh); a failure is left to its action to report. */
export function SpinButton({ onClick, ...props }: { glyph: LucideIcon; label: string; onClick: () => unknown; disabled?: boolean; size?: number }) {
  const [state, setState] = useState<'busy' | 'failed' | null>(null)
  return <TurnButton {...props} busy={state === 'busy'} failed={state === 'failed'} onClick={() => {
    if (state === 'busy') return
    setState('busy')
    void Promise.resolve(onClick()).then(result => setState(result === false ? 'failed' : null), () => setState('failed'))
  }} />
}

/** Whether a dialog, menu or palette matching `selector` is open, not counting the fading copy a
 *  closing one leaves behind for a moment (so shortcuts work straight after closing it). */
export function overlayOpen(selector: string) {
  return [...document.querySelectorAll(selector)].some(element => !element.closest('.is-exiting'))
}

/** A closing animation for anything that simply unmounts (a dialog, a menu, settings): a copy of it
 *  is left where it was for a moment and fades out, whichever way it was closed. */
export function useExitAnimation(ref: RefObject<HTMLElement | null>, ms = 170) {
  useLayoutEffect(() => {
    const node = ref.current
    return () => {
      const parent = node?.parentNode
      if (!node || !parent || !node.isConnected || document.documentElement.classList.contains('reduce-motion')) return
      const scrolled = [...node.querySelectorAll('[data-scrolls]')].map(part => part.scrollTop)
      const copy = node.cloneNode(true) as HTMLElement
      copy.classList.add('is-exiting')
      copy.setAttribute('aria-hidden', 'true')
      copy.removeAttribute('id')
      copy.style.pointerEvents = 'none'
      parent.insertBefore(copy, node)
      copy.scrollTop = node.scrollTop
      const parts = copy.querySelectorAll('[data-scrolls]')
      scrolled.forEach((part, index) => { if (parts[index]) parts[index].scrollTop = part })
      setTimeout(() => copy.remove(), ms)
    }
  }, [])
}
/** Wraps content that should fade out when it goes away (see useExitAnimation). */
export function ExitAnimation({ children, ms }: { children: ReactNode; ms?: number }) {
  const ref = useRef<HTMLDivElement>(null)
  useExitAnimation(ref, ms)
  return <div ref={ref} className="exit-wrap">{children}</div>
}

export function Menu({ x, y, items, onClose, nested, onBack, minWidth, width, from, onLeave, autoFocus = true }: { x: number; y: number; items: MenuEntry[]; onClose: () => void; nested?: boolean; onBack?: () => void; minWidth?: number; /** At least this wide, whatever the labels need. */ width?: number; /** The row it was opened on: marked while the menu is open, and focused again after. */ from?: HTMLElement; /** Puts the focus back when it was not opened on something that can have it. */ onLeave?: () => void; autoFocus?: boolean }) {
  const ref = useRef<HTMLDivElement>(null)
  const [position, setPosition] = useState<React.CSSProperties>({ left: x, top: y })
  const [open, setOpen] = useState<{ index: number; x: number; y: number; focus: boolean } | null>(null)
  const hoverTimer = useRef<ReturnType<typeof setTimeout>>(undefined)
  // The row with the focus is outlined from the first key on.
  const [byPointer, setByPointer] = useState(usedPointer)
  useExitAnimation(ref, 120)
  useLayoutEffect(() => {
    const node = ref.current
    if (!node) return
    // Not getBoundingClientRect: it opens from a slightly smaller size.
    const { offsetWidth: width, offsetHeight: height } = node
    // A submenu that doesn't fit on the right opens to the left of its parent instead.
    const left = nested && x + width > innerWidth - 6 ? Math.max(6, x - width - (minWidth ?? 0)) : Math.max(6, Math.min(x, innerWidth - width - 6))
    const top = Math.max(6, Math.min(y, innerHeight - height - 6))
    setPosition({ left, top, transformOrigin: `${x - left}px ${y - top}px` })
    if (autoFocus) node.querySelector<HTMLButtonElement>(':scope > button:not(:disabled)')?.focus({ preventScroll: true })
  }, [x, y])
  useLayoutEffect(() => {
    if (nested) return
    const node = ref.current
    from?.setAttribute('data-menu', '')
    return () => {
      from?.removeAttribute('data-menu')
      if (document.activeElement !== document.body && !node?.contains(document.activeElement)) return
      if (onLeave) onLeave()
      else (from?.matches('button') ? from : from?.querySelector('button'))?.focus({ preventScroll: true })
      returnFocus(node)
    }
  }, [from])
  useEffect(() => {
    if (nested) return
    const close = (event: Event) => { if (!ref.current?.contains(event.target as Node)) onClose() }
    addEventListener('mousedown', close, true)
    addEventListener('blur', onClose)
    addEventListener('resize', onClose)
    return () => { removeEventListener('mousedown', close, true); removeEventListener('blur', onClose); removeEventListener('resize', onClose) }
  }, [onClose, nested])
  useEffect(() => () => clearTimeout(hoverTimer.current), [])
  const withIcons = items.some(item => item !== 'separator' && (item.icon || item.checked !== undefined))
  function openSub(index: number, element: HTMLElement, focus: boolean) {
    const box = element.getBoundingClientRect()
    setOpen({ index, x: box.right + 2, y: box.top - 5, focus })
  }
  return <div ref={ref} className={'menu' + (nested ? ' menu-nested' : '') + (byPointer ? ' by-pointer' : '')} role="menu" style={{ ...position, minWidth: width }} onKeyDown={event => {
    setByPointer(false)
    if ((event.target as Element).closest('.menu') !== ref.current) return
    const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>(':scope > button:not(:disabled)') ?? [])]
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement)
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose() }
    else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      setOpen(null)
      buttons[(index + (event.key === 'ArrowDown' ? 1 : buttons.length - 1)) % buttons.length]?.focus()
    } else if (event.key === 'ArrowRight') {
      const button = buttons[index]
      const item = button && items[Number(button.dataset.index)]
      if (item && item !== 'separator' && item.items) { event.preventDefault(); openSub(Number(button.dataset.index), button, true) }
    } else if (event.key === 'ArrowLeft' && nested) { event.preventDefault(); event.stopPropagation(); onBack?.() }
    else if (event.key === 'Home' || event.key === 'End') { event.preventDefault(); (event.key === 'Home' ? buttons[0] : buttons.at(-1))?.focus() }
    else if (event.key === 'Tab') event.preventDefault()
  }}>
    {items.map((item, index) => item === 'separator' ? <div key={index} className="menu-separator" role="separator" /> :
      <button key={index} type="button" role="menuitem" data-index={index} aria-haspopup={item.items ? 'menu' : undefined} aria-expanded={item.items ? open?.index === index : undefined}
        className={'menu-item' + (item.danger ? ' danger' : '') + (open?.index === index ? ' is-open' : '')} disabled={item.disabled}
        onMouseEnter={event => {
          clearTimeout(hoverTimer.current)
          const element = event.currentTarget
          if (item.items) hoverTimer.current = setTimeout(() => openSub(index, element, false), open ? 0 : 120)
          else if (open) hoverTimer.current = setTimeout(() => setOpen(null), 160)
        }}
        onClick={event => {
          if (item.items) { openSub(index, event.currentTarget, true); return }
          onClose(); item.action?.()
        }}>
        {withIcons && (item.checked !== undefined ? <span className="menu-check">{item.checked ? '✓' : ''}</span> : item.icon ? <Icon glyph={item.icon} size={13} /> : <span className="menu-check" />)}
        <span className="menu-label">{item.label}</span>
        {item.shortcut && <kbd>{item.shortcut}</kbd>}
        {item.items && <span className="menu-arrow" aria-hidden="true" />}
      </button>)}
    {open && (() => {
      const item = items[open.index]
      if (item === 'separator' || !item.items) return null
      return <Menu key={open.index} nested autoFocus={open.focus} x={open.x} y={open.y} items={item.items} minWidth={ref.current?.offsetWidth} onClose={onClose}
        onBack={() => { setOpen(null); ref.current?.querySelector<HTMLButtonElement>(`:scope > button[data-index="${open.index}"]`)?.focus() }} />
    })()}
  </div>
}

export interface MenuState { x: number; y: number; items: MenuEntry[]; width?: number; from?: HTMLElement; onLeave?: () => void; /** Shown in place of a plain list of items (the branch menu, with its search). */ panel?: (onClose: () => void) => ReactNode }

/** Centered modal sheet with a header and close button. */
export function Modal({ title, onClose, children, wide, className = '', centered, holds }: { title: string; onClose: () => void; children: ReactNode; wide?: boolean; className?: string; centered?: boolean; /** Has work in it: a click outside doesn't close it. */ holds?: boolean }) {
  const ref = useRef<HTMLElement>(null)
  const backdrop = useRef<HTMLDivElement>(null)
  useExitAnimation(backdrop)
  useEffect(() => {
    const node = ref.current
    const first = node?.querySelector<HTMLElement>('[data-autofocus]') ?? node?.querySelector<HTMLElement>('[autofocus], input, select, textarea, button:not(.modal-close)')
    first?.focus()
    return () => returnFocus(node)
  }, [])
  return <div ref={backdrop} className={'modal-backdrop' + (centered ? ' is-centered' : '')} onMouseDown={event => { if (event.target === event.currentTarget && !holds) onClose() }}>
    <section ref={ref} className={'sheet ' + (wide ? 'sheet-wide ' : '') + className} role="dialog" aria-modal="true" aria-label={title}
      onKeyDown={event => { if (event.key === 'Escape') { event.stopPropagation(); onClose() } }}>
      <div className="sheet-head"><h2>{title}</h2><IconButton glyph={X} label="Close" className="modal-close" onClick={onClose} /></div>
      {children}
    </section>
  </div>
}

export function Toggle({ checked, onChange, label, description }: { checked: boolean; onChange: (value: boolean) => void; label: string; description?: string }) {
  return <label className="setting-row">
    <span className="setting-text"><span>{label}</span>{description && <small>{description}</small>}</span>
    <button type="button" role="switch" aria-checked={checked} className={'switch' + (checked ? ' on' : '')} onClick={() => onChange(!checked)}><span /></button>
  </label>
}

export function Segmented<T extends string | number>({ value, options, onChange, label }: { value: T; options: { value: T; label: string; icon?: LucideIcon; disabled?: boolean }[]; onChange: (value: T) => void; label: string }) {
  const ref = useRef<HTMLDivElement>(null)
  // The filled block is one element that slides to the chosen option. Until it is measured the option itself is filled.
  const [block, setBlock] = useState<{ left: number; top: number; width: number } | null>(null)
  useLayoutEffect(() => {
    const node = ref.current!
    const measure = () => {
      const chosen = node.querySelector<HTMLElement>('.is-active')
      const next = chosen?.offsetWidth ? { left: chosen.offsetLeft, top: chosen.offsetTop, width: chosen.offsetWidth } : null
      setBlock(previous => previous && next && previous.left === next.left && previous.top === next.top && previous.width === next.width ? previous : next)
    }
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(measure)
    for (const option of node.querySelectorAll('button')) observer.observe(option)
    observer.observe(node)
    return () => observer.disconnect()
  }, [value, options.length])
  return <div ref={ref} className={'segmented' + (block ? ' has-block' : '')} role="radiogroup" aria-label={label}>
    {block && <i className="segmented-block" aria-hidden="true" style={{ width: block.width, transform: `translate(${block.left}px, ${block.top}px)` }} />}
    {options.map(option => <button key={String(option.value)} type="button" role="radio" aria-checked={value === option.value} disabled={option.disabled}
      className={value === option.value ? 'is-active' : ''} onClick={() => onChange(option.value)}>{option.icon && <Icon glyph={option.icon} size={12} />}{option.label}</button>)}
  </div>
}

export function relativeTime(time: number | null | undefined) {
  if (!time) return 'Never opened'
  const seconds = Math.round((Date.now() - time) / 1000)
  if (seconds < 60) return 'Just now'
  const minutes = Math.round(seconds / 60)
  if (minutes < 60) return minutes + 'm ago'
  const hours = Math.round(minutes / 60)
  if (hours < 24) return hours + 'h ago'
  const days = Math.round(hours / 24)
  if (days < 7) return days === 1 ? 'Yesterday' : days + ' days ago'
  return new Date(time).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: days > 300 ? 'numeric' : undefined })
}

/** A single underline that slides to whichever child has `data-slide`. Re-measures when `key` changes or the container resizes. */
export function useSlider(key: unknown) {
  const ref = useRef<HTMLDivElement>(null)
  const [box, setBox] = useState<{ left: number; width: number } | null>(null)
  useLayoutEffect(() => {
    const node = ref.current
    if (!node) return
    const measure = () => {
      const target = node.querySelector<HTMLElement>(':scope > [data-slide], :scope > [role="tablist"] > [data-slide]')
      setBox(previous => {
        if (!target) return null
        const next = { left: target.offsetLeft, width: target.offsetWidth }
        return previous && previous.left === next.left && previous.width === next.width ? previous : next
      })
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(node)
    node.querySelectorAll(':scope > *, :scope > [role="tablist"] > *').forEach(child => observer.observe(child))
    return () => observer.disconnect()
  }, [key])
  const first = useRef(true)
  useEffect(() => { if (box) first.current = false }, [box])
  const bar = box ? <span className={'slider' + (first.current ? ' no-motion' : '')} aria-hidden="true" style={{ width: box.width, transform: `translateX(${box.left}px)` }} /> : null
  return { ref, bar }
}

/** VS Code-style layout icons: a window outline with the part it toggles filled in when shown.
 *  The filled part slides in and out from its own edge (styles.css, .layout-fill). */
export function LayoutIcon({ part, on }: { part: 'left' | 'bottom' | 'right' | 'canvas' | 'focus' | 'overview'; on: boolean }) {
  return <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true">
    {part === 'overview' ? <>
      <rect x="1.6" y="2.6" width="5.6" height="4.6" /><rect x="8.8" y="2.6" width="5.6" height="4.6" />
      <rect x="1.6" y="8.8" width="5.6" height="4.6" /><rect x="8.8" y="8.8" width="5.6" height="4.6" />
    </> : part === 'focus' ? <>
      <rect x="1.6" y="2.6" width="12.8" height="10.8" />
      <path d="M4.5 6h7M4.5 8h5M4.5 10h6" strokeWidth="1" />
    </> : <>
      <rect x="1.6" y="2.6" width="12.8" height="10.8" />
      {part === 'left' && <><rect x="1.6" y="2.6" width="4.4" height="10.8" /><rect className={'layout-fill is-left' + (on ? ' is-on' : '')} x="1.6" y="2.6" width="4.4" height="10.8" fill="currentColor" /></>}
      {part === 'bottom' && <><rect x="1.6" y="9.4" width="12.8" height="4" /><rect className={'layout-fill is-bottom' + (on ? ' is-on' : '')} x="1.6" y="9.4" width="12.8" height="4" fill="currentColor" /></>}
      {part === 'right' && <><rect x="10" y="2.6" width="4.4" height="10.8" /><rect className={'layout-fill is-right' + (on ? ' is-on' : '')} x="10" y="2.6" width="4.4" height="10.8" fill="currentColor" /></>}
      {part === 'canvas' && <>
        <rect x="10" y="2.6" width="4.4" height="10.8" fill={on ? 'currentColor' : 'none'} />
        {!on && <path d="M11.4 5.5h.01M13 5.5h.01M11.4 8h.01M13 8h.01M11.4 10.5h.01M13 10.5h.01" strokeWidth="1.4" strokeLinecap="round" />}
      </>}
    </>}
  </svg>
}

/** A password-style field with its own show/hide eye. The eye never takes focus, so the caret
 *  (and any selection) stays exactly where it was in the text. */
export function SecretInput({ className = '', ...props }: Omit<InputHTMLAttributes<HTMLInputElement>, 'type'>) {
  const [shown, setShown] = useState(false)
  const input = useRef<HTMLInputElement>(null)
  const toggle = () => {
    const field = input.current
    const start = field?.selectionStart ?? null, end = field?.selectionEnd ?? null, focused = document.activeElement === field
    setShown(value => !value)
    requestAnimationFrame(() => {
      if (!field || !focused || start === null || end === null) return
      field.focus()
      field.setSelectionRange(start, end)
    })
  }
  return <span className="secret-field">
    <input ref={input} className={className} type={shown ? 'text' : 'password'} {...props} />
    <button type="button" className="secret-eye" tabIndex={-1} title={shown ? 'Hide' : 'Show'} aria-label={shown ? 'Hide' : 'Show'} aria-pressed={shown}
      onMouseDown={event => event.preventDefault()} onClick={toggle} disabled={props.disabled}>
      <Icon glyph={shown ? EyeOff : Eye} size={14} />
    </button>
  </span>
}
