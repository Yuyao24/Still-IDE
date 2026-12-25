// Before restarting to update: what isn't saved, and what would stop.
import { useState } from 'react'
import { fileName, parentPath } from './bridge'
import { Modal, Toggle } from './ui'

export interface RestartWork {
  /** Unsaved files. `kept`: comes back as an unsaved tab after the restart. */
  files: { path: string; kept: boolean }[]
  running: { name: string; where: string }[]
  /** Databases with an open transaction, whose changes the restart undoes. */
  open: string[]
  /** "Keep unsaved changes when closing" is on. */
  keeps: boolean
}
/** Set by the open project; null on Home, where nothing can be lost. */
export const restart: {
  look: (() => Promise<RestartWork>) | null
  /** Saves the files, or keeps them as they are. Resolves to whether it all worked; if not, it has said why. */
  prepare: ((save: boolean) => Promise<boolean>) | null
} = { look: null, prepare: null }

/** Whether everything in `now` was already in what the person agreed to. */
export const covered = (now: RestartWork, agreed: RestartWork | null) =>
  now.files.every(file => agreed?.files.some(item => item.path === file.path)) && now.running.every(item => agreed?.running.some(old => old.name === item.name && old.where.split(',')[0] === item.where.split(',')[0]))
  && now.open.every(name => agreed?.open.includes(name))

export function RestartQuestion({ version, work, onLater, onClose, onRestart }: { version: string; work: RestartWork; onLater: () => void; onClose: () => void; onRestart: (save: boolean) => void }) {
  const [save, setSave] = useState(true)
  const lost = work.files.filter(file => !file.kept)
  const off = !work.keeps ? '“Keep unsaved changes when closing” is off in Settings, so unsaved edits would be lost.'
    : !lost.length ? 'Off: they come back as unsaved tabs after the restart.'
    : lost.length === work.files.length ? 'Off: the edits are lost. Still doesn’t keep edits to files that may hold secrets.'
    : 'Off: they come back as unsaved tabs, except ' + lost.map(file => fileName(file.path)).join(', ') + ', which may hold secrets.'
  return <Modal title={'Restart to update to ' + version + '?'} onClose={onClose}>
    <div className="sheet-body restart-body">
      {work.files.length > 0 && <>
        <h3>Unsaved files</h3>
        <ul className="restart-list">{work.files.map(file => <li key={file.path}><div><b>{fileName(file.path)}</b></div>{parentPath(file.path) && <code>{parentPath(file.path)}</code>}</li>)}</ul>
        <Toggle label="Save these files first" description={off} checked={save} onChange={setSave} />
      </>}
      {work.running.length > 0 && <>
        <h3>Still running</h3>
        <ul className="restart-list">{work.running.map((item, index) => <li key={index}><i className="restart-dot" /><div><b>{item.name}</b><small>{item.where}</small></div></li>)}</ul>
        <p className="sheet-text">{work.running.length === 1 ? 'This stops' : 'These stop'} when Still restarts.</p>
      </>}
      {work.open.length > 0 && <>
        <h3>Not saved in a database</h3>
        <ul className="restart-list">{work.open.map(name => <li key={name}><i className="restart-dot" /><div><b>{name}</b><small>A transaction is open</small></div></li>)}</ul>
        <p className="sheet-text">Restarting undoes {work.open.length === 1 ? 'its' : 'their'} changes. To keep them, run COMMIT first.</p>
      </>}
      <div className="sheet-actions">
        <button type="button" className="text-btn" onClick={onLater}>Later</button>
        <button type="button" className="text-btn primary" data-autofocus onClick={() => onRestart(save && work.files.length > 0)}>Restart to update</button>
      </div>
    </div>
  </Modal>
}

/** Closing a terminal in which something runs. `name` is empty where Still can't tell what it is. */
export function CloseTerminal({ name, onClose, onStop }: { name: string; onClose: () => void; onStop: () => void }) {
  return <Modal title="Close this terminal?" onClose={onClose}>
    <div className="sheet-body">
      <p className="sheet-text">{name ? <><b>{name}</b> is still running in it.</> : 'Something may still be running in it.'} Closing the terminal stops it.</p>
      <div className="sheet-actions">
        <button type="button" className="text-btn" onClick={onClose}>Cancel</button>
        <button type="button" className="text-btn primary" data-autofocus onClick={() => { onClose(); onStop() }}>Stop and close</button>
      </div>
    </div>
  </Modal>
}
