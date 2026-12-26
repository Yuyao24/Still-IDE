import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { undo } from '@codemirror/commands'
import { EditorView } from '@codemirror/view'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Notebook } from './Notebook'

// The kernel isn't used here (desktop is false in tests); the modules are stubbed so nothing reaches Tauri.
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve()), isTauri: () => false }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(() => Promise.resolve(() => {})) }))

const book = (...sources: string[]) => JSON.stringify({
  cells: sources.map((source, index) => ({ cell_type: 'code', execution_count: null, id: 'c' + index, metadata: {}, outputs: [], source: [source] })),
  metadata: {}, nbformat: 4, nbformat_minor: 5,
}, null, 1) + '\n'

/** The text each cell's editor shows. */
const cells = () => [...document.querySelectorAll('.nb-editor .cm-editor')].map(element => EditorView.findFromDOM(element as HTMLElement)!.state.doc.toString())
/** Types into a cell the way a person would: a user transaction through CodeMirror. */
function type(index: number, text: string) {
  const view = EditorView.findFromDOM(document.querySelectorAll('.nb-editor .cm-editor')[index] as HTMLElement)!
  act(() => { view.dispatch({ changes: { from: view.state.doc.length, insert: text }, userEvent: 'input.type' }) })
}
const sourceOf = (text: string, index = 0) => (JSON.parse(text).cells[index].source as string[]).join('')

function setup(text = book('a = 1')) {
  const onChange = vi.fn<(text: string, base: string) => void>()
  const flushes = new Map<string, () => void>()
  const unregister = vi.fn()
  const registerFlush = vi.fn((tabId: string, flush: () => void) => { flushes.set(tabId, flush); return () => { unregister(); flushes.delete(tabId) } })
  const props = { path: 'n.ipynb', rootPath: '/p', canRun: false, onChange, tabId: 'n.ipynb', registerFlush }
  const view = render(<Notebook text={text} {...props} />)
  const rerender = (next: string, extra: object = {}) => view.rerender(<Notebook text={next} {...props} {...extra} />)
  return { onChange, flushes, unregister, registerFlush, rerender, view, props }
}

// jsdom has neither.
vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} })
Element.prototype.scrollIntoView = () => {}

beforeEach(() => { vi.useFakeTimers() })
afterEach(() => { cleanup(); vi.useRealTimers() })

describe('Notebook edits carry the text they were made on', () => {
  it('N1 sends an edit after the pause, with the starting text as its base', () => {
    const start = book('a = 1')
    const { onChange } = setup(start)
    type(0, '0')
    expect(onChange).not.toHaveBeenCalled()
    act(() => { vi.advanceTimersByTime(300) })
    expect(onChange).toHaveBeenCalledTimes(1)
    const [text, base] = onChange.mock.calls[0]
    expect(sourceOf(text)).toBe('a = 10')
    expect(base).toBe(start)
  })

  it('N2 each later edit names the text the view sent last', () => {
    const { onChange } = setup()
    type(0, '0'); act(() => { vi.advanceTimersByTime(300) })
    type(0, '0'); act(() => { vi.advanceTimersByTime(300) })
    expect(onChange.mock.calls[1][1]).toBe(onChange.mock.calls[0][0])
  })

  it('N3 its own text coming back changes nothing', () => {
    const { onChange, rerender } = setup()
    type(0, '0'); act(() => { vi.advanceTimersByTime(300) })
    rerender(onChange.mock.calls[0][0])
    act(() => { vi.advanceTimersByTime(1000) })
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(cells()).toEqual(['a = 10'])
  })
})

describe('Notebook follows text changed elsewhere', () => {
  it('N4 shows the new text and reports nothing back (the cell sync is not an edit)', () => {
    const { onChange, rerender } = setup()
    rerender(book('b = 2'))
    act(() => { vi.advanceTimersByTime(1000) })
    expect(cells()).toEqual(['b = 2'])
    expect(onChange).not.toHaveBeenCalled()
  })

  it('N5 a waiting edit goes first, against the text it was made on, then the view takes the new text', () => {
    const start = book('a = 1')
    const { onChange, rerender } = setup(start)
    type(0, '0')
    rerender(book('b = 2'))
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(sourceOf(onChange.mock.calls[0][0])).toBe('a = 10')
    expect(onChange.mock.calls[0][1]).toBe(start)
    expect(cells()).toEqual(['b = 2'])
    act(() => { vi.advanceTimersByTime(1000) })
    expect(onChange).toHaveBeenCalledTimes(1)
  })

  it('N6 a following edit is based on the new text', () => {
    const { onChange, rerender } = setup()
    const next = book('b = 2')
    rerender(next)
    type(0, '0'); act(() => { vi.advanceTimersByTime(300) })
    expect(onChange.mock.calls[0][1]).toBe(next)
  })

  it('N7 the sync is kept out of the cell’s undo history', () => {
    const { rerender } = setup()
    rerender(book('a = 1\nb = 2'))
    const view = EditorView.findFromDOM(document.querySelector('.nb-editor .cm-editor') as HTMLElement)!
    expect(view.state.doc.toString()).toBe('a = 1\nb = 2')
    act(() => { undo(view) })
    expect(view.state.doc.toString()).toBe('a = 1\nb = 2')
  })
})

describe('Notebook hands over waiting edits when asked', () => {
  it('N8 registers for its tab and hands over a waiting edit at once', () => {
    const { onChange, flushes, registerFlush } = setup()
    expect(registerFlush).toHaveBeenCalledWith('n.ipynb', expect.any(Function))
    type(0, '0')
    act(() => { flushes.get('n.ipynb')!() })
    expect(onChange).toHaveBeenCalledTimes(1)
    act(() => { vi.advanceTimersByTime(1000) })
    expect(onChange).toHaveBeenCalledTimes(1)
  })

  it('N9 with nothing waiting, a flush sends nothing', () => {
    const { onChange, flushes } = setup()
    act(() => { flushes.get('n.ipynb')!() })
    expect(onChange).not.toHaveBeenCalled()
  })

  it('N10 unmounting hands over the waiting edit, then unregisters', () => {
    const { onChange, unregister, view } = setup()
    type(0, '0')
    view.unmount()
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(unregister).toHaveBeenCalledTimes(1)
  })

  it('N11 Ctrl+S hands over the waiting edit before the save', () => {
    const { onChange } = setup()
    type(0, '0')
    fireEvent.keyDown(window, { key: 's', ctrlKey: true })
    expect(onChange).toHaveBeenCalledTimes(1)
  })
})

describe('Notebook offers the versions waiting', () => {
  const theirs = [{ id: 'd1', text: book('x'), at: 0, source: 'disk' as const }, { id: 'a1', text: book('y'), at: 0, source: 'agent' as const }]

  it('N12 shows no banner without versions', () => {
    setup()
    expect(screen.queryByRole('alert')).toBeNull()
  })

  it('N13 offers mine and each version, handing over waiting edits first', () => {
    const onResolve = vi.fn()
    const { onChange, rerender } = setup()
    rerender(book('a = 1'), { theirs, onResolve })
    expect(screen.getByRole('alert').textContent).toContain('changed somewhere else')
    type(0, '0')
    fireEvent.click(screen.getByText('Keep mine'))
    expect(onChange).toHaveBeenCalledTimes(1)
    expect(onResolve).toHaveBeenLastCalledWith(null)
    fireEvent.click(screen.getByText('Use version on disk'))
    expect(onResolve).toHaveBeenLastCalledWith('d1')
    fireEvent.click(screen.getByText('Use assistant’s version'))
    expect(onResolve).toHaveBeenLastCalledWith('a1')
  })

  it('N14 the choices are disabled while a choice is being made', () => {
    const { rerender } = setup()
    rerender(book('a = 1'), { theirs, onResolve: undefined })
    expect((screen.getByText('Keep mine') as HTMLButtonElement).disabled).toBe(true)
  })

  it('N15 a notebook that can’t be read still shows the versions', () => {
    const { rerender } = setup()
    rerender('{ not json', { theirs, onResolve: vi.fn() })
    expect(screen.getByRole('alert')).toBeTruthy()
    expect(screen.getByText(/could not be read/)).toBeTruthy()
  })
})

describe('A deleted cell can be brought back (F-033)', () => {
  const remove = (index: number) => { act(() => { fireEvent.click(screen.getAllByLabelText('Delete cell')[index]) }) }
  const pressUndo = (target: Element = document.activeElement!) => { act(() => { fireEvent.keyDown(target, { key: 'z', ctrlKey: true }) }) }
  const editor = (index: number) => document.querySelectorAll('.nb-editor .cm-content')[index]

  it('D1 Ctrl+Z right after deleting brings it back in its place, outputs included, and tells the tab', () => {
    const start = JSON.parse(book('a = 1', 'b = 2', 'c = 3'))
    start.cells[1].outputs = [{ output_type: 'stream', name: 'stdout', text: ['kept'] }]
    const { onChange } = setup(JSON.stringify(start))
    remove(1)
    expect(cells()).toEqual(['a = 1', 'c = 3'])
    pressUndo()
    expect(cells()).toEqual(['a = 1', 'b = 2', 'c = 3'])
    expect(screen.getByText('kept')).toBeTruthy()
    act(() => { vi.advanceTimersByTime(300) })
    expect(JSON.parse(onChange.mock.calls.at(-1)![0]).cells.map((cell: { id: string }) => cell.id)).toEqual(['c0', 'c1', 'c2'])
  })

  it('D2 several deleted cells come back one at a time, the last first', () => {
    setup(book('a', 'b', 'c', 'd'))
    remove(0); remove(2); remove(0)
    expect(cells()).toEqual(['c'])
    pressUndo(); expect(cells()).toEqual(['b', 'c'])
    pressUndo(); expect(cells()).toEqual(['b', 'c', 'd'])
    pressUndo(); expect(cells()).toEqual(['a', 'b', 'c', 'd'])
    pressUndo(); expect(cells()).toEqual(['a', 'b', 'c', 'd'])
  })

  it('D3 in a cell edited since, its own edits are undone first', () => {
    setup(book('a', 'b'))
    type(0, '1'); act(() => { vi.advanceTimersByTime(1000) })
    remove(1)
    type(0, '2')
    pressUndo(editor(0)); expect(cells()).toEqual(['a1'])
    pressUndo(editor(0)); expect(cells()).toEqual(['a1', 'b'])
    pressUndo(editor(0)); expect(cells()).toEqual(['a', 'b'])
  })

  it('D4 it can still be brought back after the notebook was closed and shown again', () => {
    const { view, props, onChange } = setup(book('kept', 'gone'))
    remove(1)
    view.unmount()
    const text = onChange.mock.calls.at(-1)![0]
    render(<Notebook text={text} {...props} />)
    expect(cells()).toEqual(['kept'])
    pressUndo(document.querySelector('.nb')!)
    expect(cells()).toEqual(['kept', 'gone'])
  })

  it('D5 a cell that is already back is not added twice', () => {
    const { rerender } = setup(book('a', 'b'))
    remove(1)
    act(() => { vi.advanceTimersByTime(300) })
    rerender(book('a', 'b', 'c'))
    pressUndo(document.querySelector('.nb')!)
    expect(cells()).toEqual(['a', 'b', 'c'])
  })

  it('D6 Ctrl+Shift+Z is left alone', () => {
    setup(book('a', 'b'))
    remove(1)
    act(() => { fireEvent.keyDown(document.activeElement!, { key: 'Z', ctrlKey: true, shiftKey: true }) })
    expect(cells()).toEqual(['a'])
  })
})
