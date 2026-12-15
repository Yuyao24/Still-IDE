// The first-run introduction: a split screen in two tones, the left half always the reverse of the
// theme (ink on paper becomes paper on ink), so choosing light or dark flips both halves. On the left,
// Still's mark with its satellites in orbit: the bright square steps one corner of the inner square for
// each setup step, tracing the square as it goes (a full circle when you're done), while the grey one
// keeps circling the frame. Both leave a short trail, each step sends out a ring, and the whole mark
// tilts a little toward the pointer. On the right, five short steps: profile, import, appearance,
// editor and Git. Everything is optional and can be changed in Settings.
import { useEffect, useRef, useState } from 'react'
import { useSettings } from './settings'
import { presets, resolve } from './themes'
import { desktop } from './bridge'
import { importSettingsFile } from './settingsFile'
import { GithubAccount } from './SettingsView'

// The dark satellite: one corner of the middle square per step, ending where it started.
const STEPPED: [number, number][] = [[227, 73], [227, 227], [73, 227], [73, 73], [227, 73]]
// The grey one: around the outer frame, pausing at each corner and midpoint.
const AROUND: [number, number][] = [[0, 190], [0, 300], [150, 300], [300, 300], [300, 150], [300, 0], [150, 0], [0, 0], [0, 110]]
const STEPS = ['Profile', 'Import', 'Appearance', 'Editor', 'Git'] as const
const THEMES = { light: ['still-light', 'github-light', 'catppuccin-latte'], dark: ['still-dark', 'one-dark', 'nord'] }
// Ghost copies behind each satellite, each a little later along the same eased path: the trail.
const TRAIL = [0, 1, 2, 3, 4, 5]

export default function Intro({ onDone, preview, notify }: { onDone: () => void; preview?: boolean; notify: (message: unknown) => void }) {
  const { settings, update } = useSettings()
  const [step, setStep] = useState(0)
  const [reached, setReached] = useState(0)
  const [lap, setLap] = useState(0)
  const [leaving, setLeaving] = useState(false)
  const [imported, setImported] = useState<string>('')
  useEffect(() => { const timer = setInterval(() => setLap(value => value + 1), 3200); return () => clearInterval(timer) }, [])
  const go = (next: number) => { const to = Math.max(0, Math.min(STEPS.length - 1, next)); setStep(to); setReached(value => Math.max(value, to)) }
  const finish = () => {
    setLeaving(true)
    setTimeout(onDone, document.documentElement.classList.contains('reduce-motion') ? 0 : 420)
  }
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); finish() }
    }
    addEventListener('keydown', key, true)
    return () => removeEventListener('keydown', key, true)
  })
  const name = settings.userName.trim()
  const left = STEPS.length - 1 - step
  const [bx, by] = STEPPED[step]
  const [gx, gy] = AROUND[lap % AROUND.length]
  const themeFor = (id: string) => presets.find(theme => theme.id === id)
  // Light, dark or the system's choice. Picking a theme also makes it that mode's theme, so switching
  // modes later (here or in Settings) comes back to it.
  const mode: 'light' | 'dark' | 'system' = settings.followSystem ? 'system' : themeFor(settings.theme)?.kind === 'dark' ? 'dark' : 'light'
  const setMode = (to: typeof mode) => update(to === 'system' ? { followSystem: true } : { followSystem: false, theme: to === 'dark' ? settings.darkTheme : settings.lightTheme })
  const pickTheme = (id: string) => {
    const theme = themeFor(id)
    if (!theme) return
    const forKind = theme.kind === 'dark' ? { darkTheme: id } : { lightTheme: id }
    update(settings.followSystem ? forKind : { ...forKind, theme: id })
  }
  const isPicked = (id: string) => settings.followSystem ? id === settings.lightTheme || id === settings.darkTheme : settings.theme === id
  const shownThemes = mode === 'system' ? [...THEMES.light, ...THEMES.dark] : THEMES[mode]
  // The mark leans a little toward the pointer.
  const side = useRef<HTMLElement>(null)
  const tilt = (event: React.PointerEvent) => {
    const box = side.current?.getBoundingClientRect()
    if (!box) return
    side.current!.style.setProperty('--tilt-x', ((event.clientY - box.top) / box.height - 0.5) * -14 + 'deg')
    side.current!.style.setProperty('--tilt-y', ((event.clientX - box.left) / box.width - 0.5) * 14 + 'deg')
  }

  return <div className={'intro' + (leaving ? ' is-leaving' : '')} role="dialog" aria-modal="true" aria-label="Welcome to Still">
    <aside className="intro-side" ref={side} onPointerMove={tilt} onPointerLeave={() => { side.current?.style.removeProperty('--tilt-x'); side.current?.style.removeProperty('--tilt-y') }}>
      <div className="intro-brand">still{preview && <span className="intro-preview">Preview: in the release this shows once, at first startup</span>}</div>
      <div className={'intro-orbit' + (left === 0 ? ' is-full' : '')} aria-hidden="true">
        <i className="intro-frame" />
        <i className="intro-middle" />
        {/* The part of the inner square the bright satellite has travelled so far. */}
        <svg className="intro-trace" viewBox="0 0 300 300"><path d="M225.5 74.5 L225.5 225.5 L74.5 225.5 L74.5 74.5 Z" pathLength={4} style={{ strokeDashoffset: 4 - step }} /></svg>
        <i className="intro-core" />
        <i key={'ring' + step} className="intro-ring" style={{ left: bx, top: by }} />
        {TRAIL.map(index => <i key={'g' + index} className={'intro-sat is-grey' + (index ? ' is-ghost' : ' is-lead')} style={{ left: gx, top: gy, transitionDelay: index * 45 + 'ms', opacity: index ? 0.42 - index * 0.07 : 1, scale: String(1 - index * 0.09), zIndex: 10 - index }} />)}
        {TRAIL.map(index => <i key={'b' + index} className={'intro-sat is-bright' + (index ? ' is-ghost' : ' is-lead')} style={{ left: bx, top: by, transitionDelay: index * 40 + 'ms', opacity: index ? 0.5 - index * 0.08 : 1, scale: String(1 - index * 0.08), zIndex: 20 - index }} />)}
      </div>
      <div className="intro-hello">
        <b>{name ? 'Hi, ' + name + '.' : 'Welcome to Still.'}</b>
        <span>{left === 0 ? 'Full circle. Ready when you are.' : left + (left === 1 ? ' corner' : ' corners') + ' to go'}</span>
      </div>
    </aside>

    <div className="intro-main">
      <nav className="intro-steps" aria-label="Setup steps">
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
            <input className="field field-lg" value={settings.userName} onChange={event => update({ userName: event.target.value })} placeholder="Optional: Home greets you by it" autoFocus spellCheck={false}
              onKeyDown={event => { if (event.key === 'Enter') go(1) }} />
          </label>
        </>}

        {step === 1 && <>
          <h1>Import settings</h1>
          <p>Bring your settings, themes, snippets and shortcuts from another computer. Export them there from Settings → Projects → Settings file.</p>
          <div className="intro-options">
            <button className="intro-option" disabled={!desktop} onClick={() => {
              void importSettingsFile(settings, update).then(count => { if (count !== null) setImported('Imported ' + count + ' settings.') }).catch(notify)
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

        {step === 3 && <>
          <h1>Editor</h1>
          <p>Key bindings and the size of code.</p>
          <span className="intro-label">Key bindings</span>
          <Choice value={settings.editorKeymap} onChange={value => update({ editorKeymap: value })} options={[['default', 'Standard'], ['vim', 'Vim'], ['emacs', 'Emacs']]} />
          <span className="intro-label">Code size · {settings.editorFontSize}px</span>
          <input type="range" min={11} max={20} value={settings.editorFontSize} onChange={event => update({ editorFontSize: Number(event.target.value) })} aria-label="Code size" className="intro-range" />
          <pre className="intro-sample" style={{ fontSize: settings.editorFontSize }}><span style={{ color: 'var(--keyword)' }}>def</span> <span style={{ color: 'var(--function)' }}>orbit</span>(still):{'\n'}    <span style={{ color: 'var(--keyword)' }}>return</span> <span style={{ color: 'var(--string)' }}>'calm'</span></pre>
        </>}

        {step === 4 && <>
          <h1>Git</h1>
          <p>Sign in so commits show up as yours on GitHub and pushes don’t ask for a password. You can skip this and do it later in Settings → Git and GitHub.</p>
          <div className="intro-git">{desktop ? <GithubAccount /> : <p className="help">Signing in is available in the Still desktop app.</p>}</div>
        </>}
      </div>

      <footer className="intro-foot">
        {step > 0 ? <button className="quiet-link" onClick={() => go(step - 1)}>Back</button> : <button className="quiet-link" onClick={finish}>Skip setup</button>}
        <button className="paper-btn primary" onClick={() => step === STEPS.length - 1 ? finish() : go(step + 1)}>{step === STEPS.length - 1 ? 'Open Still' : 'Continue'}</button>
      </footer>
    </div>
  </div>
}

function Choice<T extends string>({ value, options, onChange }: { value: T; options: [T, string][]; onChange: (value: T) => void }) {
  return <div className="intro-choice" role="radiogroup">
    {options.map(([id, label]) => <button key={id} role="radio" aria-checked={value === id} className={value === id ? 'is-picked' : ''} onClick={() => onChange(id)}>{label}</button>)}
  </div>
}
