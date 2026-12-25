// Where the keyboard is: tab rows that are one stop, dialogs that keep the focus, and going back to
// where you were when one of them closes.
import type { KeyboardEvent as ReactKeyboardEvent } from 'react'

/** What had the focus last, newest at the end. A menu's row is gone once its action opens a dialog, so one
 *  remembered element isn't enough to find the way back. */
let trail: HTMLElement[] = []

const visible = (element: HTMLElement) => element.isConnected && !element.closest('[inert], .is-exiting') && element.getClientRects().length > 0

/** Called when `closing` goes away: if the focus was in it (or is nowhere), it goes back to what had it before. */
export function returnFocus(closing: HTMLElement | null) {
  const now = document.activeElement
  if (now && now !== document.body && !closing?.contains(now)) return
  const back = trail.filter(element => !closing?.contains(element) && visible(element) && !(element as HTMLButtonElement).disabled).at(-1)
  back?.focus({ preventScroll: true })
}

const stops = 'a[href], button, input, select, textarea, summary, [tabindex], [contenteditable="true"]'
const canStop = (element: HTMLElement) => element.tabIndex >= 0 && !(element as HTMLButtonElement).disabled && visible(element) && getComputedStyle(element).visibility !== 'hidden'

/** Tab goes round inside the dialog on top, never to the page behind it. */
function keepInside(event: KeyboardEvent) {
  if (event.key !== 'Tab' || event.defaultPrevented || event.ctrlKey || event.altKey || event.metaKey) return
  const dialog = [...document.querySelectorAll<HTMLElement>('[aria-modal="true"]')].filter(element => !element.closest('.is-exiting')).at(-1)
  if (!dialog) return
  const now = document.activeElement as HTMLElement | null
  // Something over the dialog has its own keys (a menu, a notification).
  if (now && now !== document.body && !dialog.contains(now) && now.closest('.menu, .toast, .note-list')) return
  const all = [...dialog.querySelectorAll<HTMLElement>(stops)].filter(canStop)
  // Of a group of radio buttons only one is a stop, so the browser would leave from any of them.
  const end = event.shiftKey ? all[0] : all.at(-1)
  if (!all.length) { event.preventDefault(); return }
  const group = (element: Element | null | undefined) => element instanceof HTMLInputElement && element.type === 'radio' && element.name ? element.name : null
  if (!now || !dialog.contains(now) || now === end || (group(now) && group(now) === group(end))) {
    event.preventDefault()
    ;(event.shiftKey ? all.at(-1) : all[0])?.focus()
  }
}

if (typeof window !== 'undefined') {
  window.addEventListener('focusin', event => {
    const element = event.target as HTMLElement
    // The rows of a menu are never gone back to.
    if (element === document.body || element.closest('.menu')) return
    trail = [...trail.filter(item => item !== element && item.isConnected), element].slice(-200)
  })
  window.addEventListener('keydown', keepInside)
}

/** The arrow keys in a row of tabs (put it on the tablist). They open the tab they reach, unless `onlyMove`:
 *  then Enter does, for tabs that start something. The focus stays in the row, whatever the opened part does.
 *  True if another tab was opened. */
export function tabKeys(event: ReactKeyboardEvent<HTMLElement>, onlyMove = false): boolean {
  if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key) || event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return false
  const row = event.currentTarget
  const tabs = [...row.querySelectorAll<HTMLButtonElement>('[role="tab"]')].filter(tab => !tab.disabled)
  const at = tabs.indexOf((event.target as Element).closest('[role="tab"]') as HTMLButtonElement)
  if (at < 0) return false
  event.preventDefault()
  const next = tabs[event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1 : (at + (event.key === 'ArrowLeft' ? tabs.length - 1 : 1)) % tabs.length]
  next.focus()
  if (onlyMove || next === tabs[at]) return false
  next.click()
  // What was opened may take the focus as it appears (the search box, the terminal).
  let frames = 3
  // Until the next key: that one may lead away.
  window.addEventListener('keydown', () => { frames = 0 }, { capture: true, once: true })
  const stay = () => {
    if (!frames) return
    const now = document.activeElement
    if (now !== next && (now === document.body || !now?.closest('[role="tablist"], [role="dialog"], .menu')) && next.isConnected) next.focus()
    if (--frames) requestAnimationFrame(stay)
  }
  requestAnimationFrame(stay)
  return true
}

/** A row of tabs is one Tab stop: the open one, or the first when none is. */
export const tabStop = (open: boolean, index: number, anyOpen = true) => open || (!anyOpen && index === 0) ? 0 : -1
