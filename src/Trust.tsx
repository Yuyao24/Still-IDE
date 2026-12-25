// "Do you trust this folder?": projects can hold programs, and Still runs those only in folders the
// person trusts. Rust enforces it (src-tauri/src/trust.rs); this asks, and shows where it's off.
import { type RefObject, useEffect, useRef, useState } from 'react'
import { type TrustCheck, type TrustedFolder, type Workspace, desktop, hostName, nameHost, pickFolder, ssh, trust } from './bridge'
import { Modal } from './ui'
import type { Notify } from './notices'

export interface TrustAnswer { trusted: boolean; parent: boolean }

/** Asked once for each new folder, before it opens. */
export function TrustQuestion({ workspace, check, onAnswer, onClose }: { workspace: Workspace; check: TrustCheck; onAnswer: (answer: TrustAnswer) => void; onClose: () => void }) {
  const [parent, setParent] = useState(false)
  return <Modal wide title="Do you trust this folder?" onClose={onClose}>
    <div className="sheet-body">
      <code className="trust-path" title={workspace.root}>{(workspace.hostName ? workspace.hostName + ' · ' : '') + workspace.root}</code>
      <p className="trust-text">Projects can start programs as soon as they open. Trust this folder only if you know where it came from.</p>
      {check.found.length > 0 && <>
        <p className="trust-label">Found in this folder</p>
        <ul className="trust-list">{check.found.map(item => <li key={item.name + item.what}><div><b>{item.name}</b><small>{item.when}</small></div><code title={item.what}>{item.what}</code></li>)}</ul>
      </>}
      {check.parent && <label className="trust-check"><input type="checkbox" checked={parent} onChange={event => setParent(event.target.checked)} /><span>Also trust every folder in <code>{check.parent}</code></span></label>}
      <div className="trust-actions">
        <button type="button" className="quiet-link" onClick={onClose}>Cancel</button><div className="flex-1" />
        <button type="button" className="text-btn" onClick={() => onAnswer({ trusted: false, parent: false })}>Open restricted</button>
        <button type="button" className="text-btn primary" onClick={() => onAnswer({ trusted: true, parent })}>Trust and open</button>
      </div>
    </div>
  </Modal>
}

/** What the person asked for in a restricted folder: "run app.py", and the button's "Trust and run". */
export interface TrustRequest { what: string; button: string }

export function TrustToRun({ root, request, onAnswer }: { root: string; request: TrustRequest; onAnswer: (trusted: boolean) => void }) {
  return <Modal title={'Trust this folder to ' + request.what + '?'} onClose={() => onAnswer(false)}>
    <div className="sheet-body">
      <code className="trust-path" title={root}>{root}</code>
      <p className="trust-text">This folder is restricted. Trusting it lets you {request.what}, and turns on the project’s other tools too.</p>
      <div className="trust-actions">
        <div className="flex-1" />
        <button type="button" className="text-btn" onClick={() => onAnswer(false)}>Cancel</button>
        <button type="button" className="text-btn primary" onClick={() => onAnswer(true)}>{request.button}</button>
      </div>
    </div>
  </Modal>
}

/** The first thing in the status bar of a restricted folder. */
export function RestrictedStatus({ onTrust }: { onTrust: () => void }) {
  const [open, setOpen] = useState(false)
  const button = useRef<HTMLButtonElement>(null)
  const close = () => { setOpen(false); button.current?.focus() }
  return <>
    <button ref={button} type="button" className="status-item trust-restricted" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(value => !value)}><i className="trust-dot" />Restricted</button>
    {open && <RestrictedInfo button={button} onClose={close} onLeave={() => setOpen(false)} onTrust={() => { close(); onTrust() }} />}
  </>
}

function RestrictedInfo({ button, onClose, onLeave, onTrust }: { button: RefObject<HTMLButtonElement | null>; onClose: () => void; onLeave: () => void; onTrust: () => void }) {
  const ref = useRef<HTMLDivElement>(null)
  const leave = useRef(onLeave)
  leave.current = onLeave
  useEffect(() => {
    ref.current?.querySelector('button')?.focus()
    const outside = (event: Event) => { if (!ref.current?.contains(event.target as Node) && !button.current?.contains(event.target as Node)) leave.current() }
    addEventListener('mousedown', outside, true)
    return () => removeEventListener('mousedown', outside, true)
  }, [])
  return <div ref={ref} className="trust-pop" role="dialog" aria-label="This folder is restricted" onKeyDown={event => { if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose() } }}>
    <h3>This folder is restricted</h3>
    <p>Nothing from it runs until you trust it. Off for now:</p>
    <ul><li>Run, debug, tests and profiling</li><li>Code checkers, formatters and completion tools from the project</li><li>Commands in the project’s Git settings</li></ul>
    <p>Editing, search, history and your own terminal work as usual.</p>
    <button type="button" className="text-btn primary" onClick={onTrust}>Trust this folder</button>
  </div>
}

const day = (time: number) => new Date(time).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' })

/** Settings → Projects → Trusted folders. */
export function TrustedFolders({ notify }: { notify: Notify }) {
  const [folders, setFolders] = useState<TrustedFolder[]>([])
  const refresh = () => {
    if (!desktop) return
    void trust.list().then(async list => {
      // Servers are shown by the name the person gave them.
      if (list.some(item => item.host)) await ssh.hosts().then(({ saved, imported }) => [...saved, ...imported].forEach(host => nameHost(host.id, host.name))).catch(() => {})
      setFolders(list)
    }).catch(notify.fail)
  }
  useEffect(refresh, [])
  async function change(work: () => Promise<unknown>) {
    try { await work() } catch (error) { notify.fail(error) }
    refresh()
  }
  return <section className="settings-group">
    <h3>Trusted folders</h3>
    <p className="help mb-3">Still runs programs from these folders. Any other folder asks the first time you open it.</p>
    {folders.length > 0 && <ul className="trust-list trust-folders">{folders.map(item => <li key={(item.host ?? '') + '|' + item.path}>
      <div><b title={item.path}>{item.path}</b><small>{item.inside ? 'Includes every folder inside it' : 'Trusted ' + day(item.since) + (item.host ? ' on ' + hostName(item.host) : '')}</small></div>
      <button type="button" className="text-btn" aria-label={'Stop trusting ' + item.path} onClick={() => { void change(() => trust.remove(item)) }}>Stop trusting</button>
    </li>)}</ul>}
    <button type="button" className="text-btn" disabled={!desktop} onClick={() => { void change(async () => { const path = await pickFolder('Choose a folder to trust'); if (path) await trust.add(path) }) }}>Add a folder…</button>
  </section>
}
