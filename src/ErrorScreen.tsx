// An error screen instead of a blank window. A failure in one panel stays in that panel.
import { Component, type ErrorInfo, type ReactNode, useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { clipboard, desktop, home } from './bridge'
import { crash, describe, reloadInto } from './crash'
import { repairSettings } from './settings'
import type { BadSetting } from './settingsCheck'
import { StillMark } from './Mark'
import { TitleBar } from './TitleBar'

const reportPage = 'https://github.com/Yuyao24/Still-IDE/issues/new'

const systems: Record<string, string> = { windows: 'Windows', macos: 'macOS', linux: 'Linux' }
/** "Still 0.9.47 · Windows", or '' outside the desktop app. */
function useVersion() {
  const [version, setVersion] = useState('')
  useEffect(() => { if (desktop) void home.paths().then(paths => setVersion('Still ' + paths.version + ' · ' + (systems[paths.platform] ?? paths.platform)), () => {}) }, [])
  return version
}

function CopyDetails({ text, onError }: { text: string; onError?: (error: unknown) => void }) {
  const [copied, setCopied] = useState(false)
  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => setCopied(false), 2000)
    return () => clearTimeout(timer)
  }, [copied])
  return <button type="button" className="text-btn" onClick={() => { void clipboard.write(text).then(() => setCopied(true)).catch(onError ?? (() => {})) }}>{copied ? 'Copied' : 'Copy details'}</button>
}

function Screen({ title, children }: { title: string; children: (failed: (error: unknown) => void) => ReactNode }) {
  const [problem, setProblem] = useState('')
  const failed = (error: unknown) => setProblem(error instanceof Error ? error.message : String(error))
  const heading = useRef<HTMLHeadingElement>(null)
  useEffect(() => { heading.current?.focus() }, [])
  return <div className="app home-app">
    <TitleBar onError={failed} left={<span className="brand"><StillMark /><span className="brand-word" aria-label="Still"><i aria-hidden="true">[</i>still<i aria-hidden="true">]</i></span></span>} />
    <main className="error-screen"><div className="error-inner" role="alert">
      <h1 ref={heading} tabIndex={-1}>{title}</h1>
      {children(failed)}
      {problem && <p className="error-problem">{problem}</p>}
    </div></main>
  </div>
}

const openSettingsFile = (failed: (error: unknown) => void) => <button type="button" onClick={() => { void invoke('settings_open_file').catch(failed) }}><span>Open the settings file</span></button>

/** The whole window failed. */
function WindowError({ error, stack }: { error: unknown; stack: string }) {
  const version = useVersion()
  // Edits are kept as soon as the window fails; a reload waits for that.
  const [keeping] = useState(() => {
    const { keepEdits } = crash
    return keepEdits ? keepEdits().catch(() => null) : Promise.resolve([] as string[])
  })
  const [lost, setLost] = useState<string[] | null>([])
  useEffect(() => { void keeping.then(setLost) }, [keeping])
  const leave = (toProject: boolean) => {
    // The settings file may have been edited from here. None of this may keep the window from reloading.
    const ready = keeping.then(() => Promise.allSettled([crash.stopJob?.(), desktop ? invoke('settings_reload') : null]))
    void Promise.race([ready, new Promise(resolve => setTimeout(resolve, 4000))]).then(() => reloadInto(toProject ? crash.workspace : null))
  }
  const summary = describe(error, stack) + (version ? '\n' + version : '')
  const trace = error instanceof Error && error.stack ? '\n\n' + error.stack : ''
  return <Screen title="Still ran into a problem">{failed => <>
    <p>This window stopped working. Your saved files weren’t touched, and {lost === null ? 'Still couldn’t keep your unsaved edits.'
      : lost.length ? 'unsaved edits come back when you reload, except in ' + lost.join(', ') + '.' : 'unsaved edits come back when you reload.'}</p>
    <div className="error-actions">
      <button type="button" className="text-btn primary" onClick={() => leave(true)}>Reload Still</button>
      <CopyDetails text={summary + trace + '\n\n' + stack.trim()} onError={failed} />
    </div>
    <div className="empty-keys">
      <button type="button" onClick={() => leave(false)}><span>Open Home instead</span></button>
      {desktop && openSettingsFile(failed)}
      <button type="button" onClick={() => { if (desktop) void invoke('open_external', { url: reportPage }).catch(failed); else window.open(reportPage, '_blank', 'noopener') }}><span>Report this problem</span></button>
    </div>
    <pre>{summary}</pre>
  </>}</Screen>
}

/** A stored setting Still can't work with: it changes only when the person says so. */
export function SettingError({ bad, reset }: { bad: BadSetting[]; reset: string[] }) {
  const version = useVersion()
  const message = bad.map(item => item.message).join(' ')
  const repair = (which: 'bad' | 'all', failed: (error: unknown) => void) => { void repairSettings(which).then(() => location.reload()).catch(failed) }
  return <Screen title="A setting stopped Still from opening">{failed => <>
    <p>{message} {reset.length ? 'Still can’t use the value of ' + reset.join(', ') + ' either, so ' + (reset.length === 1 ? 'it goes back to its default' : 'they go back to their defaults') + ' too.' : 'Nothing else in your settings changes.'}</p>
    <div className="error-actions">
      <button type="button" className="text-btn primary" onClick={() => repair('bad', failed)}>{bad.length === 1 ? bad[0].fix : 'Use the defaults'} and reload</button>
      <CopyDetails text={message + (version ? '\n' + version : '')} onError={failed} />
    </div>
    <div className="empty-keys">
      {desktop && openSettingsFile(failed)}
      <button type="button" onClick={() => { if (confirm('Put every setting back to its default? Your own themes, snippets and shortcuts are removed too. This can’t be undone.')) repair('all', failed) }}><span>Put every setting back to its default</span></button>
    </div>
  </>}</Screen>
}

type Failure = { error: unknown; stack: string }

export class WindowBoundary extends Component<{ children: ReactNode }, { failure: Failure | null }> {
  state = { failure: null as Failure | null }
  static getDerivedStateFromError(error: unknown) { return { failure: { error, stack: '' } } }
  componentDidCatch(error: unknown, info: ErrorInfo) { this.setState({ failure: { error, stack: info.componentStack ?? '' } }) }
  render() {
    const { failure } = this.state
    return failure ? <WindowError error={failure.error} stack={failure.stack} /> : this.props.children
  }
}

/** Around one panel: the rest of the window keeps working. `hidden`: mounted, but not the one shown. */
export class PanelBoundary extends Component<{ name: string; hidden?: boolean; children: ReactNode }, { failure: Failure | null }> {
  state = { failure: null as Failure | null }
  static getDerivedStateFromError(error: unknown) { return { failure: { error, stack: '' } } }
  componentDidCatch(error: unknown, info: ErrorInfo) { this.setState({ failure: { error, stack: info.componentStack ?? '' } }) }
  render() {
    const { failure } = this.state
    if (!failure) return this.props.children
    if (this.props.hidden) return null
    return <div className="panel-error" role="alert">
      <h3>The {this.props.name} panel stopped working</h3>
      <p>Everything else is fine. You can keep editing and saving.</p>
      <div className="error-actions">
        <button type="button" className="text-btn primary" onClick={() => this.setState({ failure: null })}>Try again</button>
        <CopyDetails text={describe(failure.error, failure.stack) + '\n\n' + failure.stack.trim()} />
      </div>
    </div>
  }
}
