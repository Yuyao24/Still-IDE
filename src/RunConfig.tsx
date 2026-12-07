import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { Modal } from './ui'
import {
  DECLINE_NOTE, blockMessage, envWarning, finishClaim, forgetProject, inspect, legacyAction, newOpId, readLegacy, removeThenFinish,
  save as saveEnv, variableNames, warningDelete, warningUse, type Block, type Inspect, type LegacyView, type Project,
} from './runEnv'

const EDITABLE = ['secure', 'session', 'claimed-local', 'none', 'missing', 'session-ended', 'unreadable', 'stale']

/** Arguments and environment variables for running one file. The arguments are kept with the
 *  project's settings; the variables are kept by Rust in the system credential store. Every state
 *  that stops a launch is shown here with its explicit, confirmed ways out. */
export function RunConfigDialog({ file, path, project, args, preview, previewEnv, onClose, onSave }: {
  file: string; path: string; project: Project; args: string; preview: boolean; previewEnv: string
  onClose: () => void
  /** Saves the arguments (and, in the browser preview, the in-memory variables); runs if asked. */
  onSave: (args: string, env: string | null, run: boolean) => void
}) {
  const [view, setView] = useState<Inspect | null>(preview ? { state: 'none', rev: 0, dotenv: true, revision: null, text: previewEnv } : null)
  const [nextArgs, setArgs] = useState(args)
  const [nextEnv, setEnv] = useState(preview ? previewEnv : '')
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')
  const [busy, setBusy] = useState(false)
  const [confirm, setConfirm] = useState<{ text: string; label: string; act: () => Promise<void> } | null>(null)
  const [showValues, setShowValues] = useState(false)

  async function load() {
    if (preview) return
    try {
      const result = await inspect(invoke, localStorage, project, path)
      setView(result)
      setEnv(result.text ?? '')
    } catch (failure) { setError(String(failure instanceof Error ? failure.message : (failure as Block)?.code ?? failure)) }
  }
  useEffect(() => { void load() }, [])

  async function act(work: () => Promise<unknown>, after?: string) {
    setBusy(true); setError('')
    try { await work(); if (after) setNotice(after); await load() }
    catch (failure) {
      const block = failure as Block
      if (block?.code === 'unavailable' && block.detail?.localPossible) setError(`The system credential store can’t be used now${block.reason ? ` (${block.reason})` : ''}.`)
      else setError(block?.code ? blockMessage(block, file) : String(failure))
      await load().catch(() => {})
    } finally { setBusy(false); setConfirm(null) }
  }

  const state = view?.block?.code ?? view?.state ?? 'loading'
  const detail = (view?.block?.detail ?? {}) as Record<string, unknown>
  const legacyView = (view?.legacy ?? (detail.state ? detail as unknown as LegacyView : null))
  const old = preview ? null : readLegacy(localStorage, project.root, path)
  const editable = preview || EDITABLE.includes(state)
  const badLines = nextEnv.split('\n').map(line => line.trim()).filter(line => line && !line.startsWith('#') && !/^(export\s+)?[A-Za-z_][A-Za-z0-9_]*=/.test(line))
  const blocked = badLines.length > 0 || busy || !view

  async function save(run: boolean) {
    if (blocked) return
    if (preview) { onSave(nextArgs, nextEnv, run); return }
    if (!editable) { onSave(nextArgs, null, run); return }
    setBusy(true); setError('')
    try {
      const token = state === 'unreadable' ? (detail.token as string | undefined) ?? null : null
      if (state === 'unreadable') { setBusy(false); setConfirm({ text: 'The saved entry can’t be read. Replacing it removes what is stored now, which can’t be undone.', label: 'Replace it', act: async () => { await saveEnv(invoke, localStorage, project, path, nextEnv, view!.rev, token); onSave(nextArgs, null, run) } }); return }
      const saved = await saveEnv(invoke, localStorage, project, path, nextEnv, view!.rev)
      const warning = envWarning(saved.state, file, saved.reason)
      if (warning) setNotice(warning)
      onSave(nextArgs, null, run)
    } catch (failure) {
      const block = failure as Block
      setError(block?.code === 'save-conflict' ? 'These variables were changed meanwhile (in another window of Still?). They’ve been reloaded; check them and save again.' : block?.code === 'duplicate-name' ? `${String(block.detail?.name ?? 'A name')} is set twice. Keep one line for each name.` : block?.code ? blockMessage(block, file) : String(failure))
      if (block?.code === 'save-conflict') await load()
      setBusy(false)
    }
  }

  // ---- old shared settings ----
  const claim = (allowLocal: boolean) => act(async () => {
    // The person confirmed these exact settings (by tag); a refused first attempt reopens the record
    // in a new round, so the current round is read again, and nothing goes ahead if the data changed.
    const confirmed = legacyView!
    const current = await legacyAction(invoke, localStorage, project, path, 'status') as LegacyView | null
    if (!current || current.state !== 'open' || current.tag !== confirmed.tag) throw { code: 'legacy-changed' }
    const opId = newOpId()
    const result = await legacyAction(invoke, localStorage, project, path, 'begin', { op: 'claim', round: current.round, tag: current.tag, opId, allowLocal }) as LegacyView
    if (result.state === 'migrated') await finishClaim(invoke, localStorage, project, path, opId)
  }, 'The earlier-version settings are now this project’s.').catch(() => {})
  const offerClaim = () => setConfirm({ text: warningUse(project, view?.destination ?? null, file), label: 'Use them for this project', act: async () => {
    setBusy(true); setError('')
    try { await legacyAction(invoke, localStorage, project, path, 'status'); await claim(false) } finally { setBusy(false) }
  } })
  const offerDelete = () => setConfirm({ text: warningDelete(project, file), label: 'Delete them', act: () => act(async () => {
    const current = legacyView!
    const opId = newOpId()
    await legacyAction(invoke, localStorage, project, path, 'begin', { op: 'delete', round: current.round, tag: current.tag, opId })
    await removeThenFinish(invoke, localStorage, project, path, opId)
  }, 'The earlier-version settings were deleted.') })

  function legacyPanel() {
    const names = variableNames(old?.env ?? null)
    const values = <>
      <p className="sheet-note">Variables: {names.length ? names.map(name => <code key={name}>{name} </code>) : 'none'} {old?.env && <button className="link-btn" onClick={() => setShowValues(!showValues)}>{showValues ? 'Hide values' : 'Show values'}</button>}</p>
      {showValues && <pre className="run-env-version">{old?.env}</pre>}
      <p className="sheet-note">Arguments: <code>{old?.args || 'none'}</code></p>
    </>
    switch (state) {
      case 'legacy-unclaimed': return <div className="run-env-conflict">
        <p className="run-env-warning">Settings from an earlier version of Still were found for this folder path. Earlier versions shared them between this computer and any server with the same path, so they may belong to another project.</p>
        {values}
        <div className="sheet-actions">
          <button className="paper-btn" disabled={busy} onClick={offerDelete}>Delete them</button>
          <button className="paper-btn" disabled={busy} onClick={() => act(() => legacyAction(invoke, localStorage, project, path, 'decline', { round: legacyView!.round, tag: legacyView!.tag }), DECLINE_NOTE)}>Don’t use them</button>
          <button className="paper-btn primary" disabled={busy} onClick={offerClaim}>Use them for this project</button>
        </div>
      </div>
      case 'legacy-settled-elsewhere': return <div className="run-env-conflict">
        <p className="run-env-warning">The earlier-version settings for this path were claimed or deleted by a project {legacyView?.byKind === 'remote' ? 'on a server' : 'on this computer'}. If they were meant for this project, enter them again below.</p>
        <div className="sheet-actions"><button className="paper-btn" disabled={busy} onClick={() => act(() => legacyAction(invoke, localStorage, project, path, 'acknowledge'))}>Continue without them</button></div>
      </div>
      case 'legacy-in-progress': return <div className="run-env-conflict">
        {legacyView?.action === 'finish-claim' || legacyView?.action === 'finish-delete'
          ? <><p className="run-env-warning">This project started {legacyView.action === 'finish-claim' ? 'claiming' : 'deleting'} the earlier-version settings and didn’t finish.</p>
            <div className="sheet-actions"><button className="paper-btn primary" disabled={busy} onClick={() => act(() => legacyView.action === 'finish-claim' ? finishClaim(invoke, localStorage, project, path, legacyView.op ?? '') : removeThenFinish(invoke, localStorage, project, path, legacyView.op ?? ''))}>Finish it</button></div></>
          : <><p className="run-env-warning">Another project ({legacyView?.byKind === 'remote' ? 'on a server' : 'on this computer'}) started claiming or deleting these settings and hasn’t finished. Open that project to finish it, or cancel it here.</p>
            <div className="sheet-actions"><button className="paper-btn" disabled={busy || !old} onClick={() => setConfirm({ text: 'Cancel the other project’s unfinished claim or deletion? The settings go back to undecided, for every project.', label: 'Cancel it', act: () => act(() => legacyAction(invoke, localStorage, project, path, 'cancel')) })}>Cancel the unfinished claim or deletion</button></div></>}
      </div>
      case 'legacy-changed': return <div className="run-env-conflict">
        <p className="run-env-warning">The earlier-version settings for this path changed since Still last recorded them (another copy of Still may have changed them).</p>
        {values}
        <div className="sheet-actions"><button className="paper-btn" disabled={busy} onClick={() => act(() => legacyAction(invoke, localStorage, project, path, 'reregister', { tag: legacyView?.tag ?? '' }))}>Review the earlier-version settings again</button></div>
      </div>
      case 'legacy-conflict': {
        const present = old !== null
        const choices: [string, string, string][] = present
          ? [['cancel-both', 'Keep the old settings and cancel both', 'Both recorded decisions are cancelled; the settings go back to undecided.'], ['delete', 'Delete them', warningDelete(project, file)], ['use-for-claimer', 'Use them for this project', warningUse(project, view?.destination ?? null, file)]]
          : [['keep-claimed', 'Keep them as claimed', 'The project that claimed them keeps them.'], ['treat-deleted', 'Treat them as deleted', 'Any copy a claim made is deleted too.'], ['acknowledge', 'Acknowledge that they’re gone', 'Nothing remains to keep.']]
        return <div className="run-env-conflict">
          <p className="run-env-warning">Two different decisions were recorded for these old settings, and Still can’t tell which happened last.</p>
          <div className="sheet-actions">{choices.map(([choice, label, text]) => <button key={choice} className="paper-btn" disabled={busy} onClick={() => setConfirm({ text, label, act: () => act(async () => {
            const opId = newOpId()
            const result = await legacyAction(invoke, localStorage, project, path, 'resolve', { choice, opId }) as LegacyView
            if (result.state === 'deleting') await removeThenFinish(invoke, localStorage, project, path, opId)
          }) })}>{label}</button>)}</div>
        </div>
      }
      case 'legacy-forgotten': return <div className="run-env-conflict"><p className="run-env-warning">These earlier-version settings belonged to a deleted project. They can’t be used by any project and are being removed.</p></div>
      default: return null
    }
  }

  function statePanel() {
    if (preview) return <p className="sheet-note run-env-warning" role="status">{envWarning('preview', file)}</p>
    switch (state) {
      case 'loading': return <p className="sheet-note">Loading…</p>
      case 'secure': return <p className="sheet-note" role="status">Kept in the system credential store.</p>
      case 'session': case 'claimed-local': return <p className="sheet-note run-env-warning" role="status">{envWarning(state, file, view?.block?.reason)}</p>
      case 'stale': return <div className="run-env-conflict">
        <p className="run-env-warning">{blockMessage(view!.block!, file)}</p>
        <div className="sheet-actions"><button className="paper-btn" disabled={busy} onClick={() => setConfirm({ text: 'Use the older copy that is in the system credential store?', label: 'Use the stored copy', act: () => act(() => invoke('run_env_use_stored', { file: { root: project.root, hostId: project.hostId ?? null, path }, storedRev: detail.stored, storedDigest: detail.storedDigest })) })}>Use the stored copy</button></div>
        <p className="sheet-note">Or enter the variables again below and save.</p>
      </div>
      case 'destination-changed': return <div className="run-env-conflict">
        <p className="run-env-warning">These variables were saved for {String(detail.old ?? 'another destination')}. This server now connects to {String(detail.new)}.</p>
        <div className="sheet-actions">
          {(['copy', 'fresh', 'delete'] as const).map(mode => <button key={mode} className={'paper-btn' + (mode === 'copy' ? ' primary' : '')} disabled={busy} onClick={() => setConfirm({ text: mode === 'copy' ? `Use the saved variables with ${String(detail.new)}?` : mode === 'fresh' ? 'Start with no variables for the new destination? The old ones are deleted.' : 'Delete the variables saved for the old destination?', label: mode === 'copy' ? 'Use them for the new destination' : mode === 'fresh' ? 'Enter new variables' : 'Delete the old ones', act: () => act(() => invoke('run_env_rebind', { file: { root: project.root, hostId: project.hostId ?? null, path }, mode, expectedOld: detail.oldDigest ?? null, expectedNew: detail.newDigest })) })}>{mode === 'copy' ? 'Use them for the new destination' : mode === 'fresh' ? 'Enter new variables' : 'Delete the old ones'}</button>)}
        </div>
      </div>
      case 'unreadable': return <p className="sheet-note run-env-warning" role="status">{blockMessage(view!.block!, file)} Saving below replaces it, after you confirm; saving it empty deletes it.</p>
      case 'missing': case 'session-ended': return <p className="sheet-note run-env-warning" role="status">{blockMessage(view!.block!, file).replace(/^Not started: /, '')}</p>
      case 'none': return null
      default: return view?.block ? <p className="sheet-note run-env-warning" role="status">{blockMessage(view.block, file)}</p> : null
    }
  }

  return <Modal title={'Run configuration · ' + file} onClose={onClose} className="run-config">
    <label className="field-label" htmlFor="run-args">Program arguments</label>
    <input id="run-args" className="field" value={nextArgs} onChange={event => setArgs(event.target.value)} autoFocus spellCheck={false} placeholder='--verbose input.txt "two words"'
      onKeyDown={event => { if (event.key === 'Enter') void save(true) }} />
    {legacyPanel()}
    {error.startsWith('The system credential store can’t be used now') && legacyView && <div className="run-env-conflict">
      <p className="run-env-warning">{error} You can keep them for this project in plain text in Still’s browser storage until the store is available. This is not equivalent to the system credential store.</p>
      <div className="sheet-actions"><button className="paper-btn" disabled={busy} onClick={() => void claim(true)}>Keep them in plain text for this project</button></div>
    </div>}
    <label className="field-label" htmlFor="run-env">Environment variables <span className="muted">· one per line, NAME=value</span></label>
    <textarea id="run-env" className="field run-env" value={editable ? nextEnv : ''} disabled={!editable || busy} onChange={event => setEnv(event.target.value)} spellCheck={false} rows={5} placeholder={editable ? 'DEBUG=1\nAPI_URL=http://localhost:8000' : ''} />
    {badLines.length > 0 && <p className="field-error">Not NAME=value: {badLines[0]}</p>}
    {statePanel()}
    {notice && <p className="sheet-note" role="status">{notice}</p>}
    {error && !error.startsWith('The system credential store can’t be used now') && <p className="field-error" role="alert">{error}</p>}
    {confirm && <div className="run-env-conflict" role="alertdialog">
      <p className="run-env-warning">{confirm.text}</p>
      <div className="sheet-actions">
        <button className="paper-btn" onClick={() => setConfirm(null)}>Cancel</button>
        <button className="paper-btn primary" disabled={busy} onClick={() => void confirm.act()}>{confirm.label}</button>
      </div>
    </div>}
    <p className="sheet-note">{view?.dotenv ?? true ? 'The project’s .env file is loaded too; these win where both set a name.' : 'The project’s .env file is not loaded (Settings → Projects).'} Used when you run, debug or profile this file.</p>
    <div className="sheet-actions">
      {!preview && <button className="paper-btn" disabled={busy} onClick={() => setConfirm({ text: 'Remove all saved run variables for this project? They are deleted from the system credential store and can’t be recovered.', label: 'Remove all', act: () => act(async () => { const note = await forgetProject(invoke, localStorage, project, 'remove'); if (note) setNotice(note) }, 'All saved run variables for this project were removed.') })}>Remove all saved variables</button>}
      <button className="paper-btn" onClick={onClose}>Cancel</button>
      <button className="paper-btn" disabled={blocked} onClick={() => void save(false)}>Save</button>
      <button className="paper-btn primary" disabled={blocked} onClick={() => void save(true)}>Save and run</button>
    </div>
  </Modal>
}
