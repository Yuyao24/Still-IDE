// A file that changed or was deleted outside Still while it's open: the bar above the editor, the
// question when saving before choosing, and Save as. Notebooks choose between versions in the notebook.
import { useState, type FormEvent } from 'react'
import { fileName, parentPath } from './bridge'
import type { Theirs } from './conflicts'
import { Modal } from './ui'

/** When a version was saved: the time today, with the date on other days. */
export function savedAt(modified: number, now = Date.now()) {
  const date = new Date(modified)
  const time = date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
  return date.toDateString() === new Date(now).toDateString() ? time : date.toLocaleDateString([], { day: 'numeric', month: 'short' }) + ', ' + time
}

interface Choices { busy: boolean; onMine: () => void; onDisk: () => void }

export function ChangedBar({ path, busy, onMine, onDisk, onCompare }: Choices & { path: string; onCompare: () => void }) {
  return <div className="outside-bar" role="alert">
    <p><b>{fileName(path)} changed outside Still</b> while you had unsaved edits. Nothing is lost: pick which version to keep.</p>
    <div className="outside-buttons">
      <button type="button" className="text-btn primary" onClick={onCompare}>Compare</button>
      <button type="button" className="text-btn" disabled={busy} onClick={onMine}>Keep mine</button>
      <button type="button" className="text-btn" disabled={busy} onClick={onDisk}>Use version on disk</button>
    </div>
  </div>
}

/** `history`: whether the version that isn't kept can go to the file's history. */
export function CompareBar({ path, theirs, history, busy, onMine, onDisk, onBoth }: Choices & { path: string; theirs: Theirs; history: boolean; onBoth: () => void }) {
  return <>
    <div className="outside-bar" role="status">
      <p><b>Comparing two versions of {fileName(path)}.</b> {history ? 'The one you don’t keep goes to the file’s history.' : 'Still can’t keep a copy of the one you don’t choose.'}</p>
      <div className="outside-buttons">
        <button type="button" className="text-btn primary" disabled={busy} onClick={onMine}>Keep mine</button>
        <button type="button" className="text-btn" disabled={busy} onClick={onDisk}>Use version on disk</button>
        <button type="button" className="text-btn" disabled={busy} onClick={onBoth}>Keep both…</button>
      </div>
    </div>
    <div className="outside-columns">
      <span>On disk <em>{theirs.modified === undefined ? 'saved by another program' : 'saved at ' + savedAt(theirs.modified) + ' by another program'}</em></span>
      <span>Yours <em>not saved yet</em></span>
    </div>
  </>
}

export function DeletedBar({ path, onSave, onSaveAs, onClose }: { path: string; onSave: () => void; onSaveAs: () => void; onClose: () => void }) {
  return <div className="outside-bar" role="alert">
    <p><b>{fileName(path)} was deleted outside Still.</b> Your text is still here, but only in this tab.</p>
    <div className="outside-buttons">
      <button type="button" className="text-btn primary" onClick={onSave}>Save it again</button>
      <button type="button" className="text-btn" onClick={onSaveAs}>Save as…</button>
      <button type="button" className="text-btn" onClick={onClose}>Close tab</button>
    </div>
  </div>
}

/** Save was pressed before a version was chosen. */
export function SaveChanged({ path, theirs, history, onClose, onSaveAs, onCompare, onReplace }: {
  path: string; theirs: Theirs; history: boolean; onClose: () => void; onSaveAs: () => void; onCompare: () => void; onReplace: () => void
}) {
  const then = (action: () => void) => () => { onClose(); action() }
  return <Modal title={fileName(path) + ' changed outside Still'} onClose={onClose}>
    <div className="sheet-body">
      <p className="sheet-text">Another program saved this file{theirs.modified === undefined ? '' : ' at ' + savedAt(theirs.modified)}, while you had unsaved edits. Saving now replaces that version. {history ? 'Still keeps a copy of it in the file’s history.' : 'Still can’t keep a copy of it.'}</p>
      <div className="sheet-actions outside-actions">
        <button type="button" className="quiet-link" onClick={onClose} autoFocus>Cancel</button>
        <span className="flex-1" />
        <button type="button" className="text-btn" onClick={then(onSaveAs)}>Save as…</button>
        <button type="button" className="text-btn" onClick={then(onCompare)}>Compare</button>
        <button type="button" className="text-btn primary" onClick={then(onReplace)}>Replace it</button>
      </div>
    </div>
  </Modal>
}

/** A free name beside the file: `src/app.py` becomes `src/app-mine.py`. */
export function mineName(path: string) {
  const name = fileName(path), dot = name.lastIndexOf('.')
  const folder = parentPath(path)
  return (folder ? folder + '/' : '') + (dot > 0 ? name.slice(0, dot) + '-mine' + name.slice(dot) : name + '-mine')
}

/** `replaced`: the tab takes the disk's version afterwards. `onSave` reports what went wrong, so the name can be corrected without typing it again. */
export function SaveAs({ path, project, replaced, onClose, onSave }: { path: string; project: string; replaced: boolean; onClose: () => void; onSave: (path: string) => Promise<string | null> }) {
  const [value, setValue] = useState(() => mineName(path))
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  async function submit(event: FormEvent) {
    event.preventDefault()
    const target = value.trim().replace(/\\/g, '/').replace(/^\/+|\/+$/g, '')
    if (!target || busy) return
    setBusy(true)
    const problem = await onSave(target)
    setBusy(false)
    if (problem === null) onClose(); else setError(problem)
  }
  return <Modal title="Save as" onClose={onClose}>
    <form className="sheet-body form-grid" onSubmit={event => { void submit(event) }}>
      <label>File name and folder<input className="field field-lg" value={value} spellCheck={false} onChange={event => { setValue(event.target.value); setError('') }} /></label>
      <p className="help">In {project}. Folders that don’t exist yet are created.{replaced ? ' ' + fileName(path) + ' then shows the version on disk.' : ''}</p>
      {error && <p className="form-error" role="alert">{error}</p>}
      <div className="sheet-actions">
        <button type="button" className="text-btn" onClick={onClose}>Cancel</button>
        <button type="submit" className="text-btn primary" disabled={busy || !value.trim()}>Save</button>
      </div>
    </form>
  </Modal>
}
