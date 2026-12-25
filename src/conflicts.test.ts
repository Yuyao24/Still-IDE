import { describe, expect, it } from 'vitest'
import {
  addTheirs, applyEdit, applyExternal, ConflictError, discardedBy, draftOver, FlushError, hasConflict, isDirty, isEdited, keptVersions,
  markGone, markSaved, onDisk, resolveConflict, restoreDraft, type ConflictTab,
} from './conflicts'

const nb = (contents: string, saved = contents, theirs?: ConflictTab['theirs']): ConflictTab => ({ id: 'a.ipynb', path: 'a.ipynb', contents, saved, theirs })
const py = (contents: string, saved = contents): ConflictTab => ({ id: 'a.py', path: 'a.py', contents, saved })
const v = (id: string, text: string, source: 'disk' | 'agent' | 'pane' | 'restored' = 'disk') => ({ id, text, at: 1, source })

describe('isDirty', () => {
  it('counts text that differs from disk, or versions waiting', () => {
    expect(isDirty(nb('a'))).toBe(false)
    expect(isDirty(nb('b', 'a'))).toBe(true)
    expect(isDirty(nb('a', 'a', [v('1', 'x')]))).toBe(true)
    expect(isDirty(nb('a', 'a', []))).toBe(false)
  })
  it('ignores diff tabs unless versions wait', () => {
    expect(isDirty({ ...py('b', 'a'), diff: {} })).toBe(false)
  })
})

describe('addTheirs', () => {
  it('skips the tab’s own text and keeps one copy of each text, newest last', () => {
    const tab = nb('mine', 'disk', [v('1', 'x'), v('2', 'y')])
    expect(addTheirs(tab, 'mine', 'disk', 5, '3')).toEqual(tab.theirs)
    expect(addTheirs(tab, 'x', 'agent', 5, '3').map(item => [item.id, item.text, item.source])).toEqual([['2', 'y', 'disk'], ['3', 'x', 'agent']])
  })
})

describe('applyEdit (compare and set)', () => {
  it('applies when the pane saw the current text', () => {
    expect(applyEdit(nb('a'), 'b', 'a').contents).toBe('b')
  })
  it('is a no-op for unchanged text', () => {
    const tab = nb('a')
    expect(applyEdit(tab, 'a', 'zzz')).toBe(tab)
  })
  it('keeps the newer text and adds a stale pane’s edit as a version', () => {
    const next = applyEdit(nb('newer', 'disk'), 'stale edit', 'older', 7, 'p1')
    expect(next.contents).toBe('newer')
    expect(next.theirs).toEqual([{ id: 'p1', text: 'stale edit', at: 7, source: 'pane' }])
    expect(isDirty(next)).toBe(true)
  })
  it('applies as before for other files and when no base is given', () => {
    expect(applyEdit(py('newer'), 'stale', 'older').contents).toBe('stale')
    expect(applyEdit(nb('newer'), 'b', undefined).contents).toBe('b')
  })
})

describe('applyExternal', () => {
  it('(b) disk equal to saved changes nothing', () => {
    const tab = nb('mine', 'disk')
    expect(applyExternal(tab, 'disk', 'disk')).toEqual({ tab, outcome: 'same' })
  })
  it('(c) disk equal to the tab’s text marks it saved and keeps versions', () => {
    const { tab, outcome } = applyExternal(nb('mine', 'old', [v('1', 'x')]), 'mine', 'disk')
    expect(outcome).toBe('saved')
    expect(tab.saved).toBe('mine')
    expect(tab.theirs).toHaveLength(1)
  })
  it('(d) a clean tab takes the new text', () => {
    const { tab, outcome } = applyExternal(nb('old'), 'new', 'disk')
    expect(outcome).toBe('replaced')
    expect([tab.contents, tab.saved]).toEqual(['new', 'new'])
  })
  it('(e) a notebook with unsaved work keeps it; the disk becomes a version and the new saved text', () => {
    const { tab, outcome } = applyExternal(nb('mine', 'old'), 'theirs', 'agent', false, 3, 'd1')
    expect(outcome).toBe('conflict')
    expect(tab.contents).toBe('mine')
    expect(tab.saved).toBe('theirs')
    expect(tab.theirs).toEqual([{ id: 'd1', text: 'theirs', at: 3, source: 'agent' }])
  })
  it('(e) repeated changes add one version each, deduplicated', () => {
    let tab = nb('mine', 'old')
    tab = applyExternal(tab, 'one', 'disk', false, 1, '1').tab
    tab = applyExternal(tab, 'two', 'disk', false, 2, '2').tab
    tab = applyExternal(tab, 'one', 'disk', false, 3, '3').tab
    expect(tab.theirs?.map(item => item.text)).toEqual(['two', 'one'])
  })
  it('(a) a failed flush is treated as unsaved work: never replaced', () => {
    const { tab, outcome } = applyExternal(nb('looks clean'), 'new', 'disk', true)
    expect(outcome).toBe('conflict')
    expect(tab.contents).toBe('looks clean')
    expect(applyExternal(py('looks clean'), 'new', 'disk', true).outcome).toBe('conflict')
  })
  it('a tab with only versions waiting is not clean, so it is not replaced', () => {
    const { tab } = applyExternal(nb('a', 'a', [v('1', 'x')]), 'b', 'disk', false, 1, '2')
    expect(tab.contents).toBe('a')
    expect(tab.theirs?.map(item => item.text)).toEqual(['x', 'b'])
  })
  it('another file with unsaved work keeps it, beside the one version on disk now', () => {
    let { tab, outcome } = applyExternal(py('mine', 'old'), 'one', 'disk', false, 1, '1', 500)
    expect(outcome).toBe('conflict')
    expect(tab).toMatchObject({ contents: 'mine', saved: 'one', theirs: [{ id: '1', text: 'one', at: 1, source: 'disk', modified: 500 }] })
    ;({ tab, outcome } = applyExternal(tab, 'two', 'disk', false, 2, '2'))
    expect(outcome).toBe('conflict')
    expect(tab.theirs).toEqual([{ id: '2', text: 'two', at: 2, source: 'disk' }])
    expect(isDirty(tab)).toBe(true)
  })
  it('another file has nothing left to choose once the disk holds its text', () => {
    const { tab } = applyExternal(applyExternal(py('mine', 'old'), 'theirs', 'disk').tab, 'mine', 'disk')
    expect(tab).toMatchObject({ contents: 'mine', saved: 'mine', theirs: undefined })
    expect(isDirty(tab)).toBe(false)
  })
  it('no outcome clears versions waiting', () => {
    const waiting = [v('1', 'x')]
    for (const disk of ['old', 'mine', 'new']) expect(applyExternal(nb('mine', 'old', waiting), disk, 'disk').tab.theirs?.[0]).toEqual(waiting[0])
  })
})

describe('markSaved', () => {
  it('marks only if nothing changed the saved text meanwhile', () => {
    expect(markSaved(nb('b', 'a'), 'a', 'b').saved).toBe('b')
    const changed = nb('b', 'outside')
    expect(markSaved(changed, 'a', 'b')).toBe(changed)
  })
})

describe('restoreDraft', () => {
  const fresh = { ...nb('draft', 'disk'), theirs: [v('k', 'kept', 'agent')] }
  it('restores into a tab untouched since it opened', () => {
    expect(restoreDraft(nb('disk'), fresh)).toBe(fresh)
    expect(restoreDraft(undefined, fresh)).toBe(fresh)
  })
  it('keeps edits made meanwhile and adds the draft and its versions', () => {
    const next = restoreDraft(nb('typed', 'disk'), fresh, false, 9, 'r')
    expect(next.contents).toBe('typed')
    expect(next.theirs?.map(item => [item.text, item.source])).toEqual([['draft', 'restored'], ['kept', 'agent']])
  })
  it('treats a tab whose pane couldn’t flush as changed', () => {
    expect(restoreDraft(nb('disk'), fresh, true).contents).toBe('disk')
  })
  it('replaces other files as before', () => {
    const other = { ...py('typed', 'disk') }
    const draft = { ...py('draft', 'disk') }
    expect(restoreDraft(other, draft)).toBe(draft)
  })
})

describe('resolveConflict', () => {
  const tab = nb('mine', 'disk', [v('1', 'one'), v('2', 'two')])
  const snapshot = { contents: 'mine', theirs: ['1', '2'] }
  it('keeps mine or a chosen version, never changing saved', () => {
    expect(resolveConflict(tab, null, snapshot)).toMatchObject({ contents: 'mine', saved: 'disk', theirs: undefined })
    expect(resolveConflict(tab, '2', snapshot)).toMatchObject({ contents: 'two', saved: 'disk', theirs: undefined })
  })
  it('refuses if the tab changed since the choice was shown', () => {
    expect(resolveConflict({ ...tab, contents: 'more' }, null, snapshot)).toBeNull()
    expect(resolveConflict({ ...tab, theirs: [...tab.theirs!, v('3', 'three')] }, null, snapshot)).toBeNull()
    expect(resolveConflict(tab, 'gone', snapshot)).toBeNull()
  })
  it('lists what a choice throws away', () => {
    expect(discardedBy(tab, null)).toEqual(['one', 'two'])
    expect(discardedBy(tab, '1')).toEqual(['mine', 'two'])
  })
  it('a resolved tab has no conflict', () => {
    expect(hasConflict(resolveConflict(tab, '1', snapshot)!)).toBe(false)
  })
})

describe('keptVersions', () => {
  it('accepts well-formed versions and drops the rest', () => {
    expect(keptVersions(undefined)).toBeUndefined()
    expect(keptVersions('x')).toBeUndefined()
    expect(keptVersions([null, { id: 1 }, { id: 'a', text: 't', at: 1, source: 'evil' }])).toBeUndefined()
    expect(keptVersions([v('a', 't'), { id: 'b' }])).toEqual([v('a', 't')])
  })
})

describe('errors', () => {
  it('say what happened by file name', () => {
    expect(new ConflictError('nb/a.ipynb').message).toContain('a.ipynb has other versions waiting')
    expect(new FlushError([{ path: 'x/b.ipynb', error: 'boom' }]).message).toContain('b.ipynb')
  })
})

describe('files other than notebooks', () => {
  const waiting = () => applyExternal(py('mine', 'old'), 'theirs', 'disk', false, 1, 'd').tab
  it('keep the choice while typing goes on, until the text is the one on disk', () => {
    expect(onDisk(applyEdit(waiting(), 'mine too', 'mine'))?.text).toBe('theirs')
    const same = applyEdit(waiting(), 'theirs', 'mine')
    expect([hasConflict(same), isDirty(same)]).toEqual([false, false])
  })
  it('keeping mine leaves it unsaved over the new disk text; using the disk leaves nothing unsaved', () => {
    const snapshot = { contents: 'mine', theirs: ['d'] }
    const mine = resolveConflict(waiting(), null, snapshot)!
    expect([mine.contents, mine.saved, isDirty(mine)]).toEqual(['mine', 'theirs', true])
    const disk = resolveConflict(waiting(), 'd', snapshot)!
    expect([disk.contents, isDirty(disk)]).toEqual(['theirs', false])
  })
  it('say what to do when a save is refused', () => {
    expect(new ConflictError('src/a.py').message).toBe('a.py changed outside Still. Choose which version to keep before saving.')
  })
})

describe('deleted files', () => {
  it('keep their text; there is no other version to choose', () => {
    const tab = markGone(applyExternal(py('mine', 'old'), 'theirs', 'disk').tab)
    expect(tab).toMatchObject({ contents: 'mine', gone: true, theirs: undefined })
    // Its text is only in the tab now, so closing it has to ask.
    expect([isDirty(markGone(py('same'))), isEdited(markGone(py('same')))]).toEqual([true, false])
    expect(markGone(nb('mine', 'disk', [v('1', 'x')])).theirs).toHaveLength(1)
  })
  it('are ordinary again when the file is back', () => {
    expect(applyExternal(markGone(py('a')), 'a', 'disk').tab.gone).toBeUndefined()
    expect(applyExternal(markGone(py('a')), 'b', 'disk')).toMatchObject({ outcome: 'replaced', tab: { contents: 'b', gone: undefined } })
    expect(applyExternal(markGone(py('mine', 'old')), 'b', 'disk')).toMatchObject({ outcome: 'conflict', tab: { contents: 'mine', gone: undefined } })
  })
})

describe('draftOver', () => {
  it('brings a draft back as unsaved text', () => {
    expect(draftOver(py('disk'), 'draft', false, undefined)).toEqual({ ...py('disk'), contents: 'draft' })
  })
  it('offers the choice when the disk changed meanwhile, or it was still waiting', () => {
    expect(draftOver(py('disk'), 'draft', true, undefined, 1, 'd').theirs).toEqual([v('d', 'disk')])
    expect(draftOver(py('disk'), 'draft', false, [v('k', 'older')], 1, 'd').theirs).toEqual([v('d', 'disk')])
    expect(draftOver(nb('disk'), 'draft', true, [v('k', 'older')], 1, 'd').theirs?.map(item => item.text)).toEqual(['older', 'disk'])
  })
  it('keeps the versions a deleted notebook was waiting with', () => {
    const kept = [v('k', 'older')]
    expect(draftOver({ ...nb(''), gone: true }, 'draft', false, kept)).toMatchObject({ contents: 'draft', gone: true, theirs: kept })
  })
  it('has no other version for a deleted file', () => {
    expect(draftOver(markGone(py('')), 'draft', true, undefined)).toMatchObject({ contents: 'draft', gone: true })
  })
})
