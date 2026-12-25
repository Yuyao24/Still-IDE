// Files deleted from the project that still have saved versions: find one, look at a version, put it back.
// What counts as deleted, and putting a file back, is Rust's (src-tauri/src/history.rs).
import { Search } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { type DeletedFile, history } from './bridge'
import Editor, { type EditorOptions } from './Editor'
import { ago, savedAt, savedOn } from './savedTimes'
import { Icon, Modal } from './ui'
import type { DialogState } from './Workbench'
import type { Notify } from './notices'

const nameOf = (path: string) => path.slice(path.lastIndexOf('/') + 1)
const folderOf = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf('/')))

interface Shown { path: string; id: string; text: string }

export function DeletedFiles({ rootPath, project, options, notify, ask, tab, onRestored }: {
  rootPath: string
  project: string
  options: EditorOptions
  notify: Notify
  ask: (dialog: DialogState) => void
  /** Whether a file's open tab has unsaved changes, or ever held secrets. */
  tab: (path: string) => { unsaved: boolean; sensitive: boolean }
  onRestored: (path: string, from: string) => void
}) {
  const [files, setFiles] = useState<DeletedFile[] | null>(null)
  const [failed, setFailed] = useState(false)
  const [query, setQuery] = useState('')
  const [open, setOpen] = useState<string | null>(null)
  const [shown, setShown] = useState<Shown | null>(null)
  const [taken, setTaken] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const wanted = useRef('')
  const search = useRef<HTMLInputElement>(null)
  useEffect(() => { search.current?.focus() }, [files])

  function show(path: string, id: string) {
    const key = wanted.current = path + '\n' + id
    history.read(rootPath, path, id).then(text => { if (wanted.current === key) setShown({ path, id, text }) }).catch(notify.fail)
  }
  function choose(file: DeletedFile) {
    setOpen(file.path)
    show(file.path, file.versions[0].id)
  }
  useEffect(() => {
    let current = true
    history.deleted(rootPath).then(list => {
      if (!current) return
      setFiles(list)
      if (list.length) choose(list[0])
    }).catch(error => { if (current) { setFailed(true); notify.fail(error) } })
    return () => { current = false; wanted.current = '' }
  }, [rootPath])

  async function restore(to: string, replace = false) {
    if (!shown || busy) return
    const { unsaved, sensitive } = tab(to)
    if (replace && unsaved) { notify(nameOf(to) + ' has unsaved changes. Save or close it first.'); return }
    setBusy(true)
    try {
      if (await history.restore(rootPath, shown.path, shown.id, to, replace, sensitive)) onRestored(to, shown.path)
      else setTaken(to)
    } catch (error) { notify.fail(error) } finally { setBusy(false) }
  }
  function restoreAs() {
    setTaken(null)
    // Once the question is gone: closing, it hands the focus back, which would take it from this box.
    setTimeout(() => ask({ title: 'Restore as', description: 'Enter a path relative to the workspace.', input: taken!, label: 'Restore', action: path => { void restore(path.replace(/\\/g, '/')) } }))
  }

  if (failed) return <p className="full-empty">The deleted files couldn’t be read. Close this screen and open it again.</p>
  if (!files) return null
  if (!files.length) return <><div className="full-side island side history-side" /><div className="full-main"><p className="full-empty">No deleted files. When you delete a file you saved in Still, its versions stay here for a week.</p></div></>

  const found = files.filter(file => file.path.toLowerCase().includes(query.trim().toLowerCase()))
  const versions = files.find(file => file.path === shown?.path)?.versions ?? []
  const index = versions.findIndex(version => version.id === shown?.id)
  return <>
    <div className="full-side island side history-side deleted-side">
      <label className="deleted-search"><Icon glyph={Search} /><input ref={search} placeholder="Find a deleted file" aria-label="Find a deleted file" spellCheck={false} value={query} onChange={event => setQuery(event.target.value)} /></label>
      <div className="history-list">
        {found.map(file => <div key={file.path}>
          <button type="button" className="history-row" aria-expanded={open === file.path} title={file.path} onClick={() => { if (open === file.path) setOpen(null); else choose(file) }}>
            <b>{nameOf(file.path)}</b><span>{folderOf(file.path) || project} · {file.deleted ? 'deleted ' + ago(file.deleted) : 'last saved ' + ago(file.versions[0].time)}</span>
          </button>
          {open === file.path && <div className="deleted-versions">{file.versions.map((version, i) => {
            const size = (version.size / 1024).toFixed(1) + ' KB', active = shown?.path === file.path && shown.id === version.id
            return <button key={version.id} type="button" className={active ? 'is-active' : ''} aria-current={active || undefined} onClick={() => show(file.path, version.id)}>
              {i ? savedAt(version.time) : 'Last version'}<small>{i ? size : savedAt(version.time) + ' · ' + size}</small>
            </button>
          })}</div>}
        </div>)}
        {!found.length && <p className="deleted-none">No deleted file matches.</p>}
      </div>
      <p className="deleted-keep">Still keeps saved versions for a week.</p>
    </div>
    <div className="full-main">
      {shown && index >= 0 && <>
        <header className="full-main-head"><b>{shown.path}</b><span className="muted">{index ? 'Saved' : 'Last version, saved'} {savedOn(versions[index].time)}</span>
          <button type="button" className="text-btn primary" disabled={busy} onClick={() => { void restore(shown.path) }}>Restore this version</button></header>
        <div className="full-editor"><Editor key={shown.path + shown.id} path={shown.path} text={shown.text} readOnly options={{ ...options, changes: false, errors: false }} diagnostics={[]} onEdit={() => {}} onCursor={() => {}} handle={() => {}} /></div>
      </>}
    </div>
    {taken !== null && <Modal wide title={nameOf(taken) + ' is already in ' + (folderOf(taken) || project)} onClose={() => setTaken(null)}>
      <div className="sheet-body">
        <p className="trust-text">A newer file has the same name. Replacing it keeps its current text in the file’s history.</p>
        <div className="trust-actions">
          <button type="button" className="text-btn" onClick={() => setTaken(null)}>Cancel</button><div className="flex-1" />
          <button type="button" className="text-btn" onClick={restoreAs}>Restore as…</button>
          <button type="button" className="text-btn primary" onClick={() => { setTaken(null); void restore(taken, true) }}>Replace it</button>
        </div>
      </div>
    </Modal>}
  </>
}
