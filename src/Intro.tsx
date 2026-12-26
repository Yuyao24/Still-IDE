// The first-run introduction. It opens with a small [still] and then the welcome page (the whole window: Still's
// icon, the greeting and Get started). From there the setup slides in from the right while the icon and the
// greeting move to their places on the left: six short steps joined by a line that fills as you go (profile,
// import, projects folder, appearance, editor and Git), with the icon's squares moving on at each one (IntroMark.tsx).
// Everything is optional and can be changed in Settings.
import { useEffect, useRef, useState } from 'react'
import { FolderOpen } from 'lucide-react'
import { useSettings } from './settings'
import { fadeTheme, presets, resolve } from './themes'
import { desktop, home, pickFolder } from './bridge'
import { importSettingsFile } from './settingsFile'
import { GithubAccount } from './SettingsView'
import IntroMark from './IntroMark'
import { Icon } from './ui'
import type { Notify } from './notices'

const STEPS = ['Profile', 'Import', 'Projects', 'Appearance', 'Editor', 'Git'] as const
const THEMES = { light: ['still-light', 'github-light', 'catppuccin-latte'], dark: ['still-dark', 'one-dark', 'nord'] }

export default function Intro({ onDone, preview, notify }: { onDone: () => void; preview?: boolean; notify: Notify }) {
  const { settings, update } = useSettings()
  const [welcome, setWelcome] = useState(true)
  const page = useRef<HTMLDivElement>(null)
  const main = useRef<HTMLDivElement>(null)
  // The keyboard belongs to the introduction, and to the first step's field once the setup comes.
  useEffect(() => { (welcome ? page.current : main.current?.querySelector('input'))?.focus({ preventScroll: true }) }, [welcome])
  const [step, setStep] = useState(0)
  const [reached, setReached] = useState(0)
  const [leaving, setLeaving] = useState(false)
  const [imported, setImported] = useState<string>('')
  // The projects folder: the one in use, or a suggestion. It is only made and saved by Continue on its step.
  const [folder, setFolder] = useState('')
  const [folders, setFolders] = useState<number | null | undefined>() // in it; null: it doesn't exist yet
  const [folderError, setFolderError] = useState('')
  const [saving, setSaving] = useState(false)
  useEffect(() => { void home.state().then(state => setFolder(value => value || (state.projectsRoot ?? state.suggestedRoot))).catch(() => {}) }, [])
  useEffect(() => {
    setFolders(undefined)
    if (!folder || !desktop) return
    let live = true
    void home.countFolders(folder).then(count => { if (live) setFolders(count) }).catch(() => {})
    return () => { live = false }
  }, [folder])
  async function changeFolder() {
    try { const path = await pickFolder('Choose your projects folder'); if (path) { setFolder(path); setFolderError('') } }
    catch (error) { setFolderError(String(error)) }
  }
  async function saveFolder() {
    if (!desktop || !folder) { go(step + 1); return }
    setSaving(true); setFolderError('')
    try { setFolder(await home.setRoot(folder)); go(step + 1) }
    catch (error) { setFolderError(String(error)) }
    finally { setSaving(false) }
  }
  const go = (next: number) => { const to = Math.max(0, Math.min(STEPS.length - 1, next)); setStep(to); setReached(value => Math.max(value, to)) }
  const finish = () => {
    setLeaving(true)
    setTimeout(onDone, document.documentElement.classList.contains('reduce-motion') ? 0 : 420)
  }
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (welcome && event.key === 'Enter' && !event.repeat) { event.preventDefault(); event.stopPropagation(); setWelcome(false); return }
      if (event.key !== 'Escape') return
      event.preventDefault(); event.stopPropagation()
      if (!welcome) finish() // the setup is what can be skipped
    }
    addEventListener('keydown', key, true)
    return () => removeEventListener('keydown', key, true)
  })
  const name = settings.userName.trim()
  const left = STEPS.length - 1 - step
  const themeFor = (id: string) => presets.find(theme => theme.id === id)
  // Light, dark or the system's choice. Picking a theme also makes it that mode's theme, so switching
  // modes later (here or in Settings) comes back to it.
  const mode: 'light' | 'dark' | 'system' = settings.followSystem ? 'system' : themeFor(settings.theme)?.kind === 'dark' ? 'dark' : 'light'
  // The whole window fades at once, so nothing changes sooner or later than the rest.
  const setMode = (to: typeof mode) => { if (to !== mode) fadeTheme(() => update(to === 'system' ? { followSystem: true } : { followSystem: false, theme: to === 'dark' ? settings.darkTheme : settings.lightTheme })) }
  const pickTheme = (id: string) => {
    const theme = themeFor(id)
    if (!theme) return
    const forKind = theme.kind === 'dark' ? { darkTheme: id } : { lightTheme: id }
    if (!isPicked(id)) fadeTheme(() => update(settings.followSystem ? forKind : { ...forKind, theme: id }))
  }
  const isPicked = (id: string) => settings.followSystem ? id === settings.lightTheme || id === settings.darkTheme : settings.theme === id
  const shownThemes = mode === 'system' ? [...THEMES.light, ...THEMES.dark] : THEMES[mode]

  return <div ref={page} tabIndex={-1} className={'intro' + (welcome ? ' is-welcome' : '') + (preview ? ' is-preview' : '') + (leaving ? ' is-leaving' : '')} role="dialog" aria-modal="true" aria-label="Welcome to Still">
    <aside className="intro-side">
      <IntroMark step={step} />
      {preview && <span className="intro-preview">Preview: in the release this shows once, at first startup</span>}
      <b className="intro-title">{!welcome && name ? 'Hi, ' + name + '.' : 'Welcome to Still.'}</b>
      <span className="intro-left" aria-hidden={welcome}>{left === 0 ? 'Full circle. Ready when you are.' : left + (left === 1 ? ' corner' : ' corners') + ' to go'}</span>
      <div className="intro-start" inert={!welcome}>
        <p>Quiet on the surface.</p>
        <button className="paper-btn primary" onClick={() => setWelcome(false)}>Get started</button>
      </div>
      <span className="intro-word" aria-hidden="true"><span className="brand-word"><i>[</i>still<i>]</i></span></span>
    </aside>

    <div className="intro-main" ref={main} inert={welcome}>
      <nav className="intro-steps" aria-label="Setup steps" style={{ '--progress': step / (STEPS.length - 1), '--steps': STEPS.length } as React.CSSProperties}>
        {STEPS.map((label, index) => <button key={label} className={(index === step ? 'is-current' : '') + (index <= reached ? ' is-reached' : '')} aria-current={index === step ? 'step' : undefined} onClick={() => go(index)}>
          <i />{label}
        </button>)}
      </nav>

      <div className="intro-body" key={step}>
        <span className="intro-count">Step {step + 1} of {STEPS.length}</span>

        {step === 0 && <>
          <h1>Profile</h1>
          <p>Everything here is optional and stays on this computer.</p>
          <label className="intro-field">Your name
            <input className="field field-lg" value={settings.userName} onChange={event => update({ userName: event.target.value })} placeholder="Optional: Home greets you by it" autoFocus={!welcome} spellCheck={false}
              onKeyDown={event => { if (event.key === 'Enter') go(1) }} />
          </label>
        </>}

        {step === 1 && <>
          <h1>Import settings</h1>
          <p>Bring your settings, themes, snippets and shortcuts from another computer. Export them there from Settings → Projects → Settings file.</p>
          <div className="intro-options">
            <button className="intro-option" disabled={!desktop} onClick={() => {
              void importSettingsFile(update).then(message => { if (message) setImported(message) }).catch(notify.fail)
            }}>
              <span><b>Import a Still settings file…</b><small>{desktop ? 'still-settings.json' : 'Available in the Still desktop app'}</small></span>
            </button>
            <button className="intro-option" onClick={() => go(2)}>
              <span><b>Start fresh</b><small>Still’s defaults; change anything later in Settings</small></span>
            </button>
          </div>
          {imported && <p className="form-notice" role="status">{imported}</p>}
        </>}

        {step === 2 && <>
          <h1>Projects folder</h1>
          <p>Still puts new and cloned projects in one folder, and shows every folder inside it on Home. You can still keep single projects anywhere else.</p>
          <span className="intro-label intro-label-first">Where do you keep your projects?</span>
          <div className="path-box intro-folder">
            <Icon glyph={FolderOpen} size={14} /><span className="truncate flex-1" title={folder}>{folder}</span>
            <button className="text-btn" disabled={!desktop || saving} onClick={() => { void changeFolder() }}>Change…</button>
          </div>
          {folderError ? <p className="form-error intro-note" role="alert">{folderError}</p> : <p className="intro-note" role="status">
            {!desktop ? 'Choosing a folder is available in the Still desktop app.'
              : folders === null ? 'This folder doesn’t exist yet. Still makes it when you continue.'
                : folders ? (folders === 1 ? '1 folder is already in it. It' : folders + ' folders are already in it. They') + ' will show on Home as ' + (folders === 1 ? 'a project.' : 'projects.') : ''}
          </p>}
        </>}

        {step === 3 && <>
          <h1>Appearance</h1>
          <p>Light or dark, a theme and how roomy the interface is. Settings → Appearance has more themes and lets you make your own.</p>
          <span className="intro-label intro-label-first">Mode</span>
          <Choice value={mode} onChange={setMode} options={[['light', 'Light'], ['dark', 'Dark'], ['system', 'Match the system']]} />
          <span className="intro-label">Theme</span>
          <div className="intro-themes">
            {shownThemes.map(id => { const theme = themeFor(id); if (!theme) return null; const c = resolve(theme).colors
              return <button key={id} className={'intro-theme' + (isPicked(id) ? ' is-picked' : '')} style={{ background: c.editor, color: c.ink }} onClick={() => pickTheme(id)} aria-pressed={isPicked(id)}>
                <span className="intro-theme-lines"><i style={{ background: c.keyword, width: 54 }} /><i style={{ background: c.ink, width: 80, opacity: .55 }} /><i style={{ background: c.string, width: 38 }} /></span>
                <span className="intro-theme-name">{theme.name}</span>
              </button> })}
          </div>
          <span className="intro-label">Density</span>
          <Choice value={settings.density} onChange={value => update({ density: value })} options={[['compact', 'Compact'], ['comfortable', 'Comfortable'], ['roomy', 'Roomy']]} />
        </>}

        {step === 4 && <>
          <h1>Editor</h1>
          <p>Key bindings and the size of code.</p>
          <span className="intro-label">Key bindings</span>
          <Choice value={settings.editorKeymap} onChange={value => update({ editorKeymap: value })} options={[['default', 'Standard'], ['vim', 'Vim'], ['emacs', 'Emacs']]} />
          <span className="intro-label">Code size · {settings.editorFontSize}px</span>
          <input type="range" min={11} max={20} value={settings.editorFontSize} onChange={event => update({ editorFontSize: Number(event.target.value) })} aria-label="Code size" className="intro-range" />
          <pre className="intro-sample" style={{ fontSize: settings.editorFontSize }}><span style={{ color: 'var(--keyword)' }}>def</span> <span style={{ color: 'var(--function)' }}>orbit</span>(still):{'\n'}    <span style={{ color: 'var(--keyword)' }}>return</span> <span style={{ color: 'var(--string)' }}>'calm'</span></pre>
        </>}

        {step === 5 && <>
          <h1>Git</h1>
          <p>Sign in so commits show up as yours on GitHub and pushes don’t ask for a password. You can skip this and do it later in Settings → Git and GitHub.</p>
          <div className="intro-git">{desktop ? <GithubAccount /> : <p className="help">Signing in is available in the Still desktop app.</p>}</div>
        </>}
      </div>

      <footer className="intro-foot">
        {step > 0 ? <button className="quiet-link" onClick={() => go(step - 1)}>Back</button> : <button className="quiet-link" onClick={finish}>Skip setup</button>}
        <span className="intro-next">
          {STEPS[step] === 'Projects' && <button className="quiet-link" disabled={saving} onClick={() => go(step + 1)}>Skip this step</button>}
          <button className="paper-btn primary" disabled={saving} onClick={() => step === STEPS.length - 1 ? finish() : STEPS[step] === 'Projects' ? void saveFolder() : go(step + 1)}>{step === STEPS.length - 1 ? 'Open Still' : 'Continue'}</button>
        </span>
      </footer>
    </div>
  </div>
}

function Choice<T extends string>({ value, options, onChange }: { value: T; options: [T, string][]; onChange: (value: T) => void }) {
  return <div className="intro-choice" role="radiogroup">
    {options.map(([id, label]) => <button key={id} role="radio" aria-checked={value === id} className={value === id ? 'is-picked' : ''} onClick={() => onChange(id)}>{label}</button>)}
  </div>
}
