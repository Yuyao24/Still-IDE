import { useCallback, useLayoutEffect, useRef, useState, type RefObject } from 'react'

/** Whether the tabs need more room than they have. The button that then appears takes some of it, so its own
 *  width counts as room when deciding whether it can go again. */
export function useTabOverflow(ref: RefObject<HTMLElement | null>, selected: string, key: string) {
  const [over, setOver] = useState(false)
  const shown = useRef(over)
  shown.current = over
  useLayoutEffect(() => {
    const node = ref.current
    if (!node) return
    const reveal = () => {
      const tab = node.querySelector<HTMLElement>('.tab.is-active')
      if (!tab) return
      // Straight there: a smooth scroll would be overtaken by the next change of width.
      const left = tab.offsetLeft - 12, right = tab.offsetLeft + tab.offsetWidth + 12
      if (left < node.scrollLeft) node.scrollLeft = left
      else if (right > node.scrollLeft + node.clientWidth) node.scrollLeft = right - node.clientWidth
    }
    let width = -1
    const measure = () => {
      const more = node.parentElement?.querySelector<HTMLElement>('.tab-more')
      const room = node.clientWidth + (shown.current && more ? more.offsetWidth + 10 : 0)
      // Up to the last thing in the row. Not scrollWidth: the line under the open tab counts there, and it can
      // still be where a closed tab was. Nor the picture of a closed tab that is fading out.
      const last = [...node.children].filter((item): item is HTMLElement => item instanceof HTMLElement && !item.classList.contains('slider') && !item.classList.contains('is-ghost')).at(-1)
      setOver(last ? last.offsetLeft + last.offsetWidth > room + 1 : false)
      // Only when the width changed: scrolling away to look at other tabs is left alone.
      if (node.clientWidth !== width) { width = node.clientWidth; reveal() }
    }
    measure()
    reveal()
    const observer = new ResizeObserver(measure)
    observer.observe(node)
    node.querySelectorAll('.tab').forEach(tab => observer.observe(tab))
    return () => observer.disconnect()
  }, [selected, key, over])
  return over
}

/** How the row above the bottom panel is laid out. `tabs`: how many of the panel tabs fit, 0 for one button
 *  that names the open one. `sessions`: whether the terminals fit beside them. */
export interface DrawerFit { tabs: number; sessions: boolean }

const MORE = 58
/** Widths in pixels. `active`: which tab is open; it always shows, in place of the last if need be. */
export function fitDrawer(room: number, tabs: number[], sessions: number[], active: number, gap = 22): DrawerFit {
  const row = (list: number[]) => list.reduce((sum, width) => sum + width, 0) + gap * Math.max(0, list.length - 1)
  if (sessions.length) {
    // The terminals' own row: a line and some space in front, 2 pixels between them.
    const all = sessions.reduce((sum, width) => sum + width + 2, 31), one = 31 + Math.min(200, Math.max(...sessions) + 20)
    const picker = tabs[active] + 24
    if (row(tabs) + all <= room) return { tabs: tabs.length, sessions: true }
    if (row(tabs) + one <= room && sessions.length > 1) return { tabs: tabs.length, sessions: false }
    return { tabs: 0, sessions: picker + all <= room }
  }
  if (row(tabs) <= room) return { tabs: tabs.length, sessions: true }
  for (let count = tabs.length - 1; count > 0; count--) if (row(fittingTabs(tabs.map((_, index) => index), count, active).map(index => tabs[index])) + gap + MORE <= room) return { tabs: count, sessions: true }
  return { tabs: 0, sessions: true }
}
/** The first `count`, with the open one in place of the last if it isn't among them. */
export function fittingTabs<T>(list: T[], count: number, active: number): T[] {
  return active < count ? list.slice(0, count) : [...list.slice(0, count - 1), list[active]]
}

/** Measures the row (its hidden copy, `.drawer-measure`, always holds everything) and says what fits. */
export function useDrawerFit(active: number, key: string) {
  const ref = useRef<HTMLDivElement | null>(null)
  const [fit, setFit] = useState<DrawerFit>({ tabs: 99, sessions: true })
  const measure = useCallback(() => {
    const nav = ref.current
    if (!nav?.clientWidth) return
    const widths = (kind: string) => [...nav.querySelectorAll<HTMLElement>('.drawer-measure > .' + kind)].map(item => item.getBoundingClientRect().width)
    const style = getComputedStyle(nav)
    const room = nav.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) - 16 - (nav.querySelector<HTMLElement>('.drawer-actions')?.offsetWidth ?? 0)
    const tabs = widths('drawer-tab')
    if (!tabs.length) return
    const next = fitDrawer(room, tabs, widths('session'), active)
    setFit(previous => previous.tabs === next.tabs && previous.sessions === next.sessions ? previous : next)
  }, [active])
  useLayoutEffect(() => {
    const nav = ref.current
    if (!nav) return
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(nav)
    nav.querySelectorAll('.drawer-measure > *, .drawer-actions').forEach(item => observer.observe(item))
    return () => observer.disconnect()
  }, [measure, key])
  return { ref, fit }
}
