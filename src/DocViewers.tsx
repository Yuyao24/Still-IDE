// Viewers for files that aren't edited as code: PDFs (drawn with pdf.js, so they look the same
// on every platform), images, and LaTeX — compiled to PDF with the TeX installed on the machine,
// or, without one, a quick reading view with the maths typeset.
import { type RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type * as Pdfjs from 'pdfjs-dist'
import type Katex from 'katex'
import workerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url'
import 'katex/dist/katex.min.css'
import DOMPurify from 'dompurify'
import { Minus, Plus, Scan, StickyNote } from 'lucide-react'
import { IconButton } from './ui'

// pdf.js and KaTeX are large, so each loads the first time a PDF or a LaTeX reading view is shown.
let pdfjsLoading: Promise<typeof Pdfjs> | null = null
function loadPdfjs() {
  pdfjsLoading ??= import('pdfjs-dist').then(module => { module.GlobalWorkerOptions.workerSrc = workerUrl; return module })
  return pdfjsLoading
}
let katex: typeof Katex | null = null
let katexLoading: Promise<void> | null = null
/** KaTeX, loading it if needed; the returned number changes once it has loaded, so typeset views redraw. */
function useKatex() {
  const [ready, setReady] = useState(katex ? 1 : 0)
  useEffect(() => {
    if (katex) return
    let live = true
    katexLoading ??= import('katex').then(module => { katex = module.default })
    void katexLoading.then(() => { if (live) setReady(1) })
    return () => { live = false }
  }, [])
  return ready
}

export type BinaryKind = 'pdf' | 'image'
export function binaryKind(path: string): BinaryKind | null {
  const extension = path.split('.').at(-1)?.toLowerCase() ?? ''
  if (extension === 'pdf') return 'pdf'
  if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'avif'].includes(extension)) return 'image'
  return null
}

export function fromBase64(text: string) {
  const binary = atob(text)
  const bytes = new Uint8Array(binary.length)
  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index)
  return bytes
}

// ---- Zoom (shared by the viewers) ----
/** True when Ctrl+= / Ctrl+- / Ctrl+0 should zoom a viewer rather than the code: the viewer has
 *  focus, or the pointer is over it while the caret isn't in an editor. */
export function viewerTakesZoom(element?: Element | null) {
  const active = document.activeElement
  const focused = active?.closest('[data-zoom]')
  if (focused) return !element || focused === element
  if (active?.closest('.cm-editor, input, textarea, .xterm')) return false
  const hovered = [...document.querySelectorAll('[data-zoom]')].find(node => node.matches(':hover'))
  return Boolean(hovered) && (!element || hovered === element)
}

const clampZoom = (value: number) => Math.max(0.1, Math.min(8, value))
export type Zoom = number | 'fit' | 'page'

/** Where each open file's viewer was (zoom and scroll), so switching away and back keeps it. Cleared
 *  when the file's tab is closed (forgetViewer). */
const viewerMemory = new Map<string, { zoom: Zoom; left: number; top: number }>()
export function forgetViewer(key: string) {
  // After the viewer has unmounted (it saves its place as it goes).
  const forget = () => { for (const name of [...viewerMemory.keys()]) if (name === key || name.startsWith(key + '#')) viewerMemory.delete(name) }
  forget()
  setTimeout(forget, 60)
}
function useViewerMemory(key: string | undefined, host: RefObject<HTMLElement | null>, zoom: Zoom) {
  const latest = useRef(zoom)
  latest.current = zoom
  // Keep the scroll position as it changes, and the zoom.
  useEffect(() => {
    const element = host.current
    if (!key || !element) return
    const save = () => viewerMemory.set(key, { zoom: latest.current, left: element.scrollLeft, top: element.scrollTop })
    element.addEventListener('scroll', save, { passive: true })
    return () => { save(); element.removeEventListener('scroll', save) }
  }, [key, host])
  useEffect(() => {
    if (!key) return
    const element = host.current
    viewerMemory.set(key, { zoom, left: element?.scrollLeft ?? 0, top: element?.scrollTop ?? 0 })
  }, [zoom, key])
}

/** Ctrl+wheel, trackpad pinch (which arrives as Ctrl+wheel, or as gesture events on a Mac), a two-finger
 *  pinch on a touch screen, and Ctrl+= / - / 0 zoom a viewer around the pointer. `reset` is Ctrl+0. */
function useViewerZoom(host: RefObject<HTMLElement | null>, scale: number, setZoom: (next: Zoom) => void, reset: Zoom = 'page') {
  const latest = useRef({ scale, setZoom, reset })
  latest.current = { scale, setZoom, reset }
  const pending = useRef<{ x: number; y: number; left: number; top: number; ratio: number } | null>(null)
  useEffect(() => {
    const element = host.current
    if (!element) return
    // The exact scale during a gesture: many tiny steps must add up, not round away.
    let exact = 0, exactAt = 0, frame = 0
    let queued: { scale: number; x: number; y: number } | null = null
    const apply = () => {
      frame = 0
      if (!queued) return
      const { scale: target, x, y } = queued
      queued = null
      const current = latest.current.scale
      if (Math.abs(target - current) < 0.0005) return
      const box = element.getBoundingClientRect()
      pending.current = { x: x - box.left, y: y - box.top, left: element.scrollLeft, top: element.scrollTop, ratio: target / current }
      latest.current.setZoom(target)
    }
    const zoomTo = (target: Zoom, clientX?: number, clientY?: number) => {
      if (typeof target !== 'number') { pending.current = null; exact = 0; latest.current.setZoom(target); return }
      const box = element.getBoundingClientRect()
      exact = clampZoom(target); exactAt = performance.now()
      queued = { scale: exact, x: clientX ?? box.left + box.width / 2, y: clientY ?? box.top + box.height / 2 }
      if (!frame) frame = requestAnimationFrame(apply)
    }
    const base = () => exact && performance.now() - exactAt < 400 ? exact : latest.current.scale
    const wheel = (event: WheelEvent) => {
      if (!(event.ctrlKey || event.metaKey)) return
      // Also stops the web view zooming the whole window.
      event.preventDefault()
      const delta = event.deltaMode === 1 ? event.deltaY * 16 : event.deltaMode === 2 ? event.deltaY * 400 : event.deltaY
      // Pinches send many small deltas; a mouse wheel notch is ~100 and is capped to one comfortable step.
      zoomTo(base() * Math.exp(-Math.max(-0.2, Math.min(0.2, delta * 0.01))), event.clientX, event.clientY)
    }
    // Safari / WKWebView (macOS) report trackpad pinches as gesture events with a scale.
    let gestureBase = 1
    const gestureStart = (event: Event) => { event.preventDefault(); gestureBase = latest.current.scale }
    const gestureChange = (event: Event) => {
      event.preventDefault()
      const gesture = event as Event & { scale: number; clientX: number; clientY: number }
      zoomTo(gestureBase * gesture.scale, gesture.clientX, gesture.clientY)
    }
    // Touch screens: two fingers.
    const touches = new Map<number, { x: number; y: number }>()
    let pinch: { distance: number; scale: number } | null = null
    const spread = () => { const [a, b] = [...touches.values()]; return { distance: Math.hypot(a.x - b.x, a.y - b.y), x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 } }
    const down = (event: PointerEvent) => {
      if (!element.contains(document.activeElement)) element.focus({ preventScroll: true })
      if (event.pointerType !== 'touch') return
      touches.set(event.pointerId, { x: event.clientX, y: event.clientY })
      if (touches.size === 2) pinch = { distance: spread().distance, scale: latest.current.scale }
    }
    const moveTouch = (event: PointerEvent) => {
      if (!touches.has(event.pointerId)) return
      touches.set(event.pointerId, { x: event.clientX, y: event.clientY })
      if (pinch && touches.size === 2) { const now = spread(); zoomTo(pinch.scale * now.distance / Math.max(1, pinch.distance), now.x, now.y) }
    }
    const up = (event: PointerEvent) => { touches.delete(event.pointerId); if (touches.size < 2) pinch = null }
    const key = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || !['=', '+', '-', '_', '0'].includes(event.key) || !viewerTakesZoom(element)) return
      event.preventDefault()
      event.stopImmediatePropagation()
      if (event.key === '0') zoomTo(latest.current.reset)
      else zoomTo(base() * (event.key === '-' || event.key === '_' ? 1 / 1.2 : 1.2))
    }
    element.addEventListener('wheel', wheel, { passive: false })
    element.addEventListener('gesturestart', gestureStart)
    element.addEventListener('gesturechange', gestureChange)
    element.addEventListener('pointerdown', down)
    element.addEventListener('pointermove', moveTouch)
    element.addEventListener('pointerup', up)
    element.addEventListener('pointercancel', up)
    window.addEventListener('keydown', key, true)
    return () => {
      cancelAnimationFrame(frame)
      element.removeEventListener('wheel', wheel)
      element.removeEventListener('gesturestart', gestureStart)
      element.removeEventListener('gesturechange', gestureChange)
      element.removeEventListener('pointerdown', down)
      element.removeEventListener('pointermove', moveTouch)
      element.removeEventListener('pointerup', up)
      element.removeEventListener('pointercancel', up)
      window.removeEventListener('keydown', key, true)
    }
  }, [host])
  useLayoutEffect(() => {
    const element = host.current, at = pending.current
    if (!element || !at) return
    pending.current = null
    element.scrollLeft = (at.left + at.x) * at.ratio - at.x
    element.scrollTop = (at.top + at.y) * at.ratio - at.y
  }, [scale])
}

/** The zoom controls show while the pointer moves over the viewer (or the zoom changes), and fade
 *  away after a couple of seconds. */
function useIdleTools(host: RefObject<HTMLElement | null>, nudge: unknown) {
  const [shown, setShown] = useState(true)
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined)
  useEffect(() => {
    const wake = () => {
      setShown(true)
      clearTimeout(timer.current)
      timer.current = setTimeout(() => { if (!host.current?.parentElement?.querySelector('.pdf-tools:hover')) setShown(false) }, 1800)
    }
    wake()
    const element = host.current?.parentElement
    element?.addEventListener('pointermove', wake)
    return () => { element?.removeEventListener('pointermove', wake); clearTimeout(timer.current) }
  }, [host, nudge])
  return shown
}

const modKey = () => (navigator.platform.startsWith('Mac') ? '⌘' : 'Ctrl')
function ZoomTools({ scale, mode, onZoom, shown = true, children, page = true }: { scale: number; mode: Zoom; onZoom: (next: Zoom) => void; shown?: boolean; children?: React.ReactNode; page?: boolean }) {
  return <div className={'pdf-tools' + (shown ? '' : ' is-idle')}>
    {children}
    <IconButton glyph={Minus} label={'Zoom out (' + modKey() + '+-)'} onClick={() => onZoom(clampZoom(scale / 1.2))} />
    <button className="pdf-zoom" onClick={() => onZoom(1)} title="Actual size">{Math.round(scale * 100)}%</button>
    <IconButton glyph={Plus} label={'Zoom in (' + modKey() + '+=)'} onClick={() => onZoom(clampZoom(scale * 1.2))} />
    {page && <IconButton glyph={StickyNote} label={'Whole page (' + modKey() + '+0)'} className={mode === 'page' ? 'is-on' : ''} onClick={() => onZoom('page')} />}
    <IconButton glyph={Scan} label="Fit width" className={mode === 'fit' ? 'is-on' : ''} onClick={() => onZoom('fit')} />
  </div>
}

// ---- PDF ----
interface PageBox { width: number; height: number }

/** `problem`: why the file couldn't be read. */
export function PdfView({ data, label, memory, problem }: { data: Uint8Array | null; label?: string; memory?: string; problem?: string }) {
  const host = useRef<HTMLDivElement>(null)
  const [doc, setDoc] = useState<Pdfjs.PDFDocumentProxy | null>(null)
  const [boxes, setBoxes] = useState<PageBox[]>([])
  const [error, setError] = useState<string | null>(null)
  const remembered = useRef(memory ? viewerMemory.get(memory) : undefined)
  const [zoom, setZoom] = useState<Zoom>(remembered.current?.zoom ?? 'page')
  const [width, setWidth] = useState(800)
  const [height, setHeight] = useState(600)
  const [page, setPage] = useState(1)
  const keep = useRef<{ top: number; height: number } | null>(null)
  const shown = useRef<Pdfjs.PDFDocumentLoadingTask | null>(null)

  useEffect(() => {
    if (!data) return
    let cancelled = false
    setError(null)
    // pdf.js takes ownership of the buffer it is given, so hand it a copy.
    let task: Pdfjs.PDFDocumentLoadingTask | null = null
    void loadPdfjs().then(pdfjs => {
    if (cancelled) return
    const current = task = pdfjs.getDocument({ data: data.slice() })
    current.promise.then(async loaded => {
      const sizes: PageBox[] = []
      for (let number = 1; number <= loaded.numPages && !cancelled; number++) {
        const viewport = (await loaded.getPage(number)).getViewport({ scale: 1 })
        sizes.push({ width: viewport.width, height: viewport.height })
      }
      if (cancelled) return
      // A recompiled document keeps its place.
      const scroller = host.current
      if (scroller && scroller.scrollHeight > scroller.clientHeight) keep.current = { top: scroller.scrollTop, height: scroller.scrollHeight }
      const previous = shown.current
      shown.current = current
      setDoc(loaded)
      setBoxes(sizes)
      if (previous) setTimeout(() => { void previous.destroy().catch(() => {}) }, 500)
    }).catch(problem => { if (!cancelled) setError(String((problem as Error)?.message ?? problem)) })
    }).catch(problem => { if (!cancelled) setError(String((problem as Error)?.message ?? problem)) })
    return () => { cancelled = true; if (task && shown.current !== task) void task.destroy().catch(() => {}) }
  }, [data])
  useEffect(() => () => { void shown.current?.destroy().catch(() => {}) }, [])

  useEffect(() => {
    const element = host.current
    if (!element) return
    const observer = new ResizeObserver(() => { setWidth(element.clientWidth); setHeight(element.clientHeight) })
    observer.observe(element)
    setWidth(element.clientWidth); setHeight(element.clientHeight)
    return () => observer.disconnect()
  }, [])

  useEffect(() => {
    const scroller = host.current
    if (scroller && keep.current) {
      scroller.scrollTop = keep.current.top * (scroller.scrollHeight / Math.max(1, keep.current.height))
      keep.current = null
    } else if (scroller && remembered.current && boxes.length) {
      // Back on a document seen earlier: where it was.
      scroller.scrollLeft = remembered.current.left
      scroller.scrollTop = remembered.current.top
      remembered.current = undefined
    }
  }, [boxes])

  const widest = Math.max(1, ...boxes.map(box => box.width))
  const tallest = Math.max(1, ...boxes.map(box => box.height))
  // Fit width fills the pane; whole page (the default) shows a full page, which is further out on wide panes.
  const fitWidth = Math.max(0.1, (width - 48) / widest)
  const scale = zoom === 'fit' ? fitWidth : zoom === 'page' ? Math.max(0.1, Math.min(fitWidth, (height - 48) / tallest)) : zoom
  useViewerZoom(host, scale, setZoom)
  useViewerMemory(memory, host, zoom)
  const toolsShown = useIdleTools(host, zoom)
  function onScroll() {
    const scroller = host.current
    if (!scroller) return
    const pages = [...scroller.querySelectorAll<HTMLElement>('.pdf-page')]
    const middle = scroller.scrollTop + scroller.clientHeight / 3
    const current = pages.findIndex(node => node.offsetTop + node.offsetHeight > middle)
    setPage(current < 0 ? pages.length : current + 1)
  }

  return <div className="pdf-view">
    <div className="pdf-scroll" ref={host} onScroll={onScroll} data-zoom tabIndex={-1}>
      {error || problem ? <p className="doc-message">This PDF couldn't be shown: {error || problem}</p>
        : !doc ? <p className="doc-message">Opening {label ?? 'the PDF'}…</p>
          : boxes.map((box, index) => <PdfPage key={index} doc={doc} number={index + 1} box={box} scale={scale} />)}
    </div>
    {doc && <ZoomTools scale={scale} mode={zoom} onZoom={setZoom} shown={toolsShown}><span className="pdf-page-count">{page} / {boxes.length}</span></ZoomTools>}
  </div>
}

function PdfPage({ doc, number, box, scale }: { doc: Pdfjs.PDFDocumentProxy; number: number; box: PageBox; scale: number }) {
  const holder = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const [visible, setVisible] = useState(number <= 2)
  useEffect(() => {
    const element = holder.current
    if (!element) return
    const observer = new IntersectionObserver(entries => { if (entries.some(entry => entry.isIntersecting)) setVisible(true) }, { rootMargin: '600px 0px' })
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  const rendered = useRef(false)
  useEffect(() => {
    if (!visible || !canvas.current) return
    let cancelled = false
    let task: ReturnType<Pdfjs.PDFPageProxy['render']> | null = null
    // While zooming, the old picture stretches with the page; it's drawn sharp once the zoom rests.
    const wait = rendered.current ? 140 : 0
    const timer = setTimeout(() => void doc.getPage(number).then(pdfPage => {
      if (cancelled || !canvas.current) return
      const ratio = window.devicePixelRatio || 1
      const viewport = pdfPage.getViewport({ scale: scale * ratio })
      const target = canvas.current
      target.width = Math.floor(viewport.width)
      target.height = Math.floor(viewport.height)
      task = pdfPage.render({ canvas: target, viewport })
      task.promise.then(() => { rendered.current = true }, () => {})
    }), wait)
    return () => { cancelled = true; clearTimeout(timer); task?.cancel() }
  }, [doc, number, scale, visible])
  return <div className="pdf-page" ref={holder} style={{ width: box.width * scale, height: box.height * scale }}>
    <canvas ref={canvas} style={{ width: '100%', height: '100%' }} aria-label={'Page ' + number} />
  </div>
}

// ---- Images ----
export function ImageView({ data, path, problem }: { data: Uint8Array | null; path: string; problem?: string }) {
  const host = useRef<HTMLDivElement>(null)
  const remembered = useRef(viewerMemory.get(path))
  const [zoom, setZoom] = useState<Zoom>(remembered.current?.zoom ?? 'page')
  const [size, setSize] = useState<{ width: number; height: number } | null>(null)
  const [box, setBox] = useState({ width: 800, height: 600 })
  const [damaged, setDamaged] = useState(false)
  useEffect(() => setDamaged(false), [data])
  const url = useMemo(() => {
    if (!data) return null
    const extension = path.split('.').at(-1)?.toLowerCase() ?? 'png'
    const type = extension === 'jpg' ? 'jpeg' : extension === 'ico' ? 'x-icon' : extension
    let binary = ''
    for (let index = 0; index < data.length; index += 0x8000) binary += String.fromCharCode(...data.subarray(index, index + 0x8000))
    return `data:image/${type};base64,${btoa(binary)}`
  }, [data, path])
  useEffect(() => {
    const element = host.current
    if (!element) return
    const observer = new ResizeObserver(() => setBox({ width: element.clientWidth, height: element.clientHeight }))
    observer.observe(element)
    return () => observer.disconnect()
  }, [])
  useEffect(() => {
    const element = host.current, at = remembered.current
    if (!element || !at || !size) return
    element.scrollLeft = at.left; element.scrollTop = at.top
    remembered.current = undefined
  }, [size])
  // Whole picture (the default): as large as fits, never blown up past actual size. Fit width fills the width.
  const fitWidth = size ? (box.width - 48) / size.width : 1
  const scale = zoom === 'page' ? Math.max(0.01, size ? Math.min(1, fitWidth, (box.height - 48) / size.height) : 1) : zoom === 'fit' ? Math.max(0.01, fitWidth) : zoom
  useViewerZoom(host, scale, setZoom)
  useViewerMemory(path, host, zoom)
  const toolsShown = useIdleTools(host, zoom)
  return <div className="image-frame"><div className="image-view" ref={host} data-zoom tabIndex={-1} onDoubleClick={() => setZoom(zoom === 'page' ? 1 : 'page')} title="Ctrl+scroll, pinch or Ctrl+= / - to zoom; double-click for actual size">
    {problem || damaged ? <p className="doc-message">This image couldn't be shown: {problem || 'the file is damaged, or isn’t the kind of image its name says.'}</p>
      : url ? <img src={url} alt={path} draggable={false} style={size ? { width: size.width * scale, height: size.height * scale } : undefined}
      onLoad={event => setSize({ width: event.currentTarget.naturalWidth, height: event.currentTarget.naturalHeight })}
      onError={() => { setDamaged(true); setSize(null) }} /> : <p className="doc-message">Opening the image…</p>}
  </div>
    {size && <ZoomTools scale={scale} mode={zoom} onZoom={setZoom} shown={toolsShown}>
      <span className="pdf-page-count">{size.width} × {size.height}{data ? ' · ' + (data.length / 1024).toFixed(data.length > 10240 ? 0 : 1) + ' KB' : ''}</span>
    </ZoomTools>}
  </div>
}

/** What is wrong with an SVG file, or null. */
export function svgProblem(text: string): string | null {
  if (!text.trim()) return 'the file is empty.'
  const parsed = new DOMParser().parseFromString(text, 'image/svg+xml')
  const error = parsed.querySelector('parsererror')
  if (!error) return parsed.documentElement.localName === 'svg' ? null : 'it doesn’t start with <svg>.'
  // Chromium's words ("error on line 3 at column 5: …") sit among advice about the page; WebKit's are the same.
  const words = /error on line (\d+) at column \d+: ([^\n]+?)(?=Below is|$)/m.exec(error.textContent ?? '')
  return words ? `line ${words[1]}: ${words[2].trim()}` : 'it isn’t complete.'
}

/** SVG files are edited as text; the preview draws them (scripts and event handlers removed). */
export function SvgView({ text, memory }: { text: string; memory?: string }) {
  const host = useRef<HTMLDivElement>(null)
  const [zoom, setZoom] = useState<Zoom>(() => (memory && viewerMemory.get(memory)?.zoom) || 1)
  const scale = typeof zoom === 'number' ? zoom : 1
  useViewerZoom(host, scale, setZoom, 1)
  useViewerMemory(memory, host, zoom)
  const toolsShown = useIdleTools(host, zoom)
  const clean = useMemo(() => DOMPurify.sanitize(text, { USE_PROFILES: { svg: true, svgFilters: true } }), [text])
  const problem = useMemo(() => svgProblem(text), [text])
  // A browser forgives some mistakes; what it can still draw stays below the message.
  const drawn = useMemo(() => !problem || /<(path|rect|circle|ellipse|line|polyline|polygon|text|image|use)\b/i.test(clean), [problem, clean])
  return <div className={'image-frame' + (problem ? ' has-problem' : '')}>
    {problem && <p className="svg-problem" role="status">This SVG has a mistake: {problem}</p>}
    {drawn && <><div className="image-view svg-view" ref={host} data-zoom tabIndex={-1}>
    <div className="svg-art" style={{ zoom: scale }} dangerouslySetInnerHTML={{ __html: clean }} />
  </div>
    <ZoomTools scale={scale} mode={zoom} page={false} shown={toolsShown} onZoom={next => setZoom(typeof next === 'number' ? next : 1)} /></>}
  </div>
}

// ---- LaTeX ----
export interface TexResult { pdf: string | null; engine: string | null; seconds: number; errors: { line: number; message: string }[]; log: string; notes?: string[]; /** Not compiled: the folder isn't trusted. */ restricted?: boolean }

export function TexPreview({ text, result, compiling, onJump, memory }: { text: string; result: TexResult | null; compiling: boolean; onJump: (line: number) => void; memory?: string }) {
  const pdf = useMemo(() => result?.pdf ? fromBase64(result.pdf) : null, [result?.pdf])
  const katexReady = useKatex()
  const rough = useMemo(() => result && !result.engine ? texToHtml(text) : '', [text, result, katexReady])
  const failed = Boolean(result && result.engine && !pdf)
  return <div className="tex-view">
    <div className={'tex-status' + (result?.errors.length || failed ? ' is-error' : '')}>
      {compiling ? 'Compiling…'
        : !result ? 'Save to compile.'
          : result.restricted ? 'This folder is restricted: showing a quick reading view.'
          : !result.engine ? 'No TeX found: showing a quick reading view. Install MiKTeX, TeX Live or Tectonic for the real PDF (if you just installed one, save again).'
            : result.errors.length ? `${result.errors.length} ${result.errors.length === 1 ? 'error' : 'errors'} · ${result.engine}`
              : !pdf ? `${result.engine} stopped without making a PDF`
                : `Compiled with ${result.engine} in ${result.seconds.toFixed(1)} s`}
    </div>
    {result?.notes?.length ? <div className="tex-notes">{result.notes.map((note, index) => <p key={index}>{note}</p>)}</div> : null}
    {result?.errors.length ? <div className="tex-errors">{result.errors.slice(0, 20).map((item, index) => <button key={index} onClick={() => onJump(item.line)}><b>{item.line ? 'Line ' + item.line : 'TeX'}</b> {item.message}</button>)}</div> : null}
    {result && !result.engine
      ? <div className="doc-preview"><article className="doc-body doc-markdown tex-rough" dangerouslySetInnerHTML={{ __html: rough }} /></div>
      : pdf ? <PdfView data={pdf} label="the compiled PDF" memory={memory} />
        : compiling || !result ? <p className="doc-message">Compiling…</p>
          : result.errors.length ? <p className="doc-message">No PDF yet. Fix the errors above and save.</p>
            // No errors Still could read: show what TeX said, so the reason is visible.
            : <div className="tex-log"><p className="doc-message">Here is the end of what {result.engine} printed:</p><pre>{result.log || '(nothing)'}</pre></div>}
  </div>
}

const escape = (value: string) => value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
function math(source: string, display: boolean) {
  if (!katex) return escape(source)
  try { return katex.renderToString(source, { displayMode: display, throwOnError: false, output: 'html' }) } catch { return escape(source) }
}

/** A rough HTML reading of a LaTeX document: structure, emphasis, lists and typeset maths. */
export function texToHtml(source: string): string {
  let text = source.replace(/(^|[^\\])%.*$/gm, '$1')
  const title = /\\title\{([^}]*)\}/.exec(text)?.[1]
  const author = /\\author\{([^}]*)\}/.exec(text)?.[1]
  const body = /\\begin\{document\}([\s\S]*?)(\\end\{document\}|$)/.exec(text)
  text = body ? body[1] : text
  const stash: string[] = []
  const keep = (html: string) => { stash.push(html); return `\u0000${stash.length - 1}\u0000` }
  // Verbatim and maths first, so nothing inside them is touched.
  text = text.replace(/\\begin\{(verbatim|lstlisting|minted)\}(?:\[[^\]]*\])?(?:\{[^}]*\})?([\s\S]*?)\\end\{\1\}/g, (_m, _k, code: string) => keep(`<pre><code>${escape(code.replace(/^\n/, ''))}</code></pre>`))
  text = text.replace(/\\begin\{(equation|align|gather|multline|displaymath|eqnarray)(\*?)\}([\s\S]*?)\\end\{\1\2\}/g, (_m, kind: string, _s, body: string) => keep(math(kind === 'align' || kind === 'eqnarray' ? `\\begin{aligned}${body.replace(/\\label\{[^}]*\}/g, '')}\\end{aligned}` : body.replace(/\\label\{[^}]*\}/g, ''), true)))
  text = text.replace(/\$\$([\s\S]+?)\$\$/g, (_m, body: string) => keep(math(body, true)))
  text = text.replace(/\\\[([\s\S]+?)\\\]/g, (_m, body: string) => keep(math(body, true)))
  text = text.replace(/\\\(([\s\S]+?)\\\)/g, (_m, body: string) => keep(math(body, false)))
  text = text.replace(/(^|[^\\])\$([^$]+?)\$/g, (_m, before: string, body: string) => before + keep(math(body, false)))
  text = escape(text)
  const heading = (level: number) => (_m: string, title: string) => keep(`<h${level}>${title}</h${level}>`)
  text = text.replace(/\\section\*?\{([^}]*)\}/g, heading(2)).replace(/\\subsection\*?\{([^}]*)\}/g, heading(3)).replace(/\\subsubsection\*?\{([^}]*)\}/g, heading(4))
    .replace(/\\paragraph\*?\{([^}]*)\}/g, (_m, title: string) => `<b>${title}</b> `)
  for (let pass = 0; pass < 3; pass++) {
    text = text.replace(/\\(?:textbf|bf)\{([^{}]*)\}/g, '<b>$1</b>').replace(/\\(?:textit|emph|it)\{([^{}]*)\}/g, '<i>$1</i>')
      .replace(/\\texttt\{([^{}]*)\}/g, '<code>$1</code>').replace(/\\underline\{([^{}]*)\}/g, '<u>$1</u>')
      .replace(/\\href\{([^}]*)\}\{([^{}]*)\}/g, '<a href="$1">$2</a>').replace(/\\url\{([^}]*)\}/g, '<a href="$1">$1</a>')
  }
  text = text.replace(/\\begin\{(itemize|enumerate|description)\}/g, (_m, kind: string) => kind === 'enumerate' ? '<ol>' : '<ul>')
    .replace(/\\end\{(itemize|enumerate|description)\}/g, (_m, kind: string) => kind === 'enumerate' ? '</ol>' : '</ul>')
    .replace(/\\item(?:\[([^\]]*)\])?\s*/g, (_m, label?: string) => '<li>' + (label ? `<b>${label}</b> ` : ''))
  text = text.replace(/\\begin\{(figure|table)\*?\}[\s\S]*?(?:\\caption\{([^}]*)\})?[\s\S]*?\\end\{\1\*?\}/g, (_m, kind: string, caption?: string) => keep(`<p class="tex-float">[${kind}${caption ? ': ' + caption : ''}]</p>`))
    .replace(/\\begin\{(abstract|quote|quotation|center)\}/g, '<blockquote>').replace(/\\end\{(abstract|quote|quotation|center)\}/g, '</blockquote>')
  text = text.replace(/\\maketitle/g, () => keep((title ? `<h1>${escape(title)}</h1>` : '') + (author ? `<p class="tex-author">${escape(author)}</p>` : '')))
  text = text.replace(/---/g, '—').replace(/--/g, '–').replace(/``/g, '“').replace(/''/g, '”').replace(/~/g, '&nbsp;').replace(/\\\\(\[[^\]]*\])?/g, '<br>')
    .replace(/\\(label|ref|cite|eqref|pageref)\{([^}]*)\}/g, (_m, kind: string, key: string) => kind === 'label' ? '' : `<span class="tex-ref">[${key}]</span>`)
    .replace(/\\(?:begin|end)\{[^}]*\}/g, '').replace(/\\[a-zA-Z]+\*?(\[[^\]]*\])?\{([^{}]*)\}/g, '$2').replace(/\\[a-zA-Z]+\*?/g, '').replace(/\\([%$&#_{}])/g, '$1').replace(/[{}]/g, '')
  const html = text.split(/\n\s*\n/).map(part => part.trim()).filter(Boolean).map(part => /^\u0000\d+\u0000$/.test(part) || /^<(h\d|ul|ol|pre|blockquote)/.test(part) ? part : `<p>${part}</p>`).join('\n')
  return html.replace(/\u0000(\d+)\u0000/g, (_m, index: string) => stash[Number(index)])
}
