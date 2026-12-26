import { createRoot } from 'react-dom/client'
import App from './App'
import { WindowBoundary } from './ErrorScreen'
import { installHints } from './hints'
import './styles.css'

// The window itself never scrolls: if focus or scrollIntoView nudges the page sideways (or
// down), put it straight back, so the whole interface doesn't drift.
const page = () => document.scrollingElement ?? document.documentElement
const settle = () => { const element = page(); if (element.scrollLeft || element.scrollTop) { element.scrollLeft = 0; element.scrollTop = 0 } }
window.addEventListener('scroll', settle, { passive: true })
document.getElementById('root')?.addEventListener('scroll', event => { const root = event.currentTarget as HTMLElement; root.scrollLeft = 0; root.scrollTop = 0 }, { passive: true })

// On Windows the web view is allowed to see pinch gestures (so the PDF, TeX and image viewers can zoom
// with them), which also turns on its own page zoom. The whole interface never zooms: Ctrl+wheel,
// pinches and Ctrl+= / - / 0 outside a viewer are swallowed here (the viewers and the editor's own
// text zoom still get them first).
window.addEventListener('wheel', event => { if (event.ctrlKey || event.metaKey) event.preventDefault() }, { passive: false })
window.addEventListener('keydown', event => {
  if ((event.ctrlKey || event.metaKey) && !event.altKey && ['=', '+', '-', '_', '0'].includes(event.key)) event.preventDefault()
})
// Ctrl/Cmd+A selects text only where there is text to select: a field, an editor or a terminal. Anywhere else
// (the file tree, the assistant, headings, line numbers) it does nothing rather than selecting the whole window.
window.addEventListener('keydown', event => {
  if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== 'a') return
  const target = event.target instanceof Element ? event.target : null
  if (!target?.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], .cm-editor, .xterm')) event.preventDefault()
}, true)
// No autofill history in the app's fields (the find bar would otherwise offer every past search).
document.addEventListener('focusin', event => {
  const field = event.target
  if ((field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) && !field.hasAttribute('autocomplete')) field.setAttribute('autocomplete', 'off')
}, true)
// A touch-screen pinch zooms a viewer (see DocViewers), never the page.
document.documentElement.style.touchAction = 'pan-x pan-y'

// Scrollbars everywhere (sidebars, the PDF and TeX views, lists) show while scrolling or when the pointer
// is near them, then fade away again.
const fading = new WeakMap<Element, ReturnType<typeof setTimeout>>()
document.addEventListener('scroll', event => {
  const element = event.target
  if (!(element instanceof HTMLElement)) return
  element.classList.add('is-scrolling')
  clearTimeout(fading.get(element))
  fading.set(element, setTimeout(() => element.classList.remove('is-scrolling'), 900))
}, { capture: true, passive: true })
let nearBar: HTMLElement | null = null, pointerFrame = 0, lastPointer: PointerEvent | null = null
const scrollable = (element: HTMLElement) => {
  if (element.scrollHeight <= element.clientHeight + 1 && element.scrollWidth <= element.clientWidth + 1) return false
  const style = getComputedStyle(element)
  return /(auto|scroll)/.test(style.overflowY + ' ' + style.overflowX)
}
document.addEventListener('pointermove', event => {
  lastPointer = event
  if (pointerFrame) return
  pointerFrame = requestAnimationFrame(() => {
    pointerFrame = 0
    const at = lastPointer
    if (!at) return
    let element = at.target instanceof HTMLElement ? at.target : null, found: HTMLElement | null = null
    for (let depth = 0; element && depth < 10; depth++, element = element.parentElement) if (scrollable(element)) { found = element; break }
    if (found) { const box = found.getBoundingClientRect(); if (box.right - at.clientX > 16 && box.bottom - at.clientY > 16) found = null }
    if (found !== nearBar) { nearBar?.classList.remove('is-near-bar'); found?.classList.add('is-near-bar'); nearBar = found }
  })
}, { passive: true })

installHints()

createRoot(document.getElementById('root')!).render(<WindowBoundary><App /></WindowBoundary>)
