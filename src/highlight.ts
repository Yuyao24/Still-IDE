// The colours of the code on screen. CodeMirror colours every line it draws from end to end, and it draws at
// least 10,000 characters of a long one (all of it, the first time), so a minified line became up to 800,000
// coloured pieces: opening it froze Still, and each key in it waited for the browser to lay them all out again.
// Here a very long line is coloured only around the part on screen, and the rest as it comes into view.
import { type Extension, Prec, RangeSetBuilder, StateEffect } from '@codemirror/state'
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate } from '@codemirror/view'
import { type HighlightStyle, forceParsing, syntaxHighlighting, syntaxTree } from '@codemirror/language'
import { type Tree } from '@lezer/common'
import { highlightTree } from '@lezer/highlight'

/** Lines longer than this are coloured in part. */
const long = 4000
/** How much is coloured before and after the part on screen, and how little may be left before more is. */
const around = 2000, spare = 500

interface Span { from: number; to: number }
/** Part of a long line: what's coloured of it, or what's on screen. */
interface Part extends Span { line: Span }

const moved = StateEffect.define<null>()

/** `ranges` without what lies in a long line but outside its part; both in order. */
export function colouredRanges(ranges: readonly Span[], lines: readonly Span[], parts: readonly Span[]): Span[] {
  const result: Span[] = []
  for (const range of ranges) {
    let at = range.from
    for (const line of lines) {
      if (line.to <= at || line.from >= range.to) continue
      if (line.from > at) result.push({ from: at, to: line.from })
      for (const part of parts) {
        const from = Math.max(at, line.from, part.from), to = Math.min(range.to, line.to, part.to)
        if (from < to) result.push({ from, to })
      }
      at = Math.min(range.to, line.to)
    }
    if (at < range.to) result.push({ from: at, to: range.to })
  }
  return result
}

const longLines = (view: EditorView): Span[] => view.viewportLineBlocks.filter(block => block.length > long)

/** The parts of the long lines that are on screen. Of one just above or below, the end that comes into view first. */
function onScreen(view: EditorView): Part[] {
  const box = view.scrollDOM.getBoundingClientRect(), half = view.defaultLineHeight / 2
  return view.viewportLineBlocks.filter(block => block.length > long).map(({ from, to, top, bottom }) => {
    const line = { from, to }, first = view.documentTop + top, last = view.documentTop + bottom
    if (last <= box.top) return { line, from: to, to }
    if (first >= box.bottom) return { line, from, to: from }
    const at = (x: number, y: number) => Math.max(from, Math.min(to, view.posAtCoords({ x, y }, false)))
    return { line, from: at(box.left, Math.max(first, box.top) + half), to: at(box.right, Math.min(last, box.bottom) - half) }
  })
}

const painter = (style: HighlightStyle) => ViewPlugin.fromClass(class {
  tree: Tree
  decorations: DecorationSet = Decoration.none
  /** How far the text has been coloured. */
  done = 0
  parts: Span[] = []
  marks = new Map<string, Decoration>()
  gone = false
  request: { key: unknown; read: (view: EditorView) => Part[]; write: (seen: Part[]) => void }

  constructor(readonly view: EditorView) {
    this.request = { key: this, read: onScreen, write: seen => this.follow(seen) }
    this.tree = syntaxTree(view.state)
    this.paint()
    view.scrollDOM.addEventListener('scroll', this.look, { passive: true })
    this.look()
  }

  look = () => { if (longLines(this.view).length) this.view.requestMeasure(this.request) }

  update(update: ViewUpdate) {
    const { state, changes } = update, tree = syntaxTree(state)
    if (update.docChanged) this.parts = this.parts.map(part => ({ from: changes.mapPos(part.from, -1), to: changes.mapPos(part.to, 1) }))
    const done = changes.mapPos(this.done, 1), more = update.transactions.some(transaction => transaction.effects.some(effect => effect.is(moved)))
    // While the text on screen is being read again after a change, the colours it had are better than none.
    if (!more && tree.length < Math.min(done, this.ranges().at(-1)?.to ?? 0) && tree.type === this.tree.type) { this.decorations = this.decorations.map(changes); this.done = done }
    else if (more || tree !== this.tree || update.viewportChanged) { this.tree = tree; this.paint() }
    if (update.docChanged || update.viewportChanged || update.geometryChanged) this.look()
  }

  /** Colours more of the long lines once what's on screen comes near the end of what is coloured. */
  follow(seen: Part[]) {
    const covered = seen.every(({ line, from, to }) => this.parts.some(part => part.from <= Math.max(line.from, from - spare) && part.to >= Math.min(line.to, to + spare)))
    if (covered) return
    this.parts = seen.map(({ line, from, to }) => ({ from: Math.max(line.from, from - around), to: Math.min(line.to, to + around) }))
    // An editor can't be changed while it measures; this still comes before the frame is drawn.
    queueMicrotask(() => {
      if (this.gone) return
      // The code up to here may not have been read yet: a little of it is, so it doesn't show without colours first.
      forceParsing(this.view, Math.max(0, ...this.parts.map(part => part.to)), 60)
      this.view.dispatch({ effects: moved.of(null) })
    })
  }

  ranges() { return colouredRanges(this.view.visibleRanges, longLines(this.view), this.parts) }

  paint() {
    this.done = Math.min(this.tree.length, this.view.viewport.to)
    const builder = new RangeSetBuilder<Decoration>()
    if (this.tree.length) for (const range of this.ranges()) {
      highlightTree(this.tree, style, (from, to, name) => {
        let mark = this.marks.get(name)
        if (!mark) this.marks.set(name, mark = Decoration.mark({ class: name }))
        builder.add(from, to, mark)
      }, range.from, range.to)
    }
    this.decorations = builder.finish()
  }

  destroy() { this.gone = true; this.view.scrollDOM.removeEventListener('scroll', this.look) }
}, { decorations: plugin => plugin.decorations })

/** Like CodeMirror's `syntaxHighlighting`, for one style, with very long lines coloured in part. */
export function highlighting(style: HighlightStyle): Extension {
  // The first part of theirs draws the colours; the others let the language server's texts and diffs use the style.
  const [, ...rest] = syntaxHighlighting(style) as Extension[]
  return [Prec.high(painter(style)), rest]
}
