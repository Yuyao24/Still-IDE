// The right-click menu for text that has no menu of its own: output, problems, previews, notebook cells and
// their outputs, and read-only code. The browser's own menu would offer Back, Refresh and Print there.
import { selectAll, toggleComment } from '@codemirror/commands'
import { EditorView } from '@codemirror/view'
import { ClipboardPaste, Copy, Eraser, Scissors, TextSelect } from 'lucide-react'
import { clipboard, mod } from './bridge'
import { grouped } from './menus'
import type { MenuEntry } from './ui'

/** What is selected inside `box`, as text. */
function selectedIn(box: Element) {
  const selection = getSelection()
  return selection && !selection.isCollapsed && selection.rangeCount && selection.getRangeAt(0).intersectsNode(box) ? selection.toString() : ''
}

/** The menu for `target`, or null when it isn't such text. `clear` empties the output. */
export function textMenu(target: Element, at: { x: number; y: number }, fail: (error: unknown) => void, clear?: () => void): { items: MenuEntry[]; onLeave?: () => void } | null {
  const copy = (text: string) => { void clipboard.write(text).catch(fail) }
  const code = target.closest<HTMLElement>('.cm-editor')
  const editor = code && EditorView.findFromDOM(code)
  if (editor) {
    if (!target.closest('.cm-content')) return null
    const { state } = editor
    const writable = !state.readOnly && editor.contentDOM.isContentEditable
    // Right-clicking outside the selection moves the caret there first.
    const position = editor.posAtCoords(at)
    if (position !== null && !state.selection.ranges.some(range => position >= range.from && position <= range.to)) editor.dispatch({ selection: { anchor: position } })
    const range = editor.state.selection.main
    const text = editor.state.sliceDoc(range.from, range.to)
    const back = () => editor.focus()
    return { onLeave: back, items: grouped([
      writable && { label: 'Cut', icon: Scissors, shortcut: mod + '+X', disabled: !text, action: () => { copy(text); editor.dispatch(editor.state.replaceSelection(''), { userEvent: 'delete.cut' }); back() } },
      { label: 'Copy', icon: Copy, shortcut: mod + '+C', disabled: !text, action: () => { copy(text); back() } },
      writable && { label: 'Paste', icon: ClipboardPaste, shortcut: mod + '+V', action: () => { void clipboard.read().then(pasted => { editor.dispatch(editor.state.replaceSelection(pasted), { userEvent: 'input.paste', scrollIntoView: true }); back() }).catch(fail) } },
      { label: 'Select all', icon: TextSelect, shortcut: mod + '+A', action: () => { selectAll(editor); back() } },
    ], [writable && { label: 'Toggle comment', shortcut: mod + '+/', action: () => { toggleComment(editor); back() } }]) }
  }
  const output = target.closest('.nb-outputs')
  const box = output ?? target.closest('.console-scroll, .doc-preview, .nb-markdown, .tex-log')
  if (!box) return null
  const text = selectedIn(box), all = box instanceof HTMLElement ? box.innerText : ''
  return { items: grouped([
    // An output is usually wanted whole.
    output && !text ? { label: 'Copy output', icon: Copy, disabled: !all.trim(), action: () => copy(all.trim()) }
      : { label: 'Copy', icon: Copy, shortcut: mod + '+C', disabled: !text, action: () => copy(text) },
    { label: 'Select all', icon: TextSelect, disabled: !all.trim(), action: () => getSelection()?.selectAllChildren(box) },
  ], [clear && box.matches('[role="log"]') && { label: 'Clear', icon: Eraser, action: clear }]) }
}
