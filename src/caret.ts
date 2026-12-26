// The blinking caret. CodeMirror blinks it with a CSS animation that starts again on every key, and each start
// made the browser draw one frame more before the letter was on screen. Here a timer blinks it, and only once
// the keys have paused, so typing never waits for it.
import { type Extension } from '@codemirror/state'
import { EditorView, ViewPlugin, type ViewUpdate, drawSelection } from '@codemirror/view'

/** How long the caret is shown, and then hidden, in milliseconds. */
const beat = 550

const blinking = ViewPlugin.fromClass(class {
  timer: ReturnType<typeof setTimeout> | undefined
  hidden = false
  constructor(readonly view: EditorView) { this.start() }
  update(update: ViewUpdate) { if (update.docChanged || update.selectionSet || update.focusChanged) this.start() }
  /** Shows the caret, and blinks it from now on while the keyboard is in the editor. */
  start() {
    clearTimeout(this.timer)
    if (this.hidden) this.show(true)
    if (this.view.hasFocus) this.timer = setTimeout(this.turn, beat)
  }
  turn = () => {
    this.show(this.hidden)
    if (this.hidden || this.view.hasFocus) this.timer = setTimeout(this.turn, beat)
  }
  show(shown: boolean) {
    this.hidden = !shown
    // (The Vim keys draw their caret in a second layer.)
    for (const layer of this.view.scrollDOM.querySelectorAll<HTMLElement>(':scope > .cm-cursorLayer')) layer.style.opacity = shown ? '' : '0'
  }
  destroy() { clearTimeout(this.timer); if (this.hidden) this.show(true) }
})

/** Still's own caret and selection, drawn by CodeMirror, with the caret blinking or always shown. */
export const caret = (blink: boolean): Extension => [
  drawSelection({ cursorBlinkRate: 0 }),
  EditorView.theme({ '.cm-cursorLayer': { animation: 'none !important' } }),
  blink ? blinking : [],
]
