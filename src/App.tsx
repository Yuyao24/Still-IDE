import { Suspense, lazy, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { type SshHost, type TrustCheck, type Workspace, home, launcher, nameHost, setPasswordPrompt, ssh, trust } from './bridge'
import { afterReload, crash } from './crash'
import { SettingError } from './ErrorScreen'
import Home, { type OpenOptions } from './Home'
import { notify, writeProblem } from './notices'
import { Announcer, Toasts } from './NoticeList'
import { RestartQuestion, covered, restart, type RestartWork } from './Restart'
import type { SettingsSection } from './SettingsView'
import { TrustQuestion } from './Trust'
import { LoginPrompt, PasswordDialog, ServerKeyDialog, type ServerKey } from './Remote'
import { type Update, downloadUpdate, findUpdate, installUpdate } from './updates'
import { type Settings, SettingsContext, activeTheme, applySettings, cachedSettings, loadSettings, saveSettings } from './settings'
import type { BadSetting } from './settingsCheck'
import { counterpart, fadeTheme, findTheme } from './themes'
import { AttentionPoller, DECISION_CONFIRM, attentionActions, attentionMessage, makeReconciler, runAttentionAction, type AttentionAction, candidateLabel, chooseIndex, discardRetained, indexMessage, openIndex, reconcile, retainedMessage, type Candidate, type IndexState, type OpStatus } from './runEnv'

// Settings load the first time they're opened.
const SettingsView = lazy(() => import('./SettingsView'))
// The first-run introduction (and its replay from Home while Still is in preview).
const Intro = lazy(() => import('./Intro'))

// The project window, with the editor and every language, is most of Still's code. Home doesn't wait for it: it
// loads right after, and a project opens once it's there.
let Ide: typeof import('./Ide').default | null = null
let loading: Promise<void> | null = null
const loadIde = () => loading ??= import('./Ide').then(module => { Ide = module.default }).catch(error => { loading = null; throw error })

type View = { kind: 'home' } | { kind: 'workspace'; workspace: Workspace; options?: OpenOptions; trusted: boolean }

const darkQuery = () => matchMedia('(prefers-color-scheme: dark)')

const ACTION_LABELS: Record<AttentionAction, string> = {
  retry: 'Try again', cancel: 'Cancel', override: 'Forget variables anyway', 'keep-folder': 'Keep the folder', 'stop-checking': 'Stop checking',
}

export default function App() {
  const [settings, setSettings] = useState<Settings>(cachedSettings)
  const [systemDark, setSystemDark] = useState(() => darkQuery().matches)
  const [view, setView] = useState<View>({ kind: 'home' })
  const [settingsSection, setSettingsSection] = useState<SettingsSection | null>(null)
  const [badSettings, setBadSettings] = useState<{ bad: BadSetting[]; lost: string } | null>(null)
  const [configNotice, setConfigNotice] = useState<string | null>(null)
  const [question, setQuestion] = useState<{ workspace: Workspace; options?: OpenOptions; check: TrustCheck } | null>(null)
  const [intro, setIntro] = useState<'first' | 'preview' | null>(null)
  // Nothing kept from an earlier start: the introduction is probably next, so Home isn't shown before it.
  const [notReady, setNotReady] = useState(() => { try { return !localStorage.length } catch { return false } })
  const [pending, setPending] = useState<Update | null>(null)
  const [installing, setInstalling] = useState<number | null>(null)
  // Look for a newer build a few seconds after starting, and then every six hours.
  useEffect(() => {
    if (!settings.autoUpdate) return
    const look = () => { void findUpdate().then(found => { if (found) setPending(previous => previous?.version === found.version ? previous : found) }).catch(() => {}) }
    const first = setTimeout(look, 5000)
    const repeat = setInterval(look, 6 * 3600 * 1000)
    return () => { clearTimeout(first); clearInterval(repeat) }
  }, [settings.autoUpdate])
  useEffect(() => {
    const manual = (event: Event) => setPending((event as CustomEvent<Update>).detail)
    addEventListener('still-update', manual)
    return () => removeEventListener('still-update', manual)
  }, [])
  const [asking, setAsking] = useState<{ host: string; retry: boolean; answer: (value: string | null) => void } | null>(null)
  // Sign-in questions from SSH (password, key passphrase, verification code), one at a time.
  const [logins, setLogins] = useState<{ request: number; host: string; prompt: string; kind: string; retry: boolean; kept: boolean; key?: ServerKey }[]>([])
  const answerLogin = (answer: string | null) => {
    const request = logins[0].request
    setLogins(previous => previous.filter(login => login.request !== request))
    void invoke('ssh_prompt_answer', { request, answer }).catch(() => {})
  }
  useEffect(() => {
    if (!isTauri()) return
    const stop = listen<{ request: number; host: string; prompt: string; kind: string; retry: boolean; kept: boolean; key?: ServerKey }>('ssh-prompt', ({ payload }) => setLogins(previous => payload.kind === 'closed' ? previous.filter(login => login.request !== payload.request) : [...previous, payload]))
    return () => { void stop.then(unlisten => unlisten()) }
  }, [])
  useEffect(() => {
    setPasswordPrompt((host, retry) => new Promise(answer => setAsking({ host, retry, answer })))
    return () => setPasswordPrompt(null)
  }, [])
  const theme = useMemo(() => activeTheme(settings, systemDark), [settings, systemDark])

  // Every folder opens through here, however it was picked: a new one asks first, and nothing in it runs
  // before the answer. (Rust holds to that by itself; a folder without an answer counts as restricted.)
  const viewRef = useRef(view)
  viewRef.current = view
  const opening = useRef(0)
  const afterIntro = useRef<(() => void) | null>(null)
  const enter = useCallback(async (workspace: Workspace, options?: OpenOptions) => {
    const turn = ++opening.current
    const [check] = await Promise.all([trust.check(workspace), loadIde()])
    if (turn !== opening.current) return
    // A single file opens without a question, and restricted: it's the file that was asked for, not its folder.
    if (check.state === 'new' && !workspace.file) setQuestion({ workspace, options, check })
    else { setQuestion(null); setView({ kind: 'workspace', workspace, options, trusted: check.state === 'trusted' }) }
  }, [])
  // The open project's folder was trusted, or stopped being (from Settings, or the project itself).
  useEffect(() => {
    const look = () => {
      const { current } = viewRef
      if (current.kind !== 'workspace') return
      const { workspace } = current
      const now = (trusted: boolean) => setView(view => view.kind === 'workspace' && view.workspace === workspace ? { ...view, trusted } : view)
      void trust.check(workspace).then(check => now(check.state === 'trusted'), () => now(false))
    }
    addEventListener('still-trust', look)
    return () => removeEventListener('still-trust', look)
  }, [])

  // Home is on screen by then: get the project window ready, so opening a project doesn't wait for it.
  useEffect(() => {
    const timer = setTimeout(() => { void loadIde().catch(() => {}) }, 300)
    return () => clearTimeout(timer)
  }, [])

  useLayoutEffect(() => { applySettings(settings, systemDark) }, [settings, systemDark])
  // The window opens hidden; show it after the first frame in the theme's colours, and keep the
  // native background matching so resizing never flashes white.
  useEffect(() => {
    if (!isTauri()) return
    const window = getCurrentWindow()
    const color = getComputedStyle(document.documentElement).getPropertyValue('--editor').trim()
    const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(color)
    if (match) void window.setBackgroundColor([parseInt(match[1], 16), parseInt(match[2], 16), parseInt(match[3], 16), 255]).catch(() => {})
  }, [theme])
  useEffect(() => {
    if (!isTauri()) return
    const window = getCurrentWindow()
    // The window comes back the way it was left: maximized or fullscreen.
    let saved: { maximized?: boolean; fullscreen?: boolean } = {}
    try { saved = JSON.parse(localStorage.getItem('still.window') || '{}') } catch { /* storage unavailable */ }
    // Shown first, then maximized or made fullscreen: sized while still hidden, Windows could leave the web view a
    // pixel short of the screen (a bright line at the bottom, with an auto-hiding taskbar) until it was dragged again.
    const restore = () => saved.fullscreen ? window.setFullscreen(true) : saved.maximized ? window.maximize() : Promise.resolve()
    // Not requestAnimationFrame: a hidden page gets no frames, so it would never fire.
    const timer = setTimeout(() => { void window.show().catch(() => {}).finally(() => { void restore().catch(() => {}) }) }, 30)
    let pending: ReturnType<typeof setTimeout> | undefined
    const remember = () => {
      clearTimeout(pending)
      pending = setTimeout(() => {
        void Promise.all([window.isMaximized(), window.isFullscreen()]).then(([maximized, fullscreen]) => {
          try { localStorage.setItem('still.window', JSON.stringify({ maximized, fullscreen })) } catch { /* storage unavailable */ }
        }).catch(() => {})
      }, 250)
    }
    const stop = window.onResized(remember)
    return () => { clearTimeout(timer); clearTimeout(pending); void stop.then(unlisten => unlisten()) }
  }, [])
  useEffect(() => {
    void loadSettings().finally(() => setNotReady(false)).then(async ({ settings: loaded, bad, lost }) => {
      setSettings(loaded)
      // A value Still can't work with: ask first, and save or open nothing until then.
      if (bad.length) { setBadSettings({ bad, lost }); return }
      saveSettings(loaded)
      if (isTauri()) void invoke<string | null>('settings_notice').catch(() => null).then(notice => setConfigNotice([notice, lost].filter(Boolean).join(' ') || null))
      else setConfigNotice(lost || null)
      const start = () => { void openFirst(loaded.openLastProject) }
      // Shown once, the very first time Still starts (decided from the saved settings, not the cache).
      // Nothing opens behind it: what Still was started with comes after.
      if (loaded.introSeen) start()
      // Everything is loaded before it plays, so nothing interrupts the animation.
      else { afterIntro.current = start; await loadIde().catch(() => {}); setIntro('first') }
    })
    async function openFirst(openLastProject: boolean) {
      // Reloaded from the error screen: back to the same project, or to Home.
      const again = afterReload()
      if (again?.workspace || openLastProject) void loadIde().catch(() => {})
      if (again) {
        const workspace = again.workspace
        if (!workspace) return
        try {
          const opened = workspace.remote ? workspace : workspace.file ? await home.openFile(workspace.root + '/' + workspace.file) : await home.open(workspace.root)
          await enter(opened, opened.file ? { file: opened.file } : undefined)
        } catch { /* stay on Home */ }
        return
      }
      // Started with a folder or file (still ., Open with Still): open that.
      const target = await launcher.target()
      if (target) {
        try {
          // Windows paths use backslashes; either kind of slash separates the folder from the file.
          // A folder opens as a project; a file opens on its own.
          const workspace = target.directory ? await home.open(target.path) : await home.openFile(target.path)
          await enter(workspace, workspace.file ? { file: workspace.file } : undefined)
          return
        } catch { /* fall through to the usual start */ }
      }
      // Optionally pick up where you left off: the most recently opened local project.
      if (!openLastProject || !isTauri()) return
      try {
        const state = await home.state()
        const last = state.projects.filter(project => !project.missing && project.lastOpened).sort((a, b) => (b.lastOpened ?? 0) - (a.lastOpened ?? 0))[0]
        if (last) { const workspace = await home.open(last.path); if (viewRef.current.kind === 'home') await enter(workspace) }
      } catch { /* stay on Home */ }
    }
  }, [])
  useEffect(() => {
    const query = darkQuery()
    const change = (event: MediaQueryListEvent) => setSystemDark(event.matches)
    query.addEventListener('change', change)
    return () => query.removeEventListener('change', change)
  }, [])
  // This is an app, not a web page: no reload keys, no print dialog, and no browser menu (it can go back or reload)
  // where nothing can be typed. Text that can only be read has Still's own (textMenu.ts).
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      const key = event.key.toLowerCase()
      const meta = event.ctrlKey || event.metaKey
      if (key === 'f5' || (meta && key === 'r') || (meta && key === 'g' && !(event.target as Element | null)?.closest?.('.cm-editor'))) event.preventDefault()
    }
    const menu = (event: MouseEvent) => {
      const target = event.target as Element | null
      if (event.defaultPrevented || target?.closest('input, textarea, [contenteditable="true"]')) return
      event.preventDefault()
    }
    addEventListener('keydown', keys)
    addEventListener('contextmenu', menu)
    return () => { removeEventListener('keydown', keys); removeEventListener('contextmenu', menu) }
  }, [])

  useEffect(() => { crash.workspace = view.kind === 'workspace' ? view.workspace : null }, [view])
  useEffect(() => {
    document.title = view.kind === 'workspace' ? view.workspace.name + ' — Still' : 'Still'
  }, [view])

  const update = useCallback((change: Partial<Settings>) => {
    setSettings(previous => {
      const next = { ...previous, ...change }
      // Remember the last light and dark choice so the toggle can flip between them.
      if (change.theme) {
        const picked = findTheme(change.theme, next.customThemes)
        if (picked.kind === 'dark') next.darkTheme = picked.id
        else next.lightTheme = picked.id
      }
      saveSettings(next)
      return next
    })
  }, [])

  // Run variables: open Rust's record with the page's evidence of earlier use, then finish every
  // forget operation the record or the page knows about. A lost, damaged or older record blocks
  // launches until the person chooses (Rust enforces it; this shows why and asks).
  const [indexState, setIndexState] = useState<IndexState | null>(null)
  const [indexNotice, setIndexNotice] = useState<string | null>(null)
  const [attention, setAttention] = useState<OpStatus[]>([])
  const poller = useRef<AttentionPoller | null>(null)
  const afterOpen = async (state: IndexState) => {
    setIndexState(state)
    if (state.notice) setIndexNotice(state.notice)
    if (state.status === 'ok') for (const note of await reconcile(invoke, localStorage)) notify(note)
  }
  useEffect(() => {
    if (!isTauri()) return
    void (async () => {
      try { await afterOpen(await openIndex(invoke, localStorage)) } catch { /* shown when a launch is refused */ }
    })()
    const finish = makeReconciler(invoke, localStorage, notes => notes.forEach(note => notify(note)))
    const watcher = new AttentionPoller(invoke, localStorage, items => {
      setAttention(items)
      // Reconcile on refresh, not only at start-up: an operation that can make progress does.
      if (items.some(item => item.attention.includes('variables'))) void finish()
    })
    poller.current = watcher
    watcher.start()
    let unlisten: (() => void) | null = null
    void listen('run-env-forget-changed', () => watcher.refresh()).then(stop => { unlisten = stop })
    return () => { watcher.stop(); unlisten?.() }
  }, [])
  const choose = async (choice: 'new' | 'use' | 'retry', target?: Candidate) => {
    if (!indexState) return
    try {
      const outcome = await chooseIndex(invoke, localStorage, indexState, choice, target)
      // A record that changed after the person looked: nothing was written; show the new state.
      if (!outcome.applied) notify('Still’s record of saved run variables changed meanwhile. Check the message again.')
      await afterOpen(outcome.state)
    } catch (error) { notify.fail(error) }
  }
  const [retainedLater, setRetainedLater] = useState(false)
  const discard = async () => {
    if (!confirm('Delete the saved run variables kept for set-aside records? Those records can no longer be chosen afterwards. This can’t be undone.')) return
    try { setIndexState(await discardRetained(invoke, localStorage)) } catch (error) { notify.fail(error) }
  }
  const act = async (item: OpStatus, action: AttentionAction) => {
    if (action === 'override' && item.variables.decision && !confirm(DECISION_CONFIRM(item.root))) return
    if (action === 'override' && !item.variables.decision && !confirm(`Forget the saved run variables for ${item.root} anyway? Still can’t confirm the folder was moved to the trash; the variables are deleted from the system credential store either way, and a project created at this path later starts without them.`)) return
    if (action === 'cancel' && !confirm(`Cancel forgetting the saved run variables for ${item.root}? The project keeps them.`)) return
    try { const note = await runAttentionAction(invoke, localStorage, item, action); if (note) notify(note) } catch (error) { notify.fail(error) }
    poller.current?.refresh()
  }

  // Restarting to update: asks first when something isn't saved or still runs. The update is downloaded
  // before anything is stopped, and what changed meanwhile is asked about again.
  const [restarting, setRestarting] = useState<RestartWork | null>(null)
  const downloaded = useRef<Update | null>(null)
  const askRestart = async (update: Update) => {
    const work = await restart.look?.()
    if (work && (work.files.length || work.running.length || work.open.length)) setRestarting(work)
    else await updateNow(update, null, false)
  }
  const updateNow = async (update: Update, agreed: RestartWork | null, save: boolean) => {
    setInstalling(0)
    try {
      if (downloaded.current !== update) await downloadUpdate(update, setInstalling)
      downloaded.current = update
      const work = await restart.look?.()
      if (work && !covered(work, agreed)) { setInstalling(null); setRestarting(work); return }
      if (restart.prepare && !await restart.prepare(save)) { setInstalling(null); return }
      await installUpdate(update)
    } catch (error) {
      setInstalling(null)
      notify.fail('The update couldn’t be installed', { detail: writeProblem(error) })
    }
  }

  // Light ⇄ dark: the other version of this theme, or for one that has none, the last theme used of that kind.
  const toggleTheme = useCallback(() => {
    const target = counterpart(theme) ?? findTheme(theme.kind === 'dark' ? settings.lightTheme : settings.darkTheme, settings.customThemes)
    const fallback = theme.kind === 'dark' ? 'still-light' : 'still-dark'
    fadeTheme(() => update({ followSystem: false, theme: target.kind !== theme.kind ? target.id : fallback }))
  }, [theme, settings, update])

  const openRemote = useCallback(async (host: SshHost, path: string) => {
    nameHost(host.id, host.name)
    const root = await ssh.resolve(host.id, path)
    await enter({ root, name: root.split('/').filter(Boolean).at(-1) ?? root, remote: host.id, hostName: host.name })
  }, [enter])

  const open = (workspace: Workspace, options?: OpenOptions) => { void enter(workspace, options).catch(notify.fail) }

  const context = useMemo(() => ({ settings, theme, update }), [settings, theme, update])
  const openSettings = (section?: SettingsSection) => setSettingsSection(section ?? settingsSection ?? 'appearance')

  if (badSettings) return <SettingError {...badSettings} />
  return <SettingsContext.Provider value={context}>
    {view.kind === 'home'
      ? <Home onOpen={open} onOpenRemote={openRemote}
          onSettings={section => openSettings(section as SettingsSection | undefined)} onToggleTheme={toggleTheme} notify={notify} onIntro={() => setIntro('preview')} />
      : Ide && <Ide key={(view.workspace.remote ?? 'local') + ':' + view.workspace.root} workspace={view.workspace} initial={view.options}
          onHome={() => setView({ kind: 'home' })} onSwitch={open} trusted={view.trusted}
          onSettings={openSettings} onToggleTheme={toggleTheme} notify={notify} />}
    {/* One above the other, and clear of the notifications on the right. */}
    <div className="update-bars">
      {indexState && indexState.status !== 'ok' && <div className="update-bar run-env-index" role="alertdialog">
        <span>{indexMessage(indexState.status)}</span>
        <button className="text-btn" onClick={() => { void choose('retry') }}>Retry</button>
        {(indexState.status === 'index-regressed' || indexState.status === 'index-lineage-conflict') && indexState.candidates.map(candidate =>
          <button key={candidate.where + candidate.sum} className="text-btn" onClick={() => { if (confirm(candidateLabel(candidate) + '? The other records are set aside and never used on their own.')) void choose('use', candidate) }}>
            {candidateLabel(candidate)}
          </button>)}
        <button className="text-btn primary" onClick={() => { if (confirm(indexState.status === 'index-lost' ? 'Continue without the saved variables?' : 'Start a new record of saved run variables?')) void choose('new') }}>{indexState.status === 'index-lost' ? 'Continue without saved variables' : 'Start a new record'}</button>
      </div>}
      {indexState && indexState.status === 'ok' && (indexState.retained ?? 0) > 0 && !retainedLater && <div className="update-bar run-env-retained" role="status">
        <span>{retainedMessage(indexState.retained ?? 0)}</span>
        <button className="text-btn" onClick={() => { void discard() }}>Delete them</button>
        <button className="text-btn" onClick={() => setRetainedLater(true)}>Later</button>
      </div>}
      {attention.slice(0, 3).map(item => <div key={item.op} className="update-bar run-env-attention" role="status">
        <span>{attentionMessage(item, localStorage)}</span>
        {attentionActions(item, localStorage).map(action => <button key={action} className="text-btn" onClick={() => { void act(item, action) }}>{action === 'override' && item.variables.decision ? 'Forget them' : ACTION_LABELS[action]}</button>)}
        <button className="text-btn" onClick={() => poller.current?.dismiss(item)}>Later</button>
      </div>)}
      {configNotice && <div className="update-bar config-notice" role="status"><span>{configNotice}</span><button className="text-btn" onClick={() => setConfigNotice(null)}>OK</button></div>}
      {indexNotice && <div className="update-bar" role="status"><span>{indexNotice}</span><button className="text-btn" onClick={() => setIndexNotice(null)}>OK</button></div>}
      {pending && <div className="update-bar" role="status">
        <span>{installing === null ? <>Still {pending.version} is ready.</> : <>Downloading Still {pending.version}… {Math.round(installing * 100)}%</>}</span>
        {installing === null && <>
          <button className="text-btn primary" onClick={() => { void askRestart(pending) }}>Restart to update</button>
          <button className="quiet-link" onClick={() => setPending(null)}>Later</button>
        </>}
        {installing !== null && <i className="update-progress" style={{ transform: `scaleX(${installing})` }} />}
      </div>}
    </div>
    {notReady && <div className="intro-cover" />}
    {intro && <Suspense fallback={intro === 'first' ? <div className="intro-cover" /> : null}><Intro preview={intro === 'preview'} notify={notify} onDone={() => {
      setIntro(null); if (!settings.introSeen) update({ introSeen: true })
      const next = afterIntro.current; afterIntro.current = null; next?.()
    }} /></Suspense>}
    {settingsSection && <Suspense fallback={null}><SettingsView section={settingsSection} onSection={setSettingsSection} onClose={() => setSettingsSection(null)} notify={notify} /></Suspense>}
    {question && <TrustQuestion key={(question.workspace.remote ?? '') + '|' + question.workspace.root} workspace={question.workspace} check={question.check} onClose={() => setQuestion(null)}
      onAnswer={answer => {
        const { workspace, options } = question
        setQuestion(null)
        void trust.answer(workspace, answer.trusted, answer.parent).then(() => setView({ kind: 'workspace', workspace, options, trusted: answer.trusted })).catch(notify.fail)
      }} />}
    {logins[0] && (logins[0].key
      ? <ServerKeyDialog key={logins[0].request} {...logins[0].key} onAnswer={connect => answerLogin(connect ? 'yes' : null)} />
      : <LoginPrompt key={logins[0].request} host={logins[0].host} prompt={logins[0].prompt} kind={logins[0].kind} retry={logins[0].retry} kept={logins[0].kept} onAnswer={answerLogin} />)}
    {asking && <PasswordDialog host={asking.host} retry={asking.retry} onAnswer={value => { asking.answer(value); setAsking(null) }} />}
    {restarting && pending && <RestartQuestion version={pending.version} work={restarting} onClose={() => setRestarting(null)}
      onLater={() => { setRestarting(null); setPending(null) }} onRestart={save => { setRestarting(null); void updateNow(pending, restarting, save) }} />}
    <Toasts />
    <Announcer />
  </SettingsContext.Provider>
}
