// Movements that show what changed: tabs and Git rows glide to their new places, folders unfold, labels roll
// over to the next one, a button turns until its work is done. They play only after a click (never after a
// key press, and so never while typing) and not at all with “Reduce motion”. None of them goes past its end.
import { useEffect, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode, type RefObject } from 'react'
import { flushSync } from 'react-dom'
import { Check, type LucideIcon } from 'lucide-react'
import { Icon } from './icon'

export const glide = 'cubic-bezier(.32, .72, 0, 1)'
const ease = 'cubic-bezier(.2, .8, .2, 1)'
const moveTime = 340

// Whether the mouse (or a finger) was used last. The browser alone can't tell: a menu opened with the
// mouse just after typing counts as reached by keyboard.
let pointerLast = false
if (typeof window !== 'undefined') {
  window.addEventListener('pointerdown', () => { pointerLast = true }, true)
  window.addEventListener('keydown', () => { pointerLast = false }, true)
}
export const usedPointer = () => pointerLast
export const reducedMotion = () => document.documentElement.classList.contains('reduce-motion')
  || Boolean(window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) || !Element.prototype.animate
const moves = () => pointerLast && !reducedMotion()

/** A picture of an element that has gone or is about to: nothing in it can be found, focused or clicked. */
function ghostOf(node: HTMLElement) {
  const copy = node.cloneNode(true) as HTMLElement
  for (const element of [copy, ...copy.querySelectorAll<HTMLElement>('*')]) {
    for (const { name } of [...element.attributes]) if (name === 'id' || name === 'role' || name === 'title' || name === 'tabindex' || name.startsWith('data-') || name.startsWith('aria-')) element.removeAttribute(name)
  }
  copy.classList.add('is-ghost')
  copy.setAttribute('aria-hidden', 'true')
  copy.inert = true
  return copy
}
/** Plays the ghost's way out, then takes it away. */
function leave(copy: HTMLElement, frames: Keyframe[], duration: number, easing = ease) {
  copy.animate(frames, { duration, easing, fill: 'forwards' })
  setTimeout(() => copy.remove(), duration)
}

// ---- Things that change places ----
const gliding = new WeakMap<Element, Animation>()
/** How far something is from its place right now, because it is dragged or still on its way. */
function offPlace(node: HTMLElement) {
  if (!node.style.transform && gliding.get(node)?.playState !== 'running') return { x: 0, y: 0 }
  const now = new DOMMatrixReadOnly(getComputedStyle(node).transform)
  return { x: now.m41, y: now.m42 }
}
function glideFrom(node: HTMLElement, x: number, y: number) {
  gliding.get(node)?.cancel()
  gliding.delete(node)
  if (Math.abs(x) + Math.abs(y) < .5) return
  gliding.set(node, node.animate([{ transform: `translate(${x}px, ${y}px)` }, { transform: 'none' }], { duration: moveTime, easing: glide }))
}
/** Lets go of a dragged thing or one that stepped aside for it: it glides home from where it is. */
function letGo(node: HTMLElement) {
  if (!node.style.transform) return
  const { x, y } = offPlace(node)
  node.style.transform = node.style.transition = ''
  glideFrom(node, x, y)
}
/** The underline of a tab row, which the drag moves with `translate` (its place is in `transform`). */
function letGoBar(row: HTMLElement) {
  const bar = row.querySelector<HTMLElement>(':scope > .slider')
  if (!bar?.style.translate) return
  const from = getComputedStyle(bar).translate
  bar.style.translate = bar.style.transition = ''
  bar.animate([{ translate: from }, { translate: '0px' }], { duration: moveTime, easing: glide })
}

interface Place { node: HTMLElement; left: number; top: number; width: number; height: number }
/** More than this changes at once (another branch, a first load): it is simply there. */
const many = 12, tooMany = 400

/** The parts of `ref` marked `data-glide="id"` glide to their new places when `key` changes, new ones fade in and
 *  gone ones fade out. `data-glide-from` names the id something had before it moved to another list. `ref` must be
 *  what the parts are positioned in. `key` must name everything that moves them: nothing is measured otherwise. */
export function useGlide(ref: RefObject<HTMLElement | null>, key: string, enter = 'translateY(8px)', exit = 'translateY(6px)') {
  const places = useRef<Map<string, Place> | null>(null)
  useLayoutEffect(() => {
    const box = ref.current
    if (!box) { places.current = null; return }
    const before = places.current
    const nodes = [...box.querySelectorAll<HTMLElement>('[data-glide]')]
    const now = new Map<string, Place>()
    for (const node of nodes) now.set(node.dataset.glide!, { node, left: node.offsetLeft, top: node.offsetTop, width: node.offsetWidth, height: node.offsetHeight })
    places.current = now
    const play = before && before.size > 0 && moves() && nodes.length <= tooMany && before.size <= tooMany
    const used = new Set<string>(), arriving: HTMLElement[] = []
    // Read everything before anything starts to move.
    const starts = nodes.map(node => {
      const id = node.dataset.glide!, place = now.get(id)!, other = node.dataset.glideFrom
      const from = before?.has(id) ? id : other && before?.has(other) && !now.has(other) ? other : null
      if (!from) { arriving.push(node); return null }
      used.add(from)
      const old = before!.get(from)!, off = offPlace(old.node)
      return { x: old.left + off.x - place.left, y: old.top + off.y - place.top, moved: from !== id }
    })
    nodes.forEach((node, index) => {
      node.style.transform = node.style.transition = ''
      const start = starts[index]
      if (!play || !start) return
      glideFrom(node, start.x, start.y)
      if (start.moved) { node.classList.add('is-passing'); setTimeout(() => node.classList.remove('is-passing'), moveTime) }
    })
    letGoBar(box)
    if (!play) return
    box.dataset.gliding = ''
    setTimeout(() => { if (places.current === now) delete box.dataset.gliding }, moveTime)
    if (arriving.length <= many) for (const node of arriving) node.animate([{ opacity: 0, transform: enter }, { opacity: 1, transform: 'none' }], { duration: moveTime, easing: glide })
    const gone = [...before].filter(([id]) => !used.has(id) && !now.has(id))
    if (gone.length <= many) for (const [, place] of gone) {
      const copy = ghostOf(place.node)
      Object.assign(copy.style, { position: 'absolute', left: place.left + 'px', top: place.top + 'px', width: place.width + 'px', height: place.height + 'px', margin: 0, transform: '' })
      box.append(copy)
      leave(copy, [{ opacity: 1, transform: 'none' }, { opacity: 0, transform: exit }], 150)
    }
  }, [key])
}

export type Lifted = ReturnType<typeof liftTab>
/** Dragging a tab along its row: it follows the pointer and the others step aside. Null with “Reduce motion”
 *  (then a line shows where it would land). The order itself changes only when it is dropped. */
export function liftTab(row: HTMLElement, tab: HTMLElement, startX: number) {
  if (reducedMotion()) return null
  const all = [...row.querySelectorAll<HTMLElement>('[data-glide]')]
  const from = all.indexOf(tab)
  if (from < 0) return null
  const places = all.map(node => ({ left: node.offsetLeft, width: node.offsetWidth }))
  const own = places[from], last = places.at(-1)!
  const step = own.width + (parseFloat(getComputedStyle(row).columnGap) || 0)
  const inRow = (x: number) => x - row.getBoundingClientRect().left + row.scrollLeft
  const grab = inRow(startX) - own.left
  const bar = row.querySelector<HTMLElement>(':scope > .slider')
  const open = all.findIndex(node => 'slide' in node.dataset)
  const aside = `transform 240ms ${glide}`
  let lifted = false
  const place = (index: number, x: number, transition: string) => {
    all[index].style.transition = transition
    all[index].style.transform = `translateX(${x}px)`
    if (index === open && bar) { bar.style.transition = transition.replace('transform', 'translate'); bar.style.translate = x + 'px' }
  }
  return {
    /** Moves it under the pointer; returns the index it would be inserted at, in the order it is in now. */
    move(x: number) {
      if (!lifted) { lifted = true; tab.dataset.lifted = '' }
      const left = Math.max(0, Math.min(inRow(x) - grab, last.left + last.width - own.width))
      const middle = left + own.width / 2
      let to = from
      places.forEach((item, index) => {
        const its = item.left + item.width / 2
        if (index < from && middle < its) to = Math.min(to, index)
        if (index > from && middle > its) to = index
      })
      all.forEach((_, index) => { if (index !== from) place(index, index > from && index <= to ? -step : index < from && index >= to ? step : 0, aside) })
      place(from, left - own.left, 'none')
      return to > from ? to + 1 : to
    },
    /** The pointer is over something else: every tab goes back to its place. */
    rest() {
      if (!lifted) return
      lifted = false
      delete tab.dataset.lifted
      all.forEach(letGo)
      letGoBar(row)
    },
    /** Dropped or cancelled. In a new order useGlide has already sent the tabs to their places by then. */
    end() { requestAnimationFrame(() => this.rest()) },
  }
}

// ---- Folders ----
/** The rows inside a folder: they unfold when it was clicked open and fold up when it was clicked shut. `clicked`
 *  says whether it was this folder. */
export function Unfold({ clicked, children }: { clicked: () => boolean; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null)
  const asked = useRef(clicked)
  asked.current = clicked
  useLayoutEffect(() => {
    const node = ref.current!
    const plays = () => asked.current() && moves() && node.childElementCount <= tooMany
    if (plays()) {
      node.animate([{ height: 0, overflow: 'clip' }, { height: node.offsetHeight + 'px', overflow: 'clip' }], { duration: 260, easing: ease })
      ;[...node.children].slice(0, 24).forEach((row, index) => row.animate([{ opacity: 0, transform: 'translateY(-8px)' }, { opacity: 1, transform: 'none' }], { duration: 280, delay: 20 + Math.min(index, 8) * 18, easing: glide, fill: 'backwards' }))
    }
    return () => {
      if (!node.isConnected || !plays()) return
      const height = node.offsetHeight, copy = ghostOf(node)
      node.parentNode!.insertBefore(copy, node)
      leave(copy, [{ height: height + 'px', opacity: 1, overflow: 'clip' }, { height: 0, opacity: 0, overflow: 'clip' }], 190)
    }
  }, [])
  return <div ref={ref} role="group">{children}</div>
}

// ---- Files read again ----
/** Call when a refresh is asked for. What it returns puts the new list in: the old one goes pale, changes while
 *  it is, and comes back. That is never sooner than most of a turn of the button's arrows, or it would look like
 *  the press and not like the new files. */
export function willRefresh() {
  const plays = moves(), asked = performance.now()
  const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms))
  return async (tree: HTMLElement | null, apply: () => void) => {
    if (!plays || !tree) { apply(); return }
    await wait(Math.max(0, 420 - (performance.now() - asked)))
    const rows = () => [...tree.querySelectorAll<HTMLElement>('.tree-row')]
    const before = new Set(rows().map(row => row.title))
    const pale = tree.animate([{ opacity: 1 }, { opacity: .28 }], { duration: 150, easing: ease, fill: 'forwards' })
    await wait(150)
    flushSync(apply)
    pale.cancel()
    tree.animate([{ opacity: .28 }, { opacity: 1 }], { duration: 420, easing: 'ease' })
    const added = rows().filter(row => !before.has(row.title))
    if (added.length <= many) for (const row of added) {
      row.animate([{ transform: 'translateY(-8px)' }, { transform: 'none' }], { duration: moveTime, easing: glide })
      // Marked for a moment, so it can be found.
      row.animate([{ backgroundColor: 'var(--selection)' }, { backgroundColor: 'var(--selection)', offset: .55 }, {}], { duration: 1800, easing: 'ease' })
    }
  }
}

// ---- Labels ----
/** A label that rolls over to the next one when `id` changes. `grow`: its width follows. */
export function Roll({ id, text, icon, grow }: { id: string | number; text: string; icon?: ReactNode; grow?: boolean }) {
  const ref = useRef<HTMLSpanElement>(null)
  const last = useRef<{ id: string | number; text: string; copy: HTMLElement; width: number } | null>(null)
  useLayoutEffect(() => {
    const box = ref.current!, now = box.querySelector<HTMLElement>(':scope > .roll-now')!, before = last.current
    box.querySelectorAll(':scope > .is-ghost').forEach(copy => copy.remove())
    const width = box.offsetWidth
    last.current = { id, text, copy: ghostOf(now), width }
    if (!before || before.id === id || before.text === text || !moves()) return
    box.prepend(before.copy)
    leave(before.copy, [{ opacity: 1, transform: 'none' }, { opacity: 0, transform: 'translateY(-14px)' }], 170)
    now.animate([{ opacity: 0, transform: 'translateY(14px)' }, { opacity: 1, transform: 'none' }], { duration: moveTime, easing: glide })
    if (grow && before.width !== width) box.animate([{ width: before.width + 'px' }, { width: width + 'px' }], { duration: 300, easing: glide })
  }, [id, text])
  return <span ref={ref} className="roll"><span className="roll-now">{icon}{text}</span></span>
}

/** A tick that draws itself. */
export const Tick = ({ size = 14 }: { size?: number }) => <span className="tick"><Icon glyph={Check} size={size} /></span>

/** `value` for a moment after it changed, then null: for a “Done” that goes away by itself. */
export function useMoment<T>(value: T, ms: number): T | null {
  const [shown, setShown] = useState<T | null>(null)
  const seen = useRef(value)
  useEffect(() => {
    if (Object.is(seen.current, value)) return
    seen.current = value
    setShown(value)
    const timer = setTimeout(() => setShown(null), ms)
    return () => clearTimeout(timer)
  }, [value])
  return shown
}

/** An icon button whose icon turns until its work is done (whole turns only) and then is a tick for a moment,
 *  unless the work failed. */
export function TurnButton({ glyph, label, busy, failed, back, size, className = '', ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { glyph: LucideIcon; label: string; busy: boolean; failed?: boolean; /** Turns to the left. */ back?: boolean; size?: number }) {
  const ref = useRef<HTMLButtonElement>(null)
  const state = useRef({ busy, failed })
  state.current = { busy, failed }
  const [tick, setTick] = useState(false)
  const starts = useStarts(busy)
  useEffect(() => {
    if (!busy) return
    let live = true, turn: Animation | undefined, timer: ReturnType<typeof setTimeout> | undefined
    setTick(false)
    const done = () => { if (!live || state.current.failed) return; setTick(true); timer = setTimeout(() => setTick(false), 1400) }
    const go = () => {
      if (!live) return
      const svg = ref.current?.querySelector('svg')
      if (!svg || reducedMotion()) { if (state.current.busy) timer = setTimeout(go, 150); else done(); return }
      turn = svg.animate([{ transform: 'none' }, { transform: `rotate(${back ? -360 : 360}deg)` }], { duration: 620, easing: 'linear' })
      turn.onfinish = () => { if (state.current.busy) go(); else done() }
    }
    go()
    return () => { live = false; turn?.cancel(); clearTimeout(timer) }
  // Starts with the work and outlives it: the last turn ends by itself.
  }, [starts])
  return <button ref={ref} type="button" className={'icon-btn ' + className} title={label} aria-label={label} aria-busy={busy || undefined} {...props}>{tick ? <Tick size={size ?? 15} /> : <Icon glyph={glyph} size={size} />}</button>
}
/** Counts the times `busy` became true. */
function useStarts(busy: boolean) {
  const count = useRef(0), was = useRef(false)
  if (busy && !was.current) count.current++
  was.current = busy
  return count.current
}
