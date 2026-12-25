import { useEffect, useLayoutEffect, useMemo, useRef, useState, type FormEvent } from 'react'
import type { Entry, FileStart } from './bridge'
import { checkPath, fileTypes, nameRange, newFileText, projectPath, startFor, typedPath, typeOf, withEnding, type FileType, type PathCheck } from './newFile'
import { Modal, Segmented } from './ui'

const remembered = 'still.newFile.type'
const windows = /Win/.test(navigator.platform)
const caselessDisk = /Mac|Win/.test(navigator.platform)

interface Props {
  project: string
  /** The folder it starts in, relative to the project ('' for the project itself). */
  folder: string
  list: (folder: string) => Promise<Entry[]>
  remote: boolean
  /** The file's text, when it is already known (an assistant's message): what it starts with isn't asked. */
  text?: string
  onCreate: (path: string, text: string) => Promise<void>
  onClose: () => void
}

export function NewFileWindow({ project, folder, list, remote, text, onCreate, onClose }: Props) {
  const [value, setValue] = useState(() => {
    let last: string | null = null
    try { last = localStorage.getItem(remembered) } catch { /* storage unavailable */ }
    const type = text !== undefined ? fileTypes.find(item => item.name === 'Markdown')! : fileTypes.find(item => item.name === last) ?? fileTypes[0]
    return project + '/' + (folder ? folder + '/' : '') + 'untitled' + type.ending
  })
  // What was picked by hand, for the type it was picked for; otherwise the name decides.
  const [picked, setPicked] = useState<{ type: string; start: FileStart } | null>(null)
  const [check, setCheck] = useState<PathCheck>({ folders: [] })
  const [failed, setFailed] = useState('')
  const [busy, setBusy] = useState(false)
  const input = useRef<HTMLInputElement>(null)
  const type = typeOf(value)
  const start = picked?.type === type.name ? picked.start : startFor(value)
  const target = useMemo(() => projectPath(value, project, windows && !remote), [value, project, remote])
  const path = 'path' in target ? target.path : null

  // Each folder is read once while the window is open.
  const lists = useRef(new Map<string, Promise<Entry[]>>())
  useEffect(() => {
    setFailed('')
    if (path === null) { setCheck({ folders: [] }); return }
    let current = true
    const read = (at: string) => {
      const known = lists.current.get(at)
      if (known) return known
      const next = list(at)
      lists.current.set(at, next)
      next.catch(() => lists.current.delete(at))
      return next
    }
    // If a folder can't be read, creating the file will say why.
    const timer = setTimeout(() => { checkPath(path, project, read, caselessDisk && !remote).then(result => { if (current) setCheck(result) }, () => { if (current) setCheck({ folders: [] }) }) }, remote ? 250 : 0)
    return () => { current = false; clearTimeout(timer) }
  }, [path])

  // At once, not a frame later: what is typed straight after must land in the name.
  const selectName = useRef(false)
  const select = () => { input.current?.focus(); input.current?.setSelectionRange(...nameRange(value)) }
  useEffect(select, [])
  useLayoutEffect(() => { if (selectName.current) { selectName.current = false; select() } })

  function choose(next: FileType, byPointer: boolean) {
    setValue(withEnding(value, next))
    selectName.current = byPointer
  }

  const problem = failed || ('problem' in target ? target.problem : check.problem) || ''
  async function submit(event: FormEvent) {
    event.preventDefault()
    if (path === null || problem || busy) return
    setBusy(true)
    try {
      await onCreate(path, text ?? newFileText(path, start))
      if (text === undefined) try { localStorage.setItem(remembered, type.name) } catch { /* storage unavailable */ }
      onClose()
    } catch (error) {
      setBusy(false)
      setFailed(/exists/i.test(String(error)) ? 'There is already something with this name here. Pick another name.' : String(error).replace(/^Error: /, ''))
      input.current?.focus()
    }
  }

  return <Modal title="New file" onClose={onClose}>
    <form className="sheet-body new-file" onSubmit={event => { void submit(event) }}>
      <span className="new-file-label" id="new-file-type">Type</span>
      <div className="new-file-types" role="radiogroup" aria-labelledby="new-file-type" onKeyDown={event => {
        const step = event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : event.key === 'ArrowLeft' || event.key === 'ArrowUp' ? fileTypes.length - 1 : 0
        if (!step) return
        event.preventDefault()
        const next = (fileTypes.indexOf(type) + step) % fileTypes.length
        choose(fileTypes[next], false)
        event.currentTarget.querySelectorAll('button')[next].focus()
      }}>
        {fileTypes.map(item => <button key={item.name} type="button" role="radio" aria-checked={item === type} tabIndex={item === type ? 0 : -1} className={'template' + (item === type ? ' is-active' : '')} onClick={event => choose(item, event.detail > 0)}>
          <b>{item.name}</b><small>{item.ending || 'any ending'}</small>
        </button>)}
      </div>
      <label className="new-file-label" htmlFor="new-file-path">Name and folder</label>
      <input ref={input} id="new-file-path" data-autofocus="" className={'field new-file-path' + (problem ? ' is-bad' : '')} value={value} spellCheck={false} autoComplete="off" autoCapitalize="off"
        aria-invalid={Boolean(problem)} aria-describedby="new-file-help" onChange={event => setValue(typedPath(event.target.value, value))} />
      <p id="new-file-help" className={'new-file-help' + (problem ? ' is-bad' : '')} role={problem ? 'alert' : undefined}>
        {problem || (check.folders.length ? <>Creates the folder{check.folders.length > 1 && 's'} {check.folders.map((name, index) => <span key={index}>{index > 0 && (index === check.folders.length - 1 ? ' and ' : ', ')}<b>{name}</b></span>)} too.</>
          : <>Type over the name. Add folders with a slash, such as <b>models/planet{type.ending || '.txt'}</b>.</>)}
      </p>
      {type.starts && start && text === undefined && <div className="new-file-start">
        <span className="new-file-label">Start with</span>
        <Segmented label="Start with" value={start} options={type.starts.map(item => ({ value: item.id, label: item.label }))} onChange={id => setPicked({ type: type.name, start: id })} />
      </div>}
      <div className="new-file-actions">
        <button type="button" className="text-btn" onClick={onClose}>Cancel</button>
        <button type="submit" className="text-btn primary" disabled={Boolean(problem) || path === null || busy}>Create file</button>
      </div>
    </form>
  </Modal>
}
