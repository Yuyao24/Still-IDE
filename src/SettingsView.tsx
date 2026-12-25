import { invoke } from '@tauri-apps/api/core'
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import {
  Check, Code2, Copy, GitBranch, FileDown, FolderOpen, FolderSearch, Import, Info, Keyboard, Palette, Pencil, Plus, Search, Server, SquareTerminal, Trash2, X, Sparkles , AlignLeft, RotateCcw } from 'lucide-react'
import { type AppPaths, clipboard, type PlanItem, type ProtectedStatus, type ShellOption, type SshOverview, desktop, editorSupport, home, hostLabel, launcher, mod, pickFolder, protectedCopies, ssh } from './bridge'
import { open, save } from '@tauri-apps/plugin-dialog'
import { createPortal } from 'react-dom'
import { listen } from '@tauri-apps/api/event'
import { blankHost, HostDialog } from './Remote'
import { type Settings, editorFonts, syntaxIdFor, useSettings } from './settings'
import { bindings, comboOf, describeCombo, keyActions, keyPresets, type KeyPreset } from './keymap'
import { findUpdate } from './updates'
import { exportSettingsFile, importSettingsFile } from './settingsFile'
import { type Signing, describeSigning } from './signingStatus'
import { type CompatibleProvider, type GithubModel, claudeModels, compatModels, compatible, githubFallbackModels, githubModels, isCompatible, keys, ollamaModels } from './ai'
import { type Theme, type ThemeColors, editableColors, exportTheme, isHex, parseTheme, presets, resolve } from './themes'
import { Icon, IconButton, Modal, SecretInput, Segmented, Toggle, useExitAnimation } from './ui'
import { TrustedFolders } from './Trust'

export type SettingsSection = 'appearance' | 'editor' | 'formatting' | 'ai' | 'terminal' | 'git' | 'projects' | 'remote' | 'shortcuts' | 'about'

/** A failed key save or removal, said as such (never as saved). */
const keyError = (error: unknown) => error instanceof Error ? error.message : String(error)
const notSaved = (error: unknown) => 'Not saved: ' + keyError(error) + ' Paste the key again to retry.'
const notRemoved = (error: unknown) => 'Not removed: ' + keyError(error)

/** The sections, in groups (the group name heads them in the side list). */
const sections: { id: SettingsSection; label: string; icon: typeof Palette; group: string }[] = [
  { id: 'appearance', label: 'Appearance', icon: Palette, group: 'Look and feel' },
  { id: 'editor', label: 'Editor', icon: Code2, group: 'Look and feel' },
  { id: 'formatting', label: 'Formatting', icon: AlignLeft, group: 'Look and feel' },
  { id: 'shortcuts', label: 'Shortcuts', icon: Keyboard, group: 'Look and feel' },
  { id: 'git', label: 'Git and GitHub', icon: GitBranch, group: 'Tools' },
  { id: 'ai', label: 'AI', icon: Sparkles, group: 'Tools' },
  { id: 'terminal', label: 'Terminal', icon: SquareTerminal, group: 'Tools' },
  { id: 'projects', label: 'Projects', icon: FolderOpen, group: 'Workspace' },
  { id: 'remote', label: 'Servers', icon: Server, group: 'Workspace' },
  { id: 'about', label: 'About & uninstall', icon: Info, group: 'Still' },
]

export default function SettingsView({ section, onSection, onClose, notify }: {
  section: SettingsSection; onSection: (section: SettingsSection) => void; onClose: () => void; notify: (message: unknown) => void
}) {
  const [query, setQuery] = useState('')
  const body = useRef<HTMLDivElement>(null)
  const backdrop = useRef<HTMLDivElement>(null)
  useExitAnimation(backdrop)
  const [matches, setMatches] = useState<number | null>(null)
  const searchInput = useRef<HTMLInputElement>(null)
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null
    searchInput.current?.focus({ preventScroll: true })
    return () => { if (previous?.isConnected) previous.focus() }
  }, [])
  const term = query.trim().toLowerCase()
  // Links to each group on the page, so a long page (Editor, Appearance) is quick to get around.
  const [jumps, setJumps] = useState<string[]>([])
  useLayoutEffect(() => {
    const root = body.current
    if (!root) return
    const read = () => setJumps([...root.querySelectorAll<HTMLElement>('.settings-group')].map(group => group.querySelector('h3')?.textContent?.trim() || ''))
    read()
    const watcher = new MutationObserver(read)
    watcher.observe(root, { childList: true, subtree: true })
    return () => watcher.disconnect()
  }, [section])
  // Searching shows every section and hides what doesn't match: whole groups when their title
  // matches, otherwise just the matching rows inside them.
  useLayoutEffect(() => {
    const root = body.current
    if (!root) return
    const rows = '.setting-row, .theme-card, .color-field, .form-grid > label, .shortcut-row'
    let count = 0
    root.querySelectorAll<HTMLElement>('[data-search-hidden]').forEach(node => node.removeAttribute('data-search-hidden'))
    if (!term) { setMatches(null); return }
    const words = term.split(/\s+/)
    const hit = (text: string) => { const lower = text.toLowerCase(); return words.every(word => lower.includes(word)) }
    root.querySelectorAll<HTMLElement>('.settings-section').forEach(sectionNode => {
      let visibleGroups = 0
      sectionNode.querySelectorAll<HTMLElement>('.settings-group').forEach(group => {
        const title = group.querySelector('h3')?.textContent ?? ''
        if (hit(title + ' ' + (sectionNode.dataset.label ?? ''))) { visibleGroups++; count += Math.max(1, group.querySelectorAll(rows).length); return }
        let visible = 0
        group.querySelectorAll<HTMLElement>(rows).forEach(row => { if (hit(row.textContent ?? '')) { visible++ } else row.setAttribute('data-search-hidden', '') })
        group.querySelectorAll<HTMLElement>(':scope > p, :scope > .help, .theme-grid > p, .settings-caption, .import-box').forEach(node => node.setAttribute('data-search-hidden', ''))
        if (!visible) group.setAttribute('data-search-hidden', '')
        else { visibleGroups++; count += visible }
      })
      if (!visibleGroups) sectionNode.setAttribute('data-search-hidden', '')
    })
    setMatches(count)
  })
  const shown = term ? sections : sections.filter(item => item.id === section)
  return <div ref={backdrop} className="modal-backdrop settings-backdrop" onMouseDown={event => { if (event.target === event.currentTarget) onClose() }}>
    <section className="settings" role="dialog" aria-modal="true" aria-label="Settings" onKeyDown={event => {
      if (event.key === 'Escape' && !(event.target instanceof HTMLInputElement && event.target.type === 'color')) {
        event.stopPropagation()
        if (query && event.target === searchInput.current) setQuery(''); else onClose()
      }
    }}>
      <nav className="settings-nav" aria-label="Settings sections">
        <label className="settings-search">
          <Icon glyph={Search} size={13} />
          <input ref={searchInput} value={query} onChange={event => setQuery(event.target.value)} placeholder="Search settings" aria-label="Search settings" spellCheck={false} />
          {query && <button type="button" aria-label="Clear search" onClick={() => { setQuery(''); searchInput.current?.focus() }}><Icon glyph={X} size={12} /></button>}
        </label>
        {sections.map((item, index) => <div key={item.id} className="contents">
          {sections[index - 1]?.group !== item.group && <p className="settings-nav-group">{item.group}</p>}
          <button className={!term && section === item.id ? 'is-active' : ''} aria-current={!term && section === item.id ? 'page' : undefined}
            onClick={() => { setQuery(''); onSection(item.id) }}><Icon glyph={item.icon} size={14} />{item.label}</button>
        </div>)}
      </nav>
      <div className="settings-body">
        <header className="settings-head"><h2>{term ? (matches === 0 ? 'No matching settings' : 'Results for “' + query.trim() + '”') : sections.find(item => item.id === section)?.label}</h2><IconButton glyph={X} label="Close settings" onClick={onClose} /></header>
        {!term && jumps.length > 2 && <nav className="settings-jumps" aria-label="On this page">
          {jumps.map((label, index) => <button key={label + index} type="button" onClick={() => {
            const heading = body.current?.querySelectorAll<HTMLElement>('.settings-group')[index]
            heading?.scrollIntoView({ block: 'start', behavior: document.documentElement.classList.contains('reduce-motion') ? 'auto' : 'smooth' })
          }}>{label}</button>)}
        </nav>}
        <div className="settings-scroll" ref={body}>
          {shown.map(item => <div key={item.id} className="settings-section" data-label={item.label}>
            {term && <p className="settings-section-label">{item.label}</p>}
            {item.id === 'appearance' && <Appearance notify={notify} />}
            {item.id === 'editor' && <EditorSettings />}
            {item.id === 'formatting' && <FormattingSettings />}
            {item.id === 'ai' && <AiSettingsView />}
            {item.id === 'terminal' && <TerminalSettings />}
            {item.id === 'git' && <GitSettings />}
            {item.id === 'projects' && <><ProjectSettings notify={notify} /><LaunchSettings notify={notify} /></>}
            {item.id === 'remote' && <ServerSettings notify={notify} />}
            {item.id === 'shortcuts' && <><KeySettings /><Shortcuts /></>}
            {item.id === 'about' && <About notify={notify} />}
          </div>)}
          {term && matches === 0 && <p className="help settings-none">Nothing matches “{query.trim()}”. Try a shorter word, like “font”, “tab” or “theme”.</p>}
        </div>
      </div>
    </section>
  </div>
}

function ThemeSwatch({ theme, active, onClick }: { theme: Theme; active: boolean; onClick: () => void }) {
  const { colors: c } = resolve(theme)
  return <button className={'theme-card' + (active ? ' is-active' : '')} onClick={onClick} aria-pressed={active} title={theme.name}>
    <span className="theme-preview" style={{ background: c.editor, borderColor: c.line }}>
      <span className="theme-preview-side" style={{ background: c.panel, borderColor: c.line }}>
        <i style={{ background: c.accent }} /><i style={{ background: c.muted }} /><i style={{ background: c.muted }} />
      </span>
      <span className="theme-preview-code">
        <i style={{ background: c.keyword, width: '28%' }} /><i style={{ background: c.function, width: '42%' }} />
        <i style={{ background: c.comment, width: '60%' }} />
        <i style={{ background: c.string, width: '36%', marginLeft: 8 }} /><i style={{ background: c.number, width: '18%' }} />
        <i style={{ background: c.type, width: '48%' }} />
      </span>
    </span>
    <span className="theme-name">{active && <Icon glyph={Check} size={12} />}{theme.name}</span>
  </button>
}

function Appearance({ notify }: { notify: (message: unknown) => void }) {
  const { settings, theme, update } = useSettings()
  const [importing, setImporting] = useState(false)
  const [importText, setImportText] = useState('')
  const all = [...presets, ...settings.customThemes]
  // A new theme keeps the code colours you had: the previous theme of that kind is pinned as the
  // syntax palette unless one was already chosen ("Match …" under Syntax colours follows the theme again).
  const chooseTheme = (id: string) => {
    const picked = all.find(item => item.id === id)
    if (!picked) return
    const previous = settings.followSystem ? (picked.kind === 'dark' ? settings.darkTheme : settings.lightTheme) : theme.kind === picked.kind ? theme.id : ''
    const key = picked.kind === 'dark' ? 'syntaxDark' as const : 'syntaxLight' as const
    const pin = !syntaxIdFor(settings, picked.kind) && previous && previous !== id ? { [key]: previous } : {}
    if (settings.followSystem) update({ ...(picked.kind === 'dark' ? { darkTheme: id } : { lightTheme: id }), ...pin })
    else update({ theme: id, ...pin })
  }
  const activeId = theme.id
  const syntaxId = syntaxIdFor(settings, theme.kind)
  const syntaxKey = theme.kind === 'dark' ? 'syntaxDark' as const : 'syntaxLight' as const

  // Custom themes. A preset is never changed: editing one carries on in your copy of it ("One Dark (edited)"),
  // made the first time and reused after, so copies don't pile up. Each changed colour can go back to the
  // preset's; an edited copy with nothing left changed is dropped and the preset chosen again.
  const base = theme.custom && theme.basedOn ? all.find(item => item.id === theme.basedOn) : undefined
  const baseColors = base ? resolve(base).colors : null
  const editedName = (preset: Theme) => preset.name + ' (edited)'
  function uniqueName(name: string, except?: string) {
    const taken = new Set(all.filter(item => item.id !== except).map(item => item.name.trim().toLowerCase()))
    if (!taken.has(name.trim().toLowerCase())) return name.trim()
    for (let number = 2; ; number++) if (!taken.has((name.trim() + ' ' + number).toLowerCase())) return name.trim() + ' ' + number
  }
  /** Makes `id` the theme in use (in its light or dark slot when following the system). */
  const themeSlots = (id: string, kind: Theme['kind']) => settings.followSystem ? (kind === 'dark' ? { darkTheme: id } : { lightTheme: id }) : { theme: id }
  function copyOf(source: Theme, name: string): Theme {
    const full = resolve(source).colors
    return {
      ...source, id: 'custom-' + Date.now().toString(36), name: uniqueName(name), custom: true, basedOn: source.custom ? source.basedOn ?? source.id : source.id,
      colors: { ...source.colors, bar: full.bar, selection: full.selection, variable: full.variable, operator: full.operator },
    }
  }
  const changedKeys = (item: Theme) => {
    const from = item.basedOn ? all.find(other => other.id === item.basedOn) : undefined
    if (!from) return []
    const mine = resolve(item).colors, theirs = resolve(from).colors
    return editableColors.filter(color => mine[color.key].toLowerCase() !== theirs[color.key].toLowerCase()).map(color => color.key)
  }
  function editColor(key: keyof ThemeColors, value: string) {
    if (theme.custom) {
      update({ customThemes: settings.customThemes.map(item => item.id === theme.id ? { ...item, colors: { ...item.colors, [key]: value } } : item) })
      return
    }
    const existing = settings.customThemes.find(item => item.basedOn === theme.id && item.name === editedName(theme))
    if (existing) {
      update({ customThemes: settings.customThemes.map(item => item.id === existing.id ? { ...item, colors: { ...item.colors, [key]: value } } : item), ...themeSlots(existing.id, existing.kind) })
      return
    }
    const copy = copyOf(theme, editedName(theme))
    copy.colors = { ...copy.colors, [key]: value }
    update({ customThemes: [...settings.customThemes, copy], ...themeSlots(copy.id, copy.kind) })
  }
  /** Puts colours back to the preset's; an edited copy with nothing left changed goes away. */
  function resetColors(keys: (keyof ThemeColors)[]) {
    if (!theme.custom || !base || !baseColors) return
    const colors = { ...theme.colors }
    for (const key of keys) colors[key] = baseColors[key]
    const next = { ...theme, colors }
    if (next.name === editedName(base) && changedKeys(next).length === 0 && (next.italicComments ?? true) === (base.italicComments ?? true)) { removeCustom(); return }
    update({ customThemes: settings.customThemes.map(item => item.id === theme.id ? next : item) })
  }
  function patchCustom(change: Partial<Theme>) {
    const extra: Partial<Settings> = {}
    // Turning a theme from dark to light (or back) moves it to the matching slot when following the system.
    if (change.kind && change.kind !== theme.kind && settings.followSystem) {
      const fallback = (kind: Theme['kind']) => base && base.kind === kind ? base.id : kind === 'dark' ? 'still-dark' : 'still-light'
      if (change.kind === 'light') Object.assign(extra, { lightTheme: theme.id, ...(settings.darkTheme === theme.id ? { darkTheme: fallback('dark') } : {}) })
      else Object.assign(extra, { darkTheme: theme.id, ...(settings.lightTheme === theme.id ? { lightTheme: fallback('light') } : {}) })
    }
    update({ customThemes: settings.customThemes.map(item => item.id === theme.id ? { ...item, ...change } : item), ...extra })
  }
  function rename(name: string) {
    const tidy = name.trim()
    patchCustom({ name: tidy ? uniqueName(tidy, theme.id) : uniqueName(base ? editedName(base) : 'My theme', theme.id) })
  }
  function duplicate() {
    const copy = copyOf(theme, theme.name + ' copy')
    update({ customThemes: [...settings.customThemes, copy], ...themeSlots(copy.id, copy.kind) })
  }
  function removeCustom() {
    const fallback = (kind: Theme['kind']) => base && base.kind === kind ? base.id : kind === 'dark' ? 'still-dark' : 'still-light'
    update({
      customThemes: settings.customThemes.filter(item => item.id !== theme.id),
      theme: settings.theme === theme.id ? fallback(theme.kind) : settings.theme,
      darkTheme: settings.darkTheme === theme.id ? fallback('dark') : settings.darkTheme,
      lightTheme: settings.lightTheme === theme.id ? fallback('light') : settings.lightTheme,
      ...(settings.syntaxDark === theme.id ? { syntaxDark: '' } : {}), ...(settings.syntaxLight === theme.id ? { syntaxLight: '' } : {}),
    })
  }
  function runImport() {
    try {
      const imported = parseTheme(importText)
      // The same theme imported again is chosen, not added twice.
      const same = settings.customThemes.find(item => item.name === imported.name && item.kind === imported.kind && JSON.stringify(resolve(item).colors) === JSON.stringify(resolve(imported).colors))
      if (same) update({ ...themeSlots(same.id, same.kind) })
      else update({ customThemes: [...settings.customThemes, { ...imported, name: uniqueName(imported.name) }], ...themeSlots(imported.id, imported.kind) })
      setImporting(false); setImportText('')
      notify(same ? 'You already have ' + same.name + '; it is chosen now.' : 'Imported ' + imported.name + '.')
    } catch (error) { notify(error) }
  }
  const changed = theme.custom ? changedKeys(theme) : []
  const resolved = resolve(theme).colors

  return <>
    <section className="settings-group">
      <h3>You</h3>
      <div className="setting-row"><span className="setting-text"><span>Your name</span><small>Home greets you with it: “Good morning, Ada.” Leave it empty for no name.</small></span>
        <input className="field" style={{ width: 200 }} value={settings.userName} onChange={event => update({ userName: event.target.value.slice(0, 40) })} placeholder="Optional" aria-label="Your name" spellCheck={false} /></div>
    </section>
    <section className="settings-group">
      <div className="settings-group-head"><h3>Theme</h3>
        <div className="flex gap-1">
          <button className="text-btn" onClick={() => setImporting(value => !value)}><Icon glyph={Import} size={13} />Import</button>
          <button className="text-btn" onClick={() => { void navigator.clipboard.writeText(exportTheme(theme)).then(() => notify('Copied ' + theme.name + ' as JSON.')) }}><Icon glyph={FileDown} size={13} />Export</button>
        </div>
      </div>
      {importing && <div className="import-box">
        <textarea className="field font-mono" rows={6} value={importText} onChange={event => setImportText(event.target.value)} spellCheck={false}
          placeholder={'{\n  "name": "My theme",\n  "kind": "dark",\n  "colors": { "editor": "#1b1b1d", "accent": "#7aa2c7", … }\n}'} />
        <div className="flex justify-end gap-2 mt-2"><button className="text-btn" onClick={() => setImporting(false)}>Cancel</button><button className="text-btn primary" onClick={runImport} disabled={!importText.trim()}>Import theme</button></div>
      </div>}
      <Toggle label="Match the system appearance" description="Switch between a light and a dark theme with your operating system."
        checked={settings.followSystem} onChange={value => update({ followSystem: value, ...(value ? { [theme.kind === 'dark' ? 'darkTheme' : 'lightTheme']: theme.id } : { theme: theme.id }) })} />
      {settings.followSystem ? <>
        <p className="settings-caption">Dark</p>
        <div className="theme-grid">{all.filter(item => item.kind === 'dark').map(item => <ThemeSwatch key={item.id} theme={item} active={settings.darkTheme === item.id} onClick={() => update({ darkTheme: item.id })} />)}</div>
        <p className="settings-caption">Light</p>
        <div className="theme-grid">{all.filter(item => item.kind === 'light').map(item => <ThemeSwatch key={item.id} theme={item} active={settings.lightTheme === item.id} onClick={() => update({ lightTheme: item.id })} />)}</div>
      </> : <>
        <p className="settings-caption">Dark</p>
        <div className="theme-grid">{all.filter(item => item.kind === 'dark').map(item => <ThemeSwatch key={item.id} theme={item} active={activeId === item.id} onClick={() => chooseTheme(item.id)} />)}</div>
        <p className="settings-caption">Light</p>
        <div className="theme-grid">{all.filter(item => item.kind === 'light').map(item => <ThemeSwatch key={item.id} theme={item} active={activeId === item.id} onClick={() => chooseTheme(item.id)} />)}</div>
      </>}
    </section>

    <section className="settings-group">
      <div className="settings-group-head"><h3>Syntax colours</h3></div>
      <p className="help mb-3">Colour the code with another theme's palette while keeping {theme.name} for everything else. Only {theme.kind} palettes are offered, so code stays readable.</p>
      <div className="theme-grid syntax-grid">
        <SyntaxSwatch label={'Match ' + theme.name} theme={theme} active={!syntaxId || syntaxId === theme.id || !all.some(item => item.id === syntaxId && item.kind === theme.kind)} onClick={() => update({ [syntaxKey]: '', syntaxTheme: '' })} />
        {all.filter(item => item.kind === theme.kind && item.id !== theme.id).map(item => <SyntaxSwatch key={item.id} label={item.name} theme={item} background={resolved.editor} active={syntaxId === item.id} onClick={() => update({ [syntaxKey]: item.id, syntaxTheme: '' })} />)}
      </div>
    </section>

    <section className="settings-group">
      <div className="settings-group-head">
        <h3>Customize {theme.name}</h3>
        <div className="flex gap-1">
          <button className="text-btn" onClick={duplicate}><Icon glyph={Copy} size={13} />Duplicate</button>
          {theme.custom && <button className="text-btn danger" onClick={removeCustom}><Icon glyph={Trash2} size={13} />Delete theme</button>}
        </div>
      </div>
      <p className="help mb-3">{theme.custom
        ? <>{base ? <>Your version of {base.name}{changed.length ? <> · {changed.length} {changed.length === 1 ? 'colour' : 'colours'} changed · <button className="link-btn" onClick={() => resetColors(changed)}>Reset all</button></> : ' · nothing changed yet'}. </> : null}Changes apply at once and are saved with your settings.</>
        : 'Editing a colour carries on in your own copy of this theme (made the first time, reused after); the preset stays as it is.'}</p>
      {theme.custom && <div className="grid grid-cols-[1fr_auto] gap-3 mb-4 items-end">
        <ThemeName key={theme.id} name={theme.name} onRename={rename} />
        <Segmented label="Theme kind" value={theme.kind} onChange={kind => patchCustom({ kind })} options={[{ value: 'dark', label: 'Dark' }, { value: 'light', label: 'Light' }]} />
      </div>}
      {(['Interface', 'Syntax', 'Status'] as const).map(group => <div key={group} className="mb-4">
        <p className="settings-caption">{group}</p>
        <div className="color-grid">
          {editableColors.filter(item => item.group === group).map(item => <ColorField key={item.key} label={item.label} value={resolved[item.key]} onChange={value => editColor(item.key, value)}
            onReset={changed.includes(item.key) && baseColors ? () => resetColors([item.key]) : undefined} resetTo={baseColors?.[item.key]} />)}
        </div>
      </div>)}
      {theme.custom && <Toggle label="Italic comments" checked={theme.italicComments !== false} onChange={value => patchCustom({ italicComments: value })} />}
    </section>

    <section className="settings-group">
      <h3>Text</h3>
      <div className="setting-row"><span className="setting-text"><span>Interface size</span><small>Sidebar, tabs and menus</small></span>
        <Segmented label="Interface size" value={settings.uiFontSize} onChange={value => update({ uiFontSize: value })} options={[12, 13, 14, 15].map(value => ({ value, label: value + 'px' }))} /></div>
      <div className="setting-row"><span className="setting-text"><span>Code font</span><small>Editor and terminal. Fonts other than JetBrains Mono must be installed.</small></span>
        <select className="field w-52" value={settings.editorFont} onChange={event => update({ editorFont: event.target.value })}>
          {editorFonts.map(font => <option key={font.value} value={font.value}>{font.label}</option>)}
          {!editorFonts.some(font => font.value === settings.editorFont) && <option value={settings.editorFont}>{settings.editorFont}</option>}
        </select></div>
      <NumberRow label="Code font size" value={settings.editorFontSize} min={10} max={24} onChange={value => update({ editorFontSize: value })} />
      <NumberRow label="Line height" value={settings.editorLineHeight} min={1.2} max={2.2} step={0.1} onChange={value => update({ editorLineHeight: Math.round(value * 10) / 10 })} />
      <Toggle label="Font ligatures" description="Render => and != as single glyphs in fonts that support them." checked={settings.ligatures} onChange={value => update({ ligatures: value })} />
    </section>

    <section className="settings-group">
      <h3>Layout</h3>
      <div className="setting-row"><span className="setting-text"><span>Density</span><small>How much space the tabs, lists, bars and panels take.</small></span>
        <Segmented label="Density" value={settings.density} onChange={value => update({ density: value })}
          options={[{ value: 'compact', label: 'Compact' }, { value: 'comfortable', label: 'Comfortable' }, { value: 'roomy', label: 'Roomy' }]} /></div>
      <div className="setting-row"><span className="setting-text"><span>Code with the sidebar hidden</span><small>Keep it at the left edge, or move it to the middle of the window.</small></span>
        <Segmented label="Code with the sidebar hidden" value={settings.centerCode ? 'center' : 'left'} onChange={value => update({ centerCode: value === 'center' })}
          options={[{ value: 'left', label: 'Left' }, { value: 'center', label: 'Centred' }]} /></div>
    </section>

    <section className="settings-group">
      <h3>Window</h3>
      <Toggle label="Hide the top bar until the pointer reaches it" description="Gives the editor the whole window. Move the pointer to the top edge to show the bar." checked={settings.autoHideTopBar} onChange={value => update({ autoHideTopBar: value })} />
    </section>

    <section className="settings-group">
      <h3>Motion</h3>
      <Toggle label="Reduce motion" description="Islands, menus and dialogs appear without sliding or fading." checked={settings.reduceMotion} onChange={value => update({ reduceMotion: value })} />

    </section>
  </>
}

function SyntaxSwatch({ theme, label, active, onClick, background }: { theme: Theme; label: string; active: boolean; onClick: () => void; background?: string }) {
  const { colors: c } = resolve(theme)
  const line = (parts: [string, string][]) => <span className="syntax-line">{parts.map(([text, color], index) => <span key={index} style={{ color }}>{text}</span>)}</span>
  return <button className={'theme-card syntax-card' + (active ? ' is-active' : '')} onClick={onClick} aria-pressed={active} title={label}>
    <span className="syntax-preview" style={{ background: background ?? c.editor }}>
      {line([['def ', c.keyword], ['orbit', c.function], ['(', c.operator], ['r', c.variable], [')', c.operator], [':', c.operator]])}
      {line([['  # minutes', c.comment]])}
      {line([['  return ', c.keyword], ['2', c.number], [' * ', c.operator], ['Pi', c.type], ['(', c.operator], ['"km"', c.string], [')', c.operator]])}
    </span>
    <span className="theme-name">{active && <Icon glyph={Check} size={12} />}{label}</span>
  </button>
}

function ColorField({ label, value, onChange, onReset, resetTo }: { label: string; value: string; onChange: (value: string) => void; onReset?: () => void; resetTo?: string }) {
  const [text, setText] = useState(value)
  useEffect(() => setText(value), [value])
  const hex6 = value.length === 4 ? '#' + value.slice(1).split('').map(char => char + char).join('') : value.slice(0, 7)
  return <label className={'color-field' + (onReset ? ' is-changed' : '')}>
    <input type="color" value={hex6} onChange={event => onChange(event.target.value)} aria-label={label} />
    <span className="truncate">{label}</span>
    {onReset && <button type="button" className="color-reset" onClick={event => { event.preventDefault(); onReset() }} title={'Back to ' + (resetTo ?? 'the preset’s colour')} aria-label={'Reset ' + label}><Icon glyph={RotateCcw} size={11} /></button>}
    <input className="color-hex" value={text} spellCheck={false} aria-label={label + ' hex value'}
      onChange={event => { setText(event.target.value); if (isHex(event.target.value)) onChange(event.target.value.toLowerCase()) }}
      onBlur={() => setText(value)} />
  </label>
}

/** A custom theme's name: edited freely, tidied when you leave the field (never empty, never a duplicate). */
function ThemeName({ name, onRename }: { name: string; onRename: (name: string) => void }) {
  const [text, setText] = useState(name)
  useEffect(() => setText(name), [name])
  return <label className="field-label">Name<input className="field mt-1" value={text} onChange={event => setText(event.target.value)}
    onBlur={() => { if (text !== name) onRename(text) }} onKeyDown={event => { if (event.key === 'Enter') (event.target as HTMLInputElement).blur() }} /></label>
}

function NumberRow({ label, value, min, max, step = 1, onChange, description }: { label: string; value: number; min: number; max: number; step?: number; onChange: (value: number) => void; description?: string }) {
  return <div className="setting-row"><span className="setting-text"><span>{label}</span>{description && <small>{description}</small>}</span>
    <span className="stepper">
      <button type="button" onClick={() => onChange(Math.max(min, +(value - step).toFixed(2)))} aria-label={'Decrease ' + label}>−</button>
      <span>{value}</span>
      <button type="button" onClick={() => onChange(Math.min(max, +(value + step).toFixed(2)))} aria-label={'Increase ' + label}>+</button>
    </span>
  </div>
}

function EditorSettings() {
  const { settings, update } = useSettings()
  return <>
    <section className="settings-group">
      <h3>Editing</h3>
      <div className="setting-row"><span className="setting-text"><span>Tab size</span><small>Auto uses 4 spaces for Python, Java, Rust, Go and C, and 2 elsewhere.</small></span>
        <Segmented label="Tab size" value={String(settings.tabSize)} onChange={value => update({ tabSize: value === 'auto' ? 'auto' : Number(value) as 2 | 4 | 8 })}
          options={[{ value: 'auto', label: 'Auto' }, { value: '2', label: '2' }, { value: '4', label: '4' }, { value: '8', label: '8' }]} /></div>
      <Toggle label="Wrap long lines" checked={settings.wordWrap} onChange={value => update({ wordWrap: value })} />
      <Toggle label="Suggest completions while typing" description="Off: press Ctrl+Space to see suggestions. Either way, Tab accepts a suggestion and Enter always starts a new line." checked={settings.autocomplete} onChange={value => update({ autocomplete: value })} />
      <Toggle label="Close brackets and quotes automatically" description="Typing ( [ { or a quote adds the closing one." checked={settings.closeBrackets} onChange={value => update({ closeBrackets: value })} />
      <div className="setting-row"><span className="setting-text"><span>Auto save</span><small>Save after a short pause, or when the editor loses focus.</small></span>
        <Segmented label="Auto save" value={settings.autoSave} onChange={value => update({ autoSave: value })}
          options={[{ value: 'off', label: 'Off' }, { value: 'delay', label: 'After delay' }, { value: 'blur', label: 'On focus change' }]} /></div>
      <Toggle label="Trim trailing spaces when saving" checked={settings.trimOnSave} onChange={value => update({ trimOnSave: value })} />
      <Toggle label="End files with a newline when saving" checked={settings.finalNewline} onChange={value => update({ finalNewline: value })} />
    </section>
    <section className="settings-group">
      <h3>Keys</h3>
      <div className="setting-row"><span className="setting-text"><span>Editor key bindings</span><small>Vim: modes, motions and : commands (the mode shows under the editor). Emacs: Ctrl+F/B/N/P, Ctrl+A/E, kill and yank. Still's own shortcuts keep working where they don't clash.</small></span>
        <Segmented label="Editor key bindings" value={settings.editorKeymap} onChange={value => update({ editorKeymap: value })}
          options={[{ value: 'default', label: 'Standard' }, { value: 'vim', label: 'Vim' }, { value: 'emacs', label: 'Emacs' }]} /></div>
    </section>
    <section className="settings-group">
      <h3>Display</h3>
      <Toggle label="Line numbers" checked={settings.lineNumbers} onChange={value => update({ lineNumbers: value })} />
      <Toggle label="Highlight the current line" checked={settings.highlightLine} onChange={value => update({ highlightLine: value })} />
      <Toggle label="Highlight other uses of the word under the caret" checked={settings.occurrences} onChange={value => update({ occurrences: value })} />
      <Toggle label="Indent guides" description="Thin lines at each indentation level." checked={settings.indentGuides} onChange={value => update({ indentGuides: value })} />
      <Toggle label="Code folding" description="Arrows beside the line numbers fold blocks away." checked={settings.folding} onChange={value => update({ folding: value })} />
      <div className="setting-row"><span className="setting-text"><span>Show whitespace</span></span>
        <Segmented label="Show whitespace" value={settings.whitespace} onChange={value => update({ whitespace: value })}
          options={[{ value: 'none', label: 'None' }, { value: 'trailing', label: 'Trailing' }, { value: 'all', label: 'All' }]} /></div>
      <Toggle label="Scroll past the last line" checked={settings.scrollPastEnd} onChange={value => update({ scrollPastEnd: value })} />
    </section>
    <section className="settings-group">
      <h3>Caret</h3>
      <div className="setting-row"><span className="setting-text"><span>Caret style</span></span>
        <Segmented label="Caret style" value={settings.cursorStyle} onChange={value => update({ cursorStyle: value })}
          options={[{ value: 'line', label: 'Line' }, { value: 'block', label: 'Block' }, { value: 'underline', label: 'Underline' }]} /></div>
      <Toggle label="Blinking caret" checked={settings.cursorBlink} onChange={value => update({ cursorBlink: value })} />
      <Toggle label="Smooth caret" description="The caret glides to its new position instead of jumping." checked={settings.smoothCaret} onChange={value => update({ smoothCaret: value })} />
      <Toggle label="Keep the current line centred in focus mode" description="As you type or move with the keys, the line stays in the middle of the screen. Scroll freely with the mouse; the next arrow key brings the line back." checked={settings.focusCenter} onChange={value => update({ focusCenter: value })} />
    </section>
    <section className="settings-group">
      <h3>Checks</h3>
      <Toggle label="Show errors while typing" description="Underlines syntax errors as you type. Python files are also checked for undefined names (and, with pyflakes installed, unused imports and more)." checked={settings.errors} onChange={value => update({ errors: value })} />
      <Toggle label="Inline hints from language servers" description="Parameter names and inferred types shown faintly in the code, when the language server offers them." checked={settings.inlayHints} onChange={value => update({ inlayHints: value })} />
      <LineGuideSetting />
      <Toggle label="Minimap" description="A small map of the whole file beside the editor; click or drag it to move through the file. Ctrl+Shift+Y shows or hides it." checked={settings.minimap} onChange={value => update({ minimap: value })} />
      <Toggle label="Sticky header" description="The class, function or block you're in stays pinned at the top of the editor once its first line scrolls away. Click a line to go there; right-click it to turn this off." checked={settings.stickyScroll} onChange={value => update({ stickyScroll: value })} />
    </section>
    <section className="settings-group">
      <h3>Writing helpers</h3>
      <Toggle label="Fill in constructors and self" description="Enter after starting a class (class Shop: in Python, class Shop { in Java, JavaScript and C#) adds __init__ or the constructor. Enter after def __init__(self, name): writes self.name = name, and ( after def inside a class adds self. Comments and docstrings close themselves either way." checked={settings.fillConstructors} onChange={value => update({ fillConstructors: value })} />
      <Toggle label="Fill in docstrings and Javadoc" description={'Enter between """ and """ under a function lists its Args and Returns; /** above a method lists @param and @return.'} checked={settings.docTemplates} onChange={value => update({ docTemplates: value })} />
      <Toggle label="Make f-strings as you type" description={'Typing {name} inside a plain Python string adds the f in front.'} checked={settings.autoFString} onChange={value => update({ autoFString: value })} />
      <Toggle label="Update imports when files move" description="Moving or renaming a Python, JavaScript, TypeScript or Java file (or a folder of them) offers to fix the imports that point at it, and Java package lines." checked={settings.updateImports} onChange={value => update({ updateImports: value })} />
      <Toggle label="Spell check" description="Checks comments, docstrings and written strings in code, and the text of Markdown, LaTeX and plain text files. Hover a dotted word for suggestions or Add to dictionary." checked={settings.spellCheck} onChange={value => update({ spellCheck: value })} />
      {settings.spellCheck && <div className="setting-row"><span className="setting-text"><span>English</span><small>UK and US accepts both spellings (colour and color, organise and organize); choose one to flag the other.</small></span>
        <Segmented label="English spelling" value={settings.spellLanguage} onChange={value => update({ spellLanguage: value })} options={[{ value: 'both', label: 'UK and US' }, { value: 'uk', label: 'UK' }, { value: 'us', label: 'US' }]} /></div>}
      {settings.spellWords.length > 0 && <div className="setting-row"><span className="setting-text"><span>Your dictionary</span><small>{settings.spellWords.slice(0, 40).join(', ')}{settings.spellWords.length > 40 ? '…' : ''}</small></span>
        <button className="text-btn" onClick={() => update({ spellWords: [] })}>Clear</button></div>}
      <Toggle label="Continue line comments" description="Enter inside a // or # comment starts the next line as a comment too. Enter on an empty comment line ends it." checked={settings.continueComments} onChange={value => update({ continueComments: value })} />
    </section>
    <section className="settings-group">
      <h3>Language support</h3>
      <Toggle label="Use language servers" description="When Pyright, jdtls, typescript-language-server, rust-analyzer, gopls or clangd is installed, Still uses it for completion, docs on hover, go to definition (F12), find references (Shift+F12), rename (F2) and type errors. Install Pyright below." checked={settings.languageServers} onChange={value => update({ languageServers: value })} />
    </section>
    <section className="settings-group">
      <h3>Formatting and linting</h3>
      <p className="help">Formatting (format on save, Java style, indent widths, quotes) has its own page: Settings → Formatting.</p>
      <Toggle label="Lint Python with ruff" description="When ruff is installed, its warnings (unused imports, likely bugs, style) appear while you type." checked={settings.lintWithRuff} onChange={value => update({ lintWithRuff: value })} />
    </section>
    <ToolSettings />
    <SnippetSettings />
    <section className="settings-group">
      <h3>Files</h3>
      <Toggle label="Confirm before deleting files" description="Local files go to the system trash either way." checked={settings.confirmDelete} onChange={value => update({ confirmDelete: value })} />
    </section>
    <section className="settings-group">
      <h3>Calm</h3>
      <div className="setting-row"><span className="setting-text"><span>Idle screen</span><small>After this long without input, show an excerpt of your code, the time and today's numbers. Any key brings you back.</small></span>
        <Segmented label="Idle screen" value={String(settings.idleMinutes)} onChange={value => update({ idleMinutes: Number(value) })}
          options={[{ value: '0', label: 'Off' }, { value: '2', label: '2 min' }, { value: '5', label: '5 min' }, { value: '10', label: '10 min' }, { value: '20', label: '20 min' }]} /></div>
      <Toggle label="Keep a journal" description="Notes saves, runs and commits on this computer. Shown on Home under Journal." checked={settings.journal} onChange={value => update({ journal: value })} />
    </section>
  </>
}

function ToolSettings() {
  const [tools, setTools] = useState<{ name: string; purpose: string; found: string | null; install: string | null }[] | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [message, setMessage] = useState('')
  const load = () => { if (desktop) void editorSupport.tools(null).then(setTools).catch(() => setTools([])) }
  useEffect(load, [])
  useEffect(() => {
    if (!desktop) return
    const stop = listen<{ id: string; kind: string; code?: number }>('job-output', ({ payload }) => {
      if (!payload.id.startsWith('install-') || payload.kind !== 'exit') return
      setBusy(null); setMessage(payload.code === 0 ? 'Installed. Restart open projects to use it.' : 'The install failed. Check that pip works for your Python.'); load()
    })
    return () => { void stop.then(unlisten => unlisten()) }
  }, [])
  return <section className="settings-group">
    <h3>Tools</h3>
    <p className="help mb-3">Still uses these when they're installed in the project (.venv, node_modules) or on PATH. Python tools install with one click.</p>
    {!desktop && <p className="help">Tools are available in the Still desktop app.</p>}
    {tools?.map(tool => <div key={tool.name} className="setting-row"><span className="setting-text"><span>{tool.name}</span><small>{tool.purpose}{tool.found ? ' · found' : ''}</small></span>
      {tool.found ? <span className="help tool-found" title={tool.found}>Installed</span>
        : tool.install ? <button className="text-btn" disabled={Boolean(busy)} onClick={() => { const id = 'install-' + crypto.randomUUID(); setBusy(tool.name); setMessage('Installing ' + tool.name + '…'); void editorSupport.install(null, id, tool.install!).catch(error => { setBusy(null); setMessage(String(error)) }) }}>{busy === tool.name ? 'Installing…' : 'Install'}</button>
        : <span className="help">Not found</span>}</div>)}
    {message && <p className="help mt-2">{message}</p>}
  </section>
}

function SnippetSettings() {
  const { settings, update } = useSettings()
  const [draft, setDraft] = useState({ prefix: '', language: 'python', description: '', body: '' })
  return <section className="settings-group">
    <h3>Snippets</h3>
    <p className="help mb-3">Type a snippet's prefix and press Tab to expand it; Tab again moves between the parts marked {'${like_this}'}. Built-in ones include main, def, class, for, try, test (Python), psvm, sout, fori (Java) and log, fn, af (JavaScript).</p>
    {settings.customSnippets.map((snippet, index) => <div key={index} className="setting-row"><span className="setting-text"><span><code>{snippet.prefix}</code> · {snippet.language}</span><small>{snippet.description || snippet.body.split('\n')[0]}</small></span>
      <IconButton glyph={Trash2} label={'Remove ' + snippet.prefix} onClick={() => update({ customSnippets: settings.customSnippets.filter((_, position) => position !== index) })} /></div>)}
    <form className="form-grid snippet-form" onSubmit={event => {
      event.preventDefault()
      if (!draft.prefix.trim() || !draft.body.trim()) return
      update({ customSnippets: [...settings.customSnippets, { ...draft, prefix: draft.prefix.trim() }] })
      setDraft({ prefix: '', language: draft.language, description: '', body: '' })
    }}>
      <div className="grid grid-cols-[1fr_140px] gap-2">
        <label>Prefix<input className="field" value={draft.prefix} onChange={event => setDraft({ ...draft, prefix: event.target.value })} placeholder="hello" spellCheck={false} /></label>
        <label>Language<select className="field" value={draft.language} onChange={event => setDraft({ ...draft, language: event.target.value })}>
          <option value="python">Python</option><option value="java">Java</option><option value="javascript">JavaScript / TypeScript</option><option value="any">Any file</option></select></label>
      </div>
      <label>Description<input className="field" value={draft.description} onChange={event => setDraft({ ...draft, description: event.target.value })} placeholder="Print a greeting" /></label>
      <label>Body<textarea className="field font-mono" rows={4} value={draft.body} onChange={event => setDraft({ ...draft, body: event.target.value })} placeholder={'print(f"Hello, ${name}!")'} spellCheck={false} /></label>
      <div className="flex justify-end"><button type="submit" className="text-btn primary" disabled={!draft.prefix.trim() || !draft.body.trim()}>Add snippet</button></div>
    </form>
  </section>
}

function LineGuideSetting() {
  const { settings, update } = useSettings()
  const presets = [{ value: 0, label: 'Off' }, { value: -1, label: 'Match the formatter' }, { value: 79, label: '79 · PEP 8' }, { value: 80, label: '80 · classic' }, { value: 88, label: '88 · Black, ruff' },
    { value: 100, label: '100 · Google Java, Kotlin, Rust' }, { value: 120, label: '120 · JetBrains' }]
  const custom = !presets.some(preset => preset.value === settings.lineGuide)
  return <div className="setting-row"><span className="setting-text"><span>Line guide</span><small>A faint vertical line at the longest a line should be. “Match the formatter” uses the line length from Settings → Formatting for each language.</small></span>
    <span className="flex items-center gap-2">
      <select className="field w-56" aria-label="Line guide" value={custom ? 'custom' : String(settings.lineGuide)} onChange={event => update({ lineGuide: event.target.value === 'custom' ? (settings.lineGuide > 0 ? settings.lineGuide : 90) : Number(event.target.value) })}>
        {presets.map(preset => <option key={preset.value} value={preset.value}>{preset.label}</option>)}
        <option value="custom">Custom…</option>
      </select>
      {custom && <input className="field w-20" type="number" min={20} max={400} aria-label="Line guide column" value={settings.lineGuide} onChange={event => { const value = Math.round(Number(event.target.value)); if (value >= 20 && value <= 400) update({ lineGuide: value }) }} />}
    </span>
  </div>
}

function FormattingSettings() {
  const { settings, update } = useSettings()
  const choose = <T extends string>(label: string, description: string | undefined, value: T, options: { value: T; label: string }[], onChange: (value: T) => void) =>
    <div className="setting-row"><span className="setting-text"><span>{label}</span>{description && <small>{description}</small>}</span>
      <select className="field w-56" value={value} onChange={event => onChange(event.target.value as T)} aria-label={label}>
        {options.map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select></div>
  return <>
    <section className="settings-group">
      <h3>Formatting</h3>
      <p className="help mb-2">Format a file with Shift+Alt+F (or on save, below). These choices apply when a project has no settings file of its own: pyproject.toml or ruff.toml, .prettierrc, .clang-format and rustfmt.toml win when they're there.</p>
      <Toggle label="Format on save" description="Runs the formatter for the file's language each time you save." checked={settings.formatOnSave} onChange={value => update({ formatOnSave: value })} />
    </section>
    <section className="settings-group">
      <h3>Java <span className="settings-tool">google-java-format</span></h3>
      {choose('Style', 'AOSP style indents by 4 spaces; Google style by 2.', settings.javaFormatStyle, [{ value: 'google', label: 'Google · 2 spaces' }, { value: 'aosp', label: 'AOSP · 4 spaces' }], value => update({ javaFormatStyle: value }))}
    </section>
    <section className="settings-group">
      <h3>Python <span className="settings-tool">ruff, or black</span></h3>
      <NumberRow label="Line length" value={settings.pythonLineLength} min={40} max={200} step={4} onChange={value => update({ pythonLineLength: value })} />
      <NumberRow label="Indent" description="Spaces per level (ruff; black always uses 4)." value={settings.pythonIndent} min={2} max={8} onChange={value => update({ pythonIndent: value })} />
      {choose('Quotes', 'black can only keep your quotes as they are, not switch them to single.', settings.pythonQuotes, [{ value: 'double', label: 'Double "…"' }, { value: 'single', label: "Single '…'" }, { value: 'preserve', label: 'Keep as written' }], value => update({ pythonQuotes: value }))}
    </section>
    <section className="settings-group">
      <h3>JavaScript, TypeScript, CSS, HTML <span className="settings-tool">prettier</span></h3>
      <NumberRow label="Indent" value={settings.webIndent} min={1} max={8} onChange={value => update({ webIndent: value })} />
      <Toggle label="Indent with tabs" checked={settings.webTabs} onChange={value => update({ webTabs: value })} />
      <Toggle label="Semicolons" description="End statements with semicolons." checked={settings.webSemicolons} onChange={value => update({ webSemicolons: value })} />
      {choose('Quotes', undefined, settings.webQuotes, [{ value: 'double', label: 'Double "…"' }, { value: 'single', label: "Single '…'" }], value => update({ webQuotes: value }))}
      <NumberRow label="Line width" value={settings.webPrintWidth} min={40} max={200} step={4} onChange={value => update({ webPrintWidth: value })} />
      {choose('Trailing commas', undefined, settings.webTrailingCommas, [{ value: 'all', label: 'Wherever allowed' }, { value: 'es5', label: 'Objects and arrays (ES5)' }, { value: 'none', label: 'None' }], value => update({ webTrailingCommas: value }))}
    </section>
    <section className="settings-group">
      <h3>C and C++ <span className="settings-tool">clang-format</span></h3>
      {choose('Based on', undefined, settings.cStyle, (['LLVM', 'Google', 'Chromium', 'Mozilla', 'WebKit', 'Microsoft', 'GNU'] as const).map(value => ({ value, label: value })), value => update({ cStyle: value }))}
      <NumberRow label="Indent" value={settings.cIndent} min={1} max={8} onChange={value => update({ cIndent: value })} />
    </section>
    <section className="settings-group">
      <h3>Rust <span className="settings-tool">rustfmt</span></h3>
      <NumberRow label="Indent" value={settings.rustIndent} min={1} max={8} onChange={value => update({ rustIndent: value })} />
      <p className="help mt-2">Go is formatted by gofmt, which has no options.</p>
    </section>
  </>
}

function TerminalSettings() {
  const { settings, update } = useSettings()
  const [shells, setShells] = useState<ShellOption[]>([])
  useEffect(() => { void home.shells().then(setShells).catch(() => {}) }, [])
  return <section className="settings-group">
    <h3>Terminal</h3>
    <div className="setting-row"><span className="setting-text"><span>Shell</span><small>Default uses $SHELL on macOS and Linux, and Windows PowerShell on Windows.</small></span>
      <select className="field w-56" value={settings.terminalShell} onChange={event => update({ terminalShell: event.target.value })}>
        <option value="">Default</option>
        {shells.map(shell => <option key={shell.path} value={shell.path}>{shell.name} — {shell.path}</option>)}
      </select></div>
    <NumberRow label="Font size" value={settings.terminalFontSize} min={10} max={24} onChange={value => update({ terminalFontSize: value })} />
    <div className="setting-row"><span className="setting-text"><span>Scrollback</span><small>Lines kept above the screen in each terminal.</small></span>
      <Segmented label="Scrollback" value={String(settings.terminalScrollback)} onChange={value => update({ terminalScrollback: Number(value) })}
        options={[{ value: '1000', label: '1k' }, { value: '5000', label: '5k' }, { value: '10000', label: '10k' }, { value: '50000', label: '50k' }]} /></div>
    <Toggle label="Copy selected text automatically" description="Selecting text in the terminal copies it, as in many Linux terminals." checked={settings.terminalCopyOnSelect} onChange={value => update({ terminalCopyOnSelect: value })} />
    <div className="setting-row"><span className="setting-text"><span>Cursor</span></span>
      <Segmented label="Cursor" value={settings.terminalCursor} onChange={value => update({ terminalCursor: value })}
        options={[{ value: 'block', label: 'Block' }, { value: 'bar', label: 'Bar' }, { value: 'underline', label: 'Underline' }]} /></div>
    <p className="help mt-2">Terminal colors follow the active theme.</p>
  </section>
}

function ProjectSettings({ notify }: { notify: (message: unknown) => void }) {
  const { settings, update } = useSettings()
  const [root, setRoot] = useState<string | null>(null)
  useEffect(() => { void home.state().then(state => setRoot(state.projectsRoot)).catch(() => {}) }, [])
  async function change() {
    try {
      const path = await pickFolder('Choose your projects folder')
      if (path) setRoot(await home.setRoot(path))
    } catch (error) { notify(error) }
  }
  return <>
    <TrustedFolders notify={notify} />
    <section className="settings-group">
      <h3>Projects folder</h3>
      <p className="help mb-3">New projects are created here, and every folder inside it appears on Home. Individual projects can live anywhere else too; open them with {mod}+O or choose “Somewhere else” when creating one.</p>
      <div className="path-box">
        <Icon glyph={FolderOpen} size={14} /><span className="truncate flex-1">{root ?? 'Not chosen yet'}</span>
        {root && desktop && <IconButton glyph={FolderSearch} label="Reveal in file manager" onClick={() => { void home.reveal(root).catch(notify) }} />}
        <button className="text-btn" onClick={() => { void change() }} disabled={!desktop}>{root ? 'Change…' : 'Choose…'}</button>
      </div>
      <p className="help mt-2">Changing the folder never moves or deletes existing projects.</p>
    </section>
    <section className="settings-group">
      <h3>New projects</h3>
      <div className="setting-row"><span className="setting-text"><span>Default template</span></span>
        <select className="field w-44" value={settings.newProjectTemplate} onChange={event => update({ newProjectTemplate: event.target.value })}>
          <option value="python">Python</option><option value="java">Java</option><option value="node">JavaScript</option><option value="empty">Empty</option><option value="sample">Orbit Lab sample</option>
        </select></div>
      <Toggle label="Add a README" checked={settings.newProjectReadme} onChange={value => update({ newProjectReadme: value })} />
      <Toggle label="Add requirements.txt to Python projects" checked={settings.newProjectRequirements} onChange={value => update({ newProjectRequirements: value })} />
    </section>
    <section className="settings-group">
      <h3>Running and debugging</h3>
      <Toggle label="Load the project's .env file" description="Variables in .env at the project's root are set when you run, debug or test. A file's run configuration (Run → Run configuration…) can add more." checked={settings.loadDotEnv} onChange={value => update({ loadDotEnv: value })} />
      <div className="setting-row"><span className="setting-text"><span>Pause on exceptions</span><small>Uncaught: stop where an error ends the program. All: stop wherever one is raised, even if it's handled.</small></span>
        <Segmented label="Pause on exceptions" value={settings.pauseOnExceptions} onChange={value => update({ pauseOnExceptions: value })} options={[{ value: 'uncaught', label: 'Uncaught' }, { value: 'all', label: 'All' }, { value: 'none', label: 'Never' }]} /></div>
      <Toggle label="Measure test coverage" description="After Python tests run (with pytest-cov installed), lines the tests ran get a green mark and lines they missed a red one." checked={settings.testCoverage} onChange={value => update({ testCoverage: value })} />
    </section>
    <section className="settings-group">
      <h3>Startup</h3>
      <Toggle label="Reopen the last project when Still starts" description="Off: Still opens on Home." checked={settings.openLastProject} onChange={value => update({ openLastProject: value })} />
      <Toggle label="Keep unsaved changes when closing" description="Closing Still (or a crash) keeps edits you haven't saved; they come back as unsaved tabs when you open the project again. Off: Still asks before closing." checked={settings.hotExit} onChange={value => update({ hotExit: value })} />
      <div className="setting-row"><span className="setting-text"><span>When a project opens, show</span><small>The files you had open last time (where you left off), or the project's README.</small></span>
        <Segmented label="When a project opens" value={settings.openOnStart} onChange={value => update({ openOnStart: value })} options={[{ value: 'last', label: 'Last open files' }, { value: 'readme', label: 'README' }]} /></div>
    </section>
    {desktop && <ProtectedCopies notify={notify} />}
  </>
}

const copyReasons: Record<string, string> = {
  backup: 'Removed from unsaved-change backups: may hold secrets.',
  collision: 'Shared with ordinary files: Still can\u2019t tell which file each copy came from.',
  unmatched: 'No current file matches; the name looks like a protected file\u2019s.',
  unlisted: 'From a project that\u2019s no longer on Home.',
  incomplete: 'The project is too large for Still to check every file.',
}

/** Old copies of files that may hold secrets, kept by earlier versions of Still (local history and
 *  unsaved-change backups): moved to a quarantine folder automatically, the rest listed for review. */
function ProtectedCopies({ notify }: { notify: (message: unknown) => void }) {
  const [status, setStatus] = useState<ProtectedStatus | null>(null)
  const [busy, setBusy] = useState(false)
  const [picked, setPicked] = useState<string[]>([])
  const [deleting, setDeleting] = useState(false)
  const [confirm, setConfirm] = useState('')
  const refresh = () => { void protectedCopies.status().then(next => { setStatus(next); setPicked(list => list.filter(id => next.others.some(item => item.id === id))) }).catch(notify) }
  useEffect(refresh, [])
  async function job(work: () => Promise<string>) {
    setBusy(true)
    try { notify(await work()) } catch (error) { notify(error) } finally { setBusy(false); refresh() }
  }
  const last = status?.last
  const name = (id: string) => id.split('/').pop() ?? id
  return <section className="settings-group">
    <h3>Old copies of protected files</h3>
    <p className="help mb-3">Still no longer keeps local history or unsaved-change backups for files that may hold secrets (.env, keys, credentials). Copies kept by earlier versions are moved to a quarantine folder in Still’s data folder, not deleted.</p>
    <div className="setting-row"><span className="setting-text"><span>Clean-up</span>
      <small>{!status ? 'Checking…' : !last ? 'Not run yet.' : (last.done ? 'Last run ' + new Date(last.time).toLocaleString() + ': moved ' + last.moved.length + (last.moved.length === 1 ? ' copy.' : ' copies.') : 'The last run stopped: ' + (last.error ?? 'unknown error') + '. Nothing was deleted.')
        + (status ? ' ' + status.quarantined + ' in quarantine.' : '') + (last?.conflicts.length ? ' ' + last.conflicts.length + ' need checking by hand.' : '')}</small></span>
      <button className="text-btn" disabled={busy} onClick={() => { void job(async () => { const done = await protectedCopies.run(); return done.moved.length ? 'Moved ' + done.moved.length + (done.moved.length === 1 ? ' copy' : ' copies') + ' to quarantine.' : 'No more copies to move.' }) }}>Run clean-up again</button></div>
    {status && status.others.length > 0 && <div className="mt-2">
      <p className="help mb-2">These may also hold copies of protected files, but Still can’t match them exactly, so they were left where they are. Choose any to move to quarantine.</p>
      <ul className="dialog-list">{status.others.map(item => <li key={item.id}>
        <label className="flex gap-2 items-start">
          <input type="checkbox" checked={picked.includes(item.id)} onChange={event => setPicked(list => event.target.checked ? [...list, item.id] : list.filter(id => id !== item.id))} />
          <span><span>{item.paths.length ? item.paths.join(', ') : name(item.id)}</span>{item.project && <span className="text-muted"> · {item.project}</span>}
            <small className="block text-muted">{copyReasons[item.reason] ?? item.reason} {item.versions} saved {item.versions === 1 ? 'copy' : 'copies'}.</small></span>
        </label></li>)}</ul>
      <div className="mt-2 flex justify-end"><button className="text-btn" disabled={busy || !picked.length}
        onClick={() => { void job(async () => { const moved = await protectedCopies.more(picked); setPicked([]); return 'Moved ' + moved.length + (moved.length === 1 ? ' copy' : ' copies') + ' to quarantine.' }) }}>Move selected to quarantine</button></div>
    </div>}
    {status && status.unverified.length > 0 && <div className="mt-2">
      <p className="help mb-2">Unsaved changes kept without a check. They stay where they are and come back only after Still has checked each file.</p>
      <ul className="dialog-list">{status.unverified.map(item => <li key={item.id}>
        <span>{item.paths.join(', ')}</span>{item.project && <span className="text-muted"> · {item.project}</span>}
        <small className="block text-muted">{item.reason === 'unavailable' ? 'The project folder isn\u2019t available right now; they\u2019re checked when it\u2019s back and the project opens.' : 'Kept by an earlier version; they\u2019re checked when the project opens.'}</small>
      </li>)}</ul>
    </div>}
    {status && status.unlisted > 0 && <p className="help mt-2">History from {status.unlisted} {status.unlisted === 1 ? 'project' : 'projects'} no longer on Home is kept as it is; only copies whose names look protected are listed above.</p>}
    <div className="setting-row"><span className="setting-text"><span>Quarantined copies</span><small>Deleting them can’t be undone.</small></span>
      <button className="text-btn danger" disabled={busy || !status?.quarantined} onClick={() => { setDeleting(true); setConfirm('') }}><Icon glyph={Trash2} size={13} />Delete quarantined copies…</button></div>
    {deleting && <div className="mt-2">
      <label className="field-label">Type <b>delete</b> to delete {status?.quarantined ?? 0} quarantined {status?.quarantined === 1 ? 'copy' : 'copies'}
        <input className="field mt-1" value={confirm} onChange={event => setConfirm(event.target.value)} spellCheck={false} autoComplete="off" /></label>
      <div className="mt-2 flex justify-end gap-2">
        <button className="text-btn" onClick={() => setDeleting(false)}>Cancel</button>
        <button className="text-btn primary danger" disabled={busy || confirm.trim().toLowerCase() !== 'delete'}
          onClick={() => { setDeleting(false); void job(async () => { await protectedCopies.remove(confirm); return 'Deleted the quarantined copies.' }) }}><Icon glyph={Trash2} size={13} />Delete</button>
      </div></div>}
  </section>
}

/** The `still` command, Open with Still in Explorer, and settings as a file. */
function LaunchSettings({ notify }: { notify: (message: unknown) => void }) {
  const { settings, update } = useSettings()
  const windows = navigator.userAgent.includes('Windows')
  async function exportSettings() {
    if (await exportSettingsFile(settings)) notify('Saved your settings, themes, snippets and shortcuts. API keys are not included.')
  }
  async function importSettings() {
    const message = await importSettingsFile(update)
    if (message) notify(message)
  }
  return <section className="settings-group">
    <h3>Command line and backups</h3>
    {windows ? <Toggle label="Still in File Explorer and the terminal" description="Right-click a folder (on Windows 11: Show more options) and choose Open with Still; code and text files list Still under Open with; and still . in a new terminal opens the folder you're in. Kept up to date each time Still starts."
        checked={settings.shellIntegration} onChange={value => { update({ shellIntegration: value }); void launcher.shellIntegration(value).then(notify).catch(notify) }} />
      : <div className="setting-row"><span className="setting-text"><span>The still command</span><small>Type still . in a terminal to open the folder you're in, or still notes.md to open a file.</small></span>
        <button className="text-btn" disabled={!desktop} onClick={() => { void launcher.installCli().then(notify).catch(notify) }}>Add command</button></div>}
    <div className="setting-row"><span className="setting-text"><span>Settings file</span><small>Your settings, themes, snippets and shortcuts in one file, to move them to another computer or keep a copy.</small></span>
      <span className="setting-actions"><button className="text-btn" disabled={!desktop} onClick={() => { void exportSettings().catch(notify) }}>Export…</button><button className="text-btn" disabled={!desktop} onClick={() => { void importSettings().catch(notify) }}>Import…</button></span></div>
  </section>
}

function ServerSettings({ notify }: { notify: (message: unknown) => void }) {
  const [overview, setOverview] = useState<SshOverview | null>(null)
  const [editing, setEditing] = useState<typeof blankHost | null>(null)
  const refresh = () => { void ssh.hosts().then(setOverview).catch(notify) }
  useEffect(refresh, [])
  return <section className="settings-group">
    <div className="settings-group-head"><h3>Saved servers</h3><button className="text-btn" onClick={() => setEditing(blankHost)} disabled={!desktop}><Icon glyph={Plus} size={13} />Add server</button></div>
    {!desktop && <p className="help">SSH connections are available in the Still desktop app.</p>}
    {overview?.saved.map(host => <div className="setting-row" key={host.id}>
      <span className="setting-text"><span>{host.name}</span><small>{hostLabel(host)}{host.jump ? ' · via ' + host.jump : ''}{host.forwards.length ? ' · forwards ' + host.forwards.join(', ') : ''}</small></span>
      <span className="flex gap-1">
        <IconButton glyph={Pencil} label={'Edit ' + host.name} onClick={() => setEditing(host)} />
        <IconButton glyph={Trash2} label={'Remove ' + host.name} onClick={() => { void ssh.remove(host.id).then(refresh).catch(notify) }} />
      </span>
    </div>)}
    {overview && !overview.saved.length && <p className="help">No saved servers.</p>}
    {!!overview?.imported.length && <>
      <p className="settings-caption mt-4">From ~/.ssh/config (read-only)</p>
      {overview.imported.map(host => <div className="setting-row" key={host.id}><span className="setting-text"><span>{host.name}</span><small>{hostLabel(host)}</small></span></div>)}
    </>}
    <p className="help mt-4">{overview?.client ?? 'OpenSSH client not detected.'} Still runs your system's ssh, so keys, agents, ~/.ssh/config, ProxyJump and known_hosts behave exactly as in a terminal. Passwords, key passphrases and verification codes are asked for in a dialog when a server needs them; passwords are kept in memory until you quit and never written to disk.</p>
    {editing && <HostDialog host={editing} onClose={() => setEditing(null)} onSaved={refresh} />}
  </section>
}

const shortcutGroups: { title: string; items: [string, string][] }[] = [
  { title: 'General', items: [['Command palette and file finder', 'K / P'], ['Commands only', 'Shift+K'], ['Settings', ','], ['Go to Home', 'Shift+H'], ['Open folder', 'O'], ['New project (Home)', 'N'], ['Zoom code in / out / reset', '= / - / 0']] },
  { title: 'Editor', items: [['Save / save all', 'S / Shift+S'], ['Close tab', 'W'], ['Next / previous tab', 'Tab / Shift+Tab'], ['Find in file', 'F'], ['Find in all files', 'Shift+F'], ['Go to line', 'Alt+G'], ['Toggle comment', '/'], ['Select next match', 'D'], ['Duplicate line', 'Shift+D'], ['Go to definition', '!F12 / Click'], ['Rename in this file', '!F2'], ['Refactor (extract variable or function)', 'Shift+R'], ['Quick fix', '!Alt+Enter'], ['Add a cursor', '!Alt+Click'], ['Next problem', '!F8']] },
  { title: 'Run', items: [['Run active file', 'Enter'], ['Check or compile only', 'Shift+Enter']] },
  { title: 'Layout', items: [['Overview of everything', 'Alt+O'], ['Show or hide the minimap', 'Shift+Y'], ['Focus mode', '.'], ['Show or hide the sidebar', 'B'], ['Files', 'Shift+E'], ['Search', 'Shift+F'], ['Git', 'Shift+G'], ['Packages', 'Shift+U'], ['Servers (outside the editor)', 'Shift+R'], ['Canvas', 'Shift+D'], ['Chat', 'Shift+A'], ['Terminal', 'J'], ['New terminal', 'Shift+`'], ['Fullscreen the focused island', 'Shift+M']] },
]

function KeySettings() {
  const { settings, update } = useSettings()
  const [recording, setRecording] = useState<string | null>(null)
  const current = bindings(settings.keymap, settings.keybindings)
  useEffect(() => {
    if (!recording) return
    const record = (event: KeyboardEvent) => {
      event.preventDefault(); event.stopPropagation()
      if (event.key === 'Escape') { setRecording(null); return }
      const combo = comboOf(event)
      if (!combo) return
      update({ keybindings: { ...settings.keybindings, [recording]: combo } })
      setRecording(null)
    }
    window.addEventListener('keydown', record, true)
    return () => window.removeEventListener('keydown', record, true)
  }, [recording, settings.keybindings])
  const taken = (action: string, combo: string) => Object.entries(current).find(([other, key]) => other !== action && key === combo)?.[0]
  return <section className="settings-group key-recorder">
    <h3>Your keys</h3>
    <div className="setting-row"><span className="setting-text"><span>Preset</span><small>Add the shortcuts you know from another IDE. Keys set below win over the preset; the built-in keys listed further down keep working unless a key here uses them.</small></span>
      <Segmented label="Shortcut preset" value={settings.keymap} onChange={value => update({ keymap: value })} options={(Object.keys(keyPresets) as KeyPreset[]).map(value => ({ value, label: keyPresets[value].label }))} /></div>
    <div className="key-table">
      {keyActions.map(action => {
        const combo = current[action.id]
        const custom = action.id in settings.keybindings
        const clash = combo ? taken(action.id, combo) : undefined
        return <div key={action.id} className={'key-row' + (recording === action.id ? ' is-recording' : '')}>
          <span>{action.label}</span>
          <span className="key-combo">{recording === action.id ? 'Press keys… (Esc to cancel)' : combo ? <kbd>{describeCombo(combo)}</kbd> : <span className="muted">—</span>}{clash && <small className="key-clash">also {keyActions.find(item => item.id === clash)?.label}</small>}</span>
          <span className="key-actions">
            <button className="text-btn" onClick={() => setRecording(action.id)}>{combo ? 'Change' : 'Set'}</button>
            {custom && <button className="text-btn" onClick={() => { const next = { ...settings.keybindings }; delete next[action.id]; update({ keybindings: next }) }}>Reset</button>}
            {combo && <button className="text-btn" onClick={() => update({ keybindings: { ...settings.keybindings, [action.id]: '' } })}>Remove</button>}
          </span>
        </div>
      })}
    </div>
  </section>
}

function Shortcuts() {
  return <>{shortcutGroups.map(group => <section key={group.title} className="settings-group">
    <h3>{group.title}</h3>
    {group.items.map(([label, keys]) => <div key={label} className="setting-row shortcut-row"><span className="setting-text"><span>{label}</span></span>
      <span className="flex gap-1">{keys.replace(/^!/, '').split(' / ').map(key => <kbd key={key}>{keys.startsWith('!') ? key : key === 'Click' ? mod + '+Click' : mod + '+' + key}</kbd>)}</span></div>)}
  </section>)}</>
}

function AiSettingsView() {
  const { settings, update } = useSettings()
  const [hasKey, setHasKey] = useState<boolean | null>(null)
  const [draft, setDraft] = useState('')
  const [message, setMessage] = useState('')
  const [models, setModels] = useState<string[] | null>(null)
  const [ollamaError, setOllamaError] = useState('')
  useEffect(() => { void keys.status().then(setHasKey).catch(() => setHasKey(false)) }, [])
  function loadModels() {
    setOllamaError('')
    void ollamaModels(settings.ollamaUrl).then(list => { setModels(list); if (!settings.ollamaModel && list[0]) update({ ollamaModel: list[0] }) })
      .catch(() => { setModels(null); setOllamaError("Couldn't reach Ollama at that address. Is it running? (ollama serve)") })
  }
  useEffect(() => { if (settings.aiProvider === 'ollama' || settings.aiCompleteProvider === 'ollama') loadModels() }, [settings.aiProvider, settings.aiCompleteProvider, settings.ollamaUrl])
  return <>
    <section className="settings-group">
      <h3>Assistant</h3>
      <div className="setting-row"><span className="setting-text"><span>Provider</span><small>Claude, OpenAI, Gemini, DeepSeek and Kimi run on their makers' servers with your API key. GitHub Models gives your GitHub account access to GPT, Llama, DeepSeek and others. Ollama runs a model on this computer.</small></span>
        <select className="field" style={{ width: 200 }} aria-label="Provider" value={settings.aiProvider} onChange={event => update({ aiProvider: event.target.value as typeof settings.aiProvider })}>
          {providerChoices.map(choice => <option key={choice.value} value={choice.value}>{choice.label}</option>)}
        </select></div>
      <Toggle label="Apply the agent's file edits without asking" description="Off: every edit shows a diff to approve. Commands always ask first." checked={settings.aiAutoApprove} onChange={value => update({ aiAutoApprove: value })} />
    </section>
    {settings.aiProvider === 'anthropic' && <section className="settings-group">
      <h3>Claude</h3>
      <form className="form-grid" onSubmit={event => {
        event.preventDefault()
        // The field is cleared whatever happens; a failure says so and shows what's actually stored.
        const key = draft
        setDraft('')
        void keys.set(key).then(() => { setHasKey(true); setMessage('Saved in the system keychain.') })
          .catch(error => { setMessage(notSaved(error)); void keys.status().then(setHasKey).catch(() => setHasKey(false)) })
      }}>
        <label>Anthropic API key<SecretInput className="field" value={draft} onChange={event => setDraft(event.target.value)} placeholder={hasKey ? 'A key is saved. Paste a new one to replace it.' : 'sk-ant-…'} autoComplete="off" spellCheck={false} /></label>
        <div className="flex items-center gap-2">
          <button className="text-btn primary" type="submit" disabled={!draft.trim()}>Save key</button>
          {hasKey && <button className="text-btn" type="button" onClick={() => { void keys.set(null).then(() => { setHasKey(false); setMessage('Key removed.') }).catch(error => { setMessage(notRemoved(error)); void keys.status().then(setHasKey).catch(() => setHasKey(false)) }) }}>Remove key</button>}
          <span className="help">{message || (hasKey ? 'A key is saved.' : 'Create one at console.anthropic.com → API keys.')}</span>
        </div>
      </form>
      <div className="setting-row"><span className="setting-text"><span>Model</span><small>Opus is the most capable; Sonnet is faster; Haiku is quickest and cheapest.</small></span>
        <select className="field" style={{ width: 200 }} value={settings.aiModel} onChange={event => update({ aiModel: event.target.value })}>{claudeModels.map(model => <option key={model.id} value={model.id}>{model.label}</option>)}</select></div>
      <div className="setting-row"><span className="setting-text"><span>Effort</span><small>How long Claude thinks before answering. Higher is slower and uses more tokens.</small></span>
        <Segmented label="Effort" value={settings.aiEffort} onChange={value => update({ aiEffort: value })} options={[{ value: 'low', label: 'Low' }, { value: 'medium', label: 'Medium' }, { value: 'high', label: 'High' }]} /></div>
      <p className="help">Requests go straight from Still to Anthropic with your key and are billed to your account. The key is kept in your system's keychain, not in Still's settings file.</p>
    </section>}
    {settings.aiProvider === 'github' && <GithubSettings />}
    {isCompatible(settings.aiProvider) && settings.aiProvider !== 'github' && <CompatibleSettings key={settings.aiProvider} provider={settings.aiProvider} />}
    <InlineSuggestionSettings ollama={models} />
    {settings.aiProvider === 'ollama' && <section className="settings-group">
      <h3>Ollama</h3>
      <div className="form-grid">
        <label>Server address<input className="field" value={settings.ollamaUrl} onChange={event => update({ ollamaUrl: event.target.value })} spellCheck={false} /></label>
      </div>
      <div className="setting-row"><span className="setting-text"><span>Model</span><small>Pick a model that supports tools (for example qwen3, llama3.1 or mistral-nemo) for the agent.</small></span>
        {models?.length ? <select className="field" style={{ width: 200 }} value={settings.ollamaModel} onChange={event => update({ ollamaModel: event.target.value })}>{models.map(model => <option key={model}>{model}</option>)}</select>
          : <button className="text-btn" onClick={loadModels}>Look for models</button>}</div>
      {ollamaError && <p className="form-error">{ollamaError}</p>}
      {models && !models.length && <p className="help">Ollama is running but has no models. Run <code>ollama pull qwen3</code> in a terminal.</p>}
    </section>}
  </>
}

function GithubSettings() {
  const { settings, update } = useSettings()
  const [hasToken, setHasToken] = useState<boolean | null>(null)
  const [draft, setDraft] = useState('')
  const [message, setMessage] = useState('')
  const [models, setModels] = useState<GithubModel[]>(githubFallbackModels)
  const load = () => { void keys.status('github').then(saved => saved ? githubModels().then(list => { if (list.length) setModels(list) }) : undefined).catch(error => setMessage(String(error instanceof Error ? error.message : error))) }
  useEffect(() => { void keys.status('github').then(value => { setHasToken(value); if (value) load() }).catch(() => setHasToken(false)) }, [])
  return <section className="settings-group">
    <h3>GitHub Models</h3>
    <form className="form-grid" onSubmit={event => {
      event.preventDefault()
      const token = draft
      setDraft('')
      void keys.set(token, 'github').then(() => { setHasToken(true); setMessage('Saved in the system keychain.'); load() })
        .catch(error => { setMessage(notSaved(error)); void keys.status('github').then(setHasToken).catch(() => setHasToken(false)) })
    }}>
      <label>GitHub token<SecretInput className="field" value={draft} onChange={event => setDraft(event.target.value)} placeholder={hasToken ? 'A token is saved. Paste a new one to replace it.' : 'github_pat_…'} autoComplete="off" spellCheck={false} /></label>
      <div className="flex items-center gap-2">
        <button className="text-btn primary" type="submit" disabled={!draft.trim()}>Save token</button>
        {hasToken && <button className="text-btn" type="button" onClick={() => { void keys.set(null, 'github').then(() => { setHasToken(false); setMessage('Token removed.') }).catch(error => { setMessage(notRemoved(error)); void keys.status('github').then(setHasToken).catch(() => setHasToken(false)) }) }}>Remove token</button>}
        <span className="help">{message || (hasToken ? 'A token is saved.' : 'github.com → Settings → Developer settings → Fine-grained tokens, with the “Models: read” permission.')}</span>
      </div>
    </form>
    <div className="setting-row"><span className="setting-text"><span>Model</span><small>Models marked “tools” can act as the agent (edit files, run commands); others answer questions. Copilot plans get higher limits.</small></span>
      <select className="field" style={{ width: 240 }} value={settings.githubModel} onChange={event => update({ githubModel: event.target.value })}>
        {!models.some(model => model.id === settings.githubModel) && <option value={settings.githubModel}>{settings.githubModel}</option>}
        {models.map(model => <option key={model.id} value={model.id}>{model.name}{model.publisher ? ' · ' + model.publisher : ''}{model.tools ? ' · tools' : ''}</option>)}
      </select></div>
  </section>
}

const providerChoices = [{ value: 'anthropic', label: 'Claude (Anthropic)' }, { value: 'openai', label: 'OpenAI' }, { value: 'gemini', label: 'Gemini (Google)' }, { value: 'deepseek', label: 'DeepSeek' },
  { value: 'kimi', label: 'Kimi (Moonshot)' }, { value: 'github', label: 'GitHub Models' }, { value: 'ollama', label: 'Ollama (this computer)' }] as const

/** A key and a model for OpenAI, Gemini, DeepSeek or Kimi (all speak the same chat API). */
function CompatibleSettings({ provider }: { provider: Exclude<CompatibleProvider, 'github'> }) {
  const { settings, update } = useSettings()
  const info = compatible[provider]
  const [hasKey, setHasKey] = useState<boolean | null>(null)
  const [draft, setDraft] = useState('')
  const [message, setMessage] = useState('')
  const [models, setModels] = useState<string[]>(info.models)
  const model = settings.compatModels[provider] || info.models[0]
  const load = () => { void keys.status(provider).then(saved => saved ? compatModels(provider).then(list => { if (list.length) setModels(list) }) : undefined).catch(error => setMessage(String(error instanceof Error ? error.message : error))) }
  useEffect(() => { void keys.status(provider).then(value => { setHasKey(value); if (value) load() }).catch(() => setHasKey(false)) }, [provider])
  return <section className="settings-group">
    <h3>{info.label}</h3>
    <form className="form-grid" onSubmit={event => {
      event.preventDefault()
      const key = draft.trim()
      setDraft('')
      void keys.set(key, provider).then(() => { setHasKey(true); setMessage('Saved in the system keychain.'); load() })
        .catch(error => { setMessage(notSaved(error)); void keys.status(provider).then(setHasKey).catch(() => setHasKey(false)) })
    }}>
      <label>{info.keyName}<SecretInput className="field" value={draft} onChange={event => setDraft(event.target.value)} placeholder={hasKey ? 'A key is saved. Paste a new one to replace it.' : info.placeholder} autoComplete="off" spellCheck={false} /></label>
      <div className="flex items-center gap-2">
        <button className="text-btn primary" type="submit" disabled={!draft.trim()}>Save key</button>
        {hasKey && <button className="text-btn" type="button" onClick={() => { void keys.set(null, provider).then(() => { setHasKey(false); setMessage('Key removed.') }).catch(error => { setMessage(notRemoved(error)); void keys.status(provider).then(setHasKey).catch(() => setHasKey(false)) }) }}>Remove key</button>}
        <span className="help">{message || (hasKey ? 'A key is saved.' : 'Create one at ' + info.where)}</span>
      </div>
    </form>
    <div className="setting-row"><span className="setting-text"><span>Model</span><small>{hasKey ? 'The models this key can use.' : 'Save a key to see every model it can use.'}</small></span>
      <select className="field" style={{ width: 240 }} value={model} onChange={event => update({ compatModels: { ...settings.compatModels, [provider]: event.target.value } })}>
        {!models.includes(model) && <option value={model}>{model}</option>}
        {models.map(item => <option key={item} value={item}>{item}</option>)}
      </select></div>
    <p className="help">Requests go straight from Still to {info.label} with your key and are billed to your account. The key is kept in your system's keychain, not in Still's settings file.</p>
  </section>
}

function InlineSuggestionSettings({ ollama }: { ollama: string[] | null }) {
  const { settings, update } = useSettings()
  const provider = settings.aiCompleteProvider
  // With a key saved for OpenAI, Gemini, DeepSeek or Kimi, list the models that key can use.
  const [fetched, setFetched] = useState<{ provider: string; models: string[] } | null>(null)
  useEffect(() => {
    if (!isCompatible(provider) || provider === 'github') return
    let live = true
    void keys.status(provider).then(saved => saved ? compatModels(provider) : []).then(models => { if (live && models.length) setFetched({ provider, models }) }).catch(() => {})
    return () => { live = false }
  }, [provider])
  const choices = provider === 'anthropic' ? claudeModels.map(model => ({ id: model.id, label: model.label + (model.id.includes('haiku') ? ' (fastest)' : '') }))
    : provider === 'github' ? githubFallbackModels.map(model => ({ id: model.id, label: model.name + ' · ' + model.publisher }))
    : isCompatible(provider) ? (fetched?.provider === provider ? fetched.models : compatible[provider].models).map(name => ({ id: name, label: name + (name === compatible[provider].fast ? ' (fast)' : '') }))
    : (ollama ?? []).map(name => ({ id: name, label: name }))
  return <section className="settings-group">
    <h3>Inline suggestions</h3>
    <Toggle label="Suggest code as you type (AI)" description="Grey text appears after the caret, from a whole line to a whole function. Tab accepts it, Esc dismisses it. Word suggestions work without this." checked={settings.aiComplete} onChange={value => update({ aiComplete: value })} />
    <div className="setting-row"><span className="setting-text"><span>Suggestions come from</span><small>Uses the key or token saved above. Ollama works offline; coding models such as qwen2.5-coder fill in the middle of code best.</small></span>
      <select className="field" style={{ width: 200 }} aria-label="Suggestion provider" value={provider} onChange={event => {
        const value = event.target.value as typeof provider
        update({ aiCompleteProvider: value, aiCompleteModel: value === 'anthropic' ? 'claude-haiku-5-5' : value === 'github' ? 'openai/gpt-4.1-mini' : isCompatible(value) ? compatible[value].fast : (ollama?.[0] ?? '') })
      }}>{providerChoices.map(choice => <option key={choice.value} value={choice.value}>{choice.label}</option>)}</select></div>
    <div className="setting-row"><span className="setting-text"><span>Suggestion model</span><small>Smaller models answer faster, which matters more here than in chat.</small></span>
      <select className="field" style={{ width: 240 }} value={settings.aiCompleteModel} onChange={event => update({ aiCompleteModel: event.target.value })}>
        {!choices.some(choice => choice.id === settings.aiCompleteModel) && <option value={settings.aiCompleteModel}>{settings.aiCompleteModel || 'Choose a model'}</option>}
        {choices.map(choice => <option key={choice.id} value={choice.id}>{choice.label}</option>)}
      </select></div>
  </section>
}

/** Git in one place: what the editor shows from it, diffs, new repositories, and the GitHub account. */
function GitSettings() {
  const { settings, update } = useSettings()
  return <>
    <section className="settings-group">
      <h3>In the editor</h3>
      <Toggle label="Show who last changed the current line" description="At the end of the line you're on: the author, when, and the commit message (Git blame). Still menu → Git → Blame for every line shows it for the whole file." checked={settings.inlineBlame} onChange={value => update({ inlineBlame: value })} />
      <Toggle label="Mark lines changed since the last commit" description="A green bar for added lines, amber for changed lines and a red mark where lines were removed." checked={settings.gitGutter} onChange={value => update({ gitGutter: value })} />
    </section>
    <section className="settings-group">
      <h3>Diffs and repositories</h3>
      <div className="setting-row"><span className="setting-text"><span>Diff layout</span></span>
        <Segmented label="Diff layout" value={settings.diffLayout} onChange={value => update({ diffLayout: value })} options={[{ value: 'inline', label: 'Inline' }, { value: 'split', label: 'Side by side' }]} /></div>
      <Toggle label="Initialize a Git repository in new projects" checked={settings.newProjectGit} onChange={value => update({ newProjectGit: value })} />
    </section>
    <GithubAccount />
  </>
}

/** Signs git in to a GitHub account: commits carry that name and email, and pushes use the token. */
/** A Client ID built into Still for browser sign-in (empty: set your own under Settings → Git and GitHub). */
const builtInGithubClientId = ''

type Account = { login: string; name: string; email: string }
/** Where Still keeps the sign-in when git has no password store: until it closes, or in a plain text file. */
type Keep = 'session' | 'file'

const accountKey = 'still.githubAccount'
/** Who is signed in, for the settings page. One kept only until Still closes is forgotten with it. */
function savedAccount(): Account | null {
  try { return JSON.parse(sessionStorage.getItem(accountKey) || localStorage.getItem(accountKey) || 'null') } catch { return null }
}
function saveAccount(account: Account | null, keep: Keep | null) {
  try {
    sessionStorage.removeItem(accountKey); localStorage.removeItem(accountKey)
    if (account) (keep === 'session' ? sessionStorage : localStorage).setItem(accountKey, JSON.stringify(account))
  } catch { /* storage unavailable */ }
}

export function GithubAccount() {
  const [identity, setIdentity] = useState<{ name: string; email: string; everywhere: boolean } | null>(null)
  const [signs, setSigns] = useState(false)
  /** The question where to keep the sign-in, while it's open. */
  const [asking, setAsking] = useState<((keep: Keep | null) => void) | null>(null)
  const [draft, setDraft] = useState('')
  const [busy, setBusy] = useState(false)
  const [message, setMessageState] = useState<{ tone: 'ok' | 'error'; text: string } | null>(null)
  const setMessage = (text: string, tone: 'ok' | 'error' = 'ok') => setMessageState(text ? { tone, text } : null)
  const [account, setAccount] = useState(savedAccount)
  const refresh = () => { if (desktop) void invoke<{ name: string; email: string; everywhere: boolean }>('git_identity').then(setIdentity).catch(() => setIdentity(null)) }
  useEffect(refresh, [])
  const { settings, update } = useSettings()
  const [device, setDevice] = useState<{ code: string; url: string } | null>(null)
  const cancelled = useRef(false)
  useEffect(() => () => { cancelled.current = true }, [])
  /** Asks where to keep the sign-in if git has no password store. Null: git keeps it; false: they cancelled. */
  async function whereToKeep(): Promise<Keep | null | false> {
    if (!await invoke<boolean>('github_sign_in_asks')) return null
    const keep = await new Promise<Keep | null>(resolve => setAsking(() => resolve))
    setAsking(null)
    return keep ?? false
  }
  async function useEverywhere(everywhere: boolean) {
    if (busy || everywhere === identity?.everywhere) return
    setBusy(true); setMessage('')
    try { await invoke('git_identity_everywhere', { everywhere }) } catch (error) { setMessage(String(error), 'error') } finally { setBusy(false); refresh() }
  }
  /** Signs in through the browser (GitHub's device flow): a short code to approve at github.com/login/device.
   *  On desktop the exchange happens in Rust: the device code and the access token never reach this page. */
  async function browserSignIn() {
    const clientId = (settings.githubClientId || builtInGithubClientId).trim()
    if (!clientId) return
    setBusy(true); setMessage(''); cancelled.current = false
    let flow = ''
    try {
      const keep = await whereToKeep()
      if (keep === false || cancelled.current) return
      const start = await invoke<{ id: string; userCode: string; verificationUri: string; interval: number; expiresIn: number }>('github_device_start', { clientId })
      flow = start.id
      setDevice({ code: start.userCode, url: start.verificationUri })
      void navigator.clipboard.writeText(start.userCode).catch(() => {})
      void invoke('open_external', { url: start.verificationUri }).catch(() => {})
      let wait = Math.max(5, start.interval)
      const until = Date.now() + start.expiresIn * 1000
      while (!cancelled.current && Date.now() < until) {
        await new Promise(done => setTimeout(done, wait * 1000))
        if (cancelled.current) return
        const answer = await invoke<{ state: 'pending' | 'slow_down' | 'done' | 'denied' | 'expired'; interval?: number; account?: Account }>('github_device_poll', { id: flow, keep })
        if (answer.state === 'done' && answer.account) { flow = ''; setDevice(null); signedIn(answer.account, keep); return }
        if (answer.state === 'pending') continue
        if (answer.state === 'slow_down') { wait = (answer.interval ?? wait) + 5; continue }
        flow = ''
        throw new Error(answer.state === 'denied' ? 'Sign-in was cancelled on GitHub.' : 'The code expired. Try again.')
      }
      if (!cancelled.current) throw new Error('The code expired. Try again.')
    } catch (error) { setDevice(null); setMessage(error instanceof Error ? error.message : String(error), 'error') } finally {
      if (flow) void invoke('github_device_cancel', { id: flow }).catch(() => {})
      setBusy(false)
    }
  }
  /** After either sign-in: remember who is signed in (not the token, which git keeps). */
  function signedIn(signed: Account, keep: Keep | null) {
    setAccount(signed)
    saveAccount(signed, keep)
    setMessage(keep === 'session' ? 'Signed in until you close Still.' : 'Signed in.')
    refresh()
  }
  /** Signs in with a pasted token: checked with GitHub in Rust and kept by git; it isn't sent back here. */
  async function signIn() {
    const token = draft.trim()
    if (!token) return
    setBusy(true); setMessage('')
    try {
      const keep = await whereToKeep()
      if (keep === false) return
      signedIn(await invoke<Account>('github_sign_in_token', { token, keep }), keep)
    } catch (error) { setMessage(error instanceof Error ? error.message : String(error), 'error'); throw error } finally {
      // Cleared on every outcome: a rejected or failed token doesn't stay in the form.
      setDraft(''); setBusy(false)
    }
  }
  async function signOut() {
    setBusy(true)
    try { await invoke('github_account_clear'); setAccount(null); saveAccount(null, null); setMessage('Signed out. Git no longer keeps the token; your commit name and email are unchanged.') }
    catch (error) { setMessage(String(error), 'error') } finally { setBusy(false) }
  }
  return <section className="settings-group">
    <h3>GitHub account</h3>
    {!account && <p className="help mb-3">Sign in so commits show up as yours on GitHub, pushes don’t ask for a password, and Pull requests can read private repositories and post replies.
      {identity && (identity.name || identity.email) ? <> Commits are made as <b>{identity.name || '(no name)'}</b> &lt;{identity.email || 'no email'}&gt;.</> : desktop ? ' Git has no name or email set yet.' : ''}</p>}
    {account ? <div className="setting-row">
      <span className="setting-text"><span>Signed in as {account.login}</span><small>{account.name} &lt;{account.email}&gt;. Pushes to GitHub don’t ask for a password.</small></span>
      <button className="text-btn" disabled={busy} onClick={() => { void signOut() }}>Sign out</button>
    </div> : <>
      <div className="setting-row">
        <span className="setting-text"><span>Sign in through the browser</span>
          <small>{device ? 'Waiting for GitHub… approve the code below in your browser.'
            : (settings.githubClientId || builtInGithubClientId) ? 'Opens github.com with a short code to approve; nothing to paste.' : 'Needs a GitHub OAuth app’s Client ID below (a one-time setup).'}</small></span>
        {device ? <button className="text-btn" onClick={() => { cancelled.current = true; setDevice(null); setBusy(false); setMessage('Sign-in cancelled. Nothing was changed.', 'error') }}>Cancel</button>
          : <button className="text-btn primary" disabled={busy || !desktop || !(settings.githubClientId || builtInGithubClientId)} onClick={() => { void browserSignIn() }}>Sign in with GitHub</button>}
      </div>
      {device && <div className="device-panel" role="status">
        <span className="device-label">Your code</span>
        <b className="device-code">{device.code}</b>
        <span className="help">Copied to your clipboard. Enter it at <a className="about-link" href={device.url} onClick={event => { event.preventDefault(); void invoke('open_external', { url: device.url }).catch(() => {}) }}>{device.url.replace('https://', '')}</a></span>
        <CopyButton text={device.code} />
      </div>}
      {message && <p className={message.tone === 'error' ? 'form-notice is-error' : 'form-notice'} role={message.tone === 'error' ? 'alert' : 'status'}>{message.text}</p>}
      {!builtInGithubClientId && <details className="github-app-setup">
        <summary>OAuth app for browser sign-in</summary>
        <ol className="help">
          <li>github.com → Settings → Developer settings → OAuth Apps → New OAuth App.</li>
          <li>Any name (for example “Still”), homepage <code>https://github.com/Yuyao24/still-ide</code>, callback <code>http://127.0.0.1</code>.</li>
          <li>After creating it, tick <b>Enable Device Flow</b> and save, then copy its Client ID here. No secret is needed.</li>
        </ol>
        <label className="form-grid">Client ID<input className="field" value={settings.githubClientId} onChange={event => update({ githubClientId: event.target.value.trim() })} placeholder="Ov23li…" spellCheck={false} autoComplete="off" /></label>
      </details>}
      <form className="form-grid mt-3" onSubmit={event => { event.preventDefault(); void signIn().catch(() => {}) }}>
        <label>Or paste a personal access token<SecretInput className="field" value={draft} onChange={event => setDraft(event.target.value)} placeholder="github_pat_… or ghp_…" autoComplete="off" spellCheck={false} disabled={!desktop} /></label>
        <div className="flex items-center gap-2">
          <button className="text-btn" type="submit" disabled={!draft.trim() || busy || !desktop}>{busy && !device ? 'Signing in…' : 'Sign in with token'}</button>
          <span className="help">{desktop ? 'Fine-grained token with “Contents: read and write” on the repositories you push to (and “SSH signing keys: write” to sign commits).' : 'Available in the Still desktop app.'}</span>
        </div>
      </form>
    </>}
    {account && message && <p className={message.tone === 'error' ? 'form-notice is-error' : 'form-notice'} role={message.tone === 'error' ? 'alert' : 'status'}>{message.text}</p>}
    {desktop && <SignedCommits login={account?.login ?? null} onSigns={setSigns} />}
    {identity && (account || signs || identity.everywhere) && <div className="setting-row">
      <span className="setting-text"><span>Use this name and signing for</span><small>{identity.everywhere
        ? 'Every commit made with Git on this computer, also outside Still. Switching back puts your earlier Git settings back.'
        : 'Only commits you make in Still, also in its terminal. Git in other programs keeps its own settings.'}</small></span>
      <Segmented label="Use this name and signing for" value={identity.everywhere ? 'all' : 'still'} onChange={value => { void useEverywhere(value === 'all') }}
        options={[{ value: 'still', label: 'Commits in Still' }, { value: 'all', label: 'All commits' }]} /></div>}
    {asking && <KeepDialog onAnswer={asking} />}
  </section>
}

/** Asked on a computer where git has no password store (Linux without one): where the sign-in may be kept. */
function KeepDialog({ onAnswer }: { onAnswer: (keep: Keep | null) => void }) {
  const [keep, setKeep] = useState<Keep>('session')
  const choices: { value: Keep; label: string; help: string }[] = [
    { value: 'session', label: 'Until I close Still', help: 'You sign in again next time.' },
    { value: 'file', label: 'In a plain text file', help: 'You stay signed in, but any program you run can read the token in ~/.git-credentials.' },
  ]
  return createPortal(<Modal title="Where should Still keep your sign-in?" className="keep-dialog" onClose={() => onAnswer(null)}>
    <div className="sheet-body"><p className="help">This computer has no password store for Git to use, so Still can’t keep your GitHub token safely.</p>
    <div role="radiogroup" aria-label="Where to keep the sign-in" onKeyDown={event => {
      if (!event.key.startsWith('Arrow')) return
      event.preventDefault()
      const other = keep === 'session' ? 'file' : 'session'
      setKeep(other)
      event.currentTarget.querySelector<HTMLElement>(`[data-keep="${other}"]`)?.focus()
    }}>
      {choices.map(choice => <button key={choice.value} type="button" role="radio" aria-checked={keep === choice.value} tabIndex={keep === choice.value ? 0 : -1}
        data-keep={choice.value} className="pick-row" onClick={() => setKeep(choice.value)}><i /><span><b>{choice.label}</b><small>{choice.help}</small></span></button>)}
    </div>
    <div className="sheet-actions"><button className="text-btn" onClick={() => onAnswer(null)}>Cancel</button><button className="text-btn primary" onClick={() => onAnswer(keep)}>Continue</button></div></div>
  </Modal>, document.body)
}

/** Signs commits with an SSH key of Still's, so GitHub shows them as Verified. Each step is reported
 *  separately (key on this computer, added to GitHub, confirmed by GitHub's own list); "ready" only
 *  when GitHub confirms it. Only the public key is ever shown or copied. */
function SignedCommits({ login, onSigns }: { login: string | null; onSigns: (signs: boolean) => void }) {
  const [signing, setSigning] = useState<Signing | null>(null)
  const [busy, setBusy] = useState<'' | 'turning' | 'adding' | 'checking' | 'protecting'>('')
  const [error, setError] = useState('')
  /** Feedback for the last local action (key made, copied, page opened); cleared by the next one. */
  const [action, setAction] = useState<{ tone: 'ok' | 'error'; text: string } | null>(null)
  /** Runs one Rust command; returns its result, or null if it failed (then nothing is claimed). */
  async function run(kind: typeof busy, work: () => Promise<Signing>): Promise<Signing | null> {
    setBusy(kind); setError(''); setAction(null)
    try { const result = await work(); setSigning(result); return result } catch (problem) { setError(String(problem)); return null } finally { setBusy('') }
  }
  // When Settings opens: what git uses now, then (if signing is on) what GitHub's list says.
  useEffect(() => {
    let live = true
    void invoke<Signing>('git_signing').then(now => {
      if (!live) return
      setSigning(now)
      if (now.enabled) void invoke<Signing>('git_signing_check', { login }).then(checked => { if (live) setSigning(checked) }).catch(() => {})
    }).catch(() => { if (live) setSigning(null) })
    return () => { live = false }
  }, [login])
  async function turn(enable: boolean) {
    const wasOn = Boolean(signing?.enabled)
    const result = await run('turning', () => invoke<Signing>('git_signing_set', { enable, title: 'Still', login }))
    // Only when Rust reports signing really on with a public key (an error returns null).
    if (enable && !wasOn && result?.enabled && result.publicKey.startsWith('ssh-')) setAction({ tone: 'ok', text: 'Signing key ready on this computer: new commits are signed with it.' })
  }
  useEffect(() => onSigns(Boolean(signing?.enabled)), [signing?.enabled, onSigns])
  const view = describeSigning(signing, login)
  const protection = signing?.protection ?? ''
  const stepMark = { done: '✓', failed: '✗', 'not-yet': '○', unknown: '?' } as const
  const stepWord = { done: 'done', failed: 'not done', 'not-yet': 'not yet', unknown: 'not known' } as const
  return <>
    <Toggle label="Sign my commits" description={'Commits show as Verified on GitHub. Still makes a signing key for this' + (login ? ' and adds it to your account.' : '; add it to your GitHub account as a signing key.')}
      checked={Boolean(signing?.enabled)} onChange={value => { if (!busy) void turn(value) }} />
    <p className="help">The key (~/.ssh/still_signing) has no passphrase. It can sign commits but can't sign in or push.</p>
    {busy && <p className="help" role="status">{busy === 'adding' ? 'Adding the key to GitHub, then checking…' : busy === 'checking' ? 'Checking GitHub…' : busy === 'turning' ? 'Working…' : 'Protecting the key file…'}</p>}
    {action && <p className={action.tone === 'error' ? 'form-notice is-error' : 'form-notice'} role={action.tone === 'error' ? 'alert' : 'status'}>{action.text}</p>}
    {signing?.enabled && protection === 'protected' && <p className="help" role="status">Only your account can read the key file.</p>}
    {signing?.enabled && protection.startsWith('needed: ') && <div className="signing-key">
      <p className="help" role="alert">Other accounts on this computer may be able to read the signing key file ({protection.slice('needed: '.length)}). Still hasn't changed it.</p>
      <div className="flex items-center gap-3 mt-1"><button className="text-btn" disabled={Boolean(busy)} onClick={() => { void run('protecting', () => invoke<Signing>('git_signing_protect')) }}>Protect the key file</button></div>
    </div>}
    {view && <div className="signing-key" aria-live="polite">
      <p className="help" role={view.ready ? 'status' : 'alert'}><b>{view.headline.text}</b></p>
      <ul className="help">{view.steps.map(step => <li key={step.label}>{stepMark[step.state]} {step.label} ({stepWord[step.state]})</li>)}</ul>
      {view.notes.map(note => <p key={note.text} className="help" role={note.tone === 'error' ? 'alert' : undefined}>{note.text}</p>)}
      <div className="flex items-center gap-3 mt-1">
        <button className="text-btn" disabled={Boolean(busy)} onClick={() => { void run('checking', async () => {
          const checked = await invoke<Signing>('git_signing_check', { login })
          // A check reports only GitHub's list; keep what the last attempt to add this same key said.
          return { ...checked, github: checked.publicKey === signing?.publicKey ? signing?.github ?? '' : '' }
        }) }}>Check again</button>
        {view.offerRetry && <button className="text-btn" disabled={Boolean(busy)} onClick={() => { void run('adding', () => invoke<Signing>('git_signing_register', { title: 'Still', login })) }}>Try again</button>}
        {view.offerKeyList && <button className="text-btn" onClick={() => { void invoke('open_external', { url: 'https://github.com/settings/keys' }).then(() => setAction({ tone: 'ok', text: 'Opened your SSH and GPG keys on GitHub in your browser. Signing keys are listed under “Signing keys”.' })).catch(() => setAction({ tone: 'error', text: 'Couldn’t open your browser. Go to github.com/settings/keys to see your keys.' })) }}>Open my keys on GitHub</button>}
      </div>
      {view.offerAdd && signing && <>
        <p className="help">To add it yourself (if it isn’t already there): on GitHub, Settings → SSH and GPG keys → New SSH key, choose key type <b>Signing Key</b>, paste this public key, then come back and choose Check again.</p>
        <div className="path-box"><span className="truncate flex-1 font-mono text-[11px]">{signing.publicKey}</span>
          <CopyButton text={signing.publicKey} onCopied={() => setAction({ tone: 'ok', text: 'Public key copied. It is safe to share; the private key never leaves this computer.' })} onFailed={() => setAction({ tone: 'error', text: 'Couldn’t copy. Select the key text above and copy it yourself.' })} />
          <button className="text-btn" onClick={() => { void invoke('open_external', { url: 'https://github.com/settings/ssh/new' }).then(() => setAction({ tone: 'ok', text: 'Opened GitHub’s “Add new SSH key” page in your browser. Choose key type “Signing Key”.' })).catch(() => setAction({ tone: 'error', text: 'Couldn’t open your browser. Go to github.com/settings/ssh/new.' })) }}>Open GitHub</button></div>
      </>}
    </div>}
    {error && <p className="form-notice is-error" role="alert">{error}</p>}
  </>
}

/** A Copy button that says "Copied" on itself for a moment, so it's clear the click worked. */
function CopyButton({ text, onCopied, onFailed }: { text: string; onCopied?: () => void; onFailed?: () => void }) {
  const [state, setState] = useState<'idle' | 'copied' | 'failed'>('idle')
  const timer = useRef(0)
  useEffect(() => () => clearTimeout(timer.current), [])
  const copy = () => {
    clearTimeout(timer.current)
    void clipboard.write(text).then(() => { setState('copied'); onCopied?.() }).catch(() => { setState('failed'); onFailed?.() })
      .finally(() => { timer.current = window.setTimeout(() => setState('idle'), 1800) })
  }
  return <button className={'text-btn copy-btn' + (state === 'copied' ? ' is-copied' : state === 'failed' ? ' is-failed' : '')} onClick={copy} aria-live="polite">
    {state === 'copied' ? <><Icon glyph={Check} size={13} /> Copied</> : state === 'failed' ? 'Couldn’t copy' : <><Icon glyph={Copy} size={13} /> Copy</>}
  </button>
}

function UpdateCheck() {
  const { settings, update } = useSettings()
  const [state, setState] = useState<'idle' | 'checking' | 'current' | 'error'>('idle')
  return <div className="mt-3">
    <div className="flex items-center gap-3">
      <button className="text-btn" disabled={state === 'checking'} onClick={() => {
        setState('checking')
        void findUpdate().then(found => {
          if (found) { dispatchEvent(new CustomEvent('still-update', { detail: found })); setState('idle') }
          else setState('current')
        }).catch(() => setState('error'))
      }}>{state === 'checking' ? 'Checking…' : 'Check for updates'}</button>
      <span className="help">{state === 'current' ? 'You have the newest build.' : state === 'error' ? "Couldn't reach GitHub. The repository needs to be public for updates." : ''}</span>
    </div>
    <Toggle label="Check for updates automatically" description="Looks for a newer build when Still starts and every few hours. Updates install only when you choose Restart to update." checked={settings.autoUpdate} onChange={value => update({ autoUpdate: value })} />
  </div>
}

const repository = 'https://github.com/Yuyao24/still-ide'

function About({ notify }: { notify: (message: unknown) => void }) {
  const [paths, setPaths] = useState<AppPaths | null>(null)
  const [plan, setPlan] = useState<PlanItem[] | null>(null)
  const [loading, setLoading] = useState(false)
  const [confirm, setConfirm] = useState('')
  useEffect(() => { if (desktop) void home.paths().then(setPaths).catch(notify) }, [])
  const grouped = useMemo(() => ({
    remove: plan?.filter(item => item.action === 'remove' || item.action === 'package') ?? [],
    keep: plan?.filter(item => item.action === 'keep') ?? [],
    rescue: plan?.filter(item => item.action === 'rescue') ?? [],
  }), [plan])
  async function inspect() {
    setLoading(true)
    try { setPlan(await home.uninstallPlan()) } catch (error) { notify(error) } finally { setLoading(false) }
  }
  return <>
    <section className="settings-group">
      <h3>Still {paths?.version ?? ''}</h3>
      <p className="help">A keyboard-centric editor for Python, Java and more, built with Tauri, Rust and React.</p>
      <p className="help mt-2"><a className="about-link" href={repository} onClick={event => {
        event.preventDefault()
        if (desktop) void invoke('open_external', { url: repository }).catch(notify)
        else window.open(repository, '_blank', 'noopener')
      }}>Still on GitHub ↗</a> · source code, releases and issues</p>
      {desktop && <UpdateCheck />}
      {paths && <>
        <p className="settings-caption mt-4">Still keeps its own data here</p>
        {paths.directories.map(dir => <div key={dir} className="path-box mb-1"><span className="truncate flex-1 font-mono text-[11px]">{dir}</span>
          <IconButton glyph={Copy} label="Copy path" onClick={() => { void navigator.clipboard.writeText(dir) }} /></div>)}
      </>}
    </section>
    <section className="settings-group danger-zone">
      <h3>Uninstall Still</h3>
      <p className="help mb-3">Removes the app and everything it stored on this computer: settings, themes, saved servers, caches, web view storage, shortcuts and installer entries. Your projects folder and every project are left exactly where they are. Your SSH keys and ~/.ssh files are never touched.</p>
      {!desktop && <p className="help">Uninstalling is available in the desktop app. You can also run the scripts in the uninstall folder of the source code.</p>}
      {desktop && !plan && <button className="text-btn danger" onClick={() => { void inspect() }} disabled={loading}><Icon glyph={Trash2} size={13} />{loading ? 'Checking this computer…' : 'Review what will be removed…'}</button>}
      {plan && <div className="uninstall-plan">
        <p className="settings-caption">Will be removed</p>
        {grouped.remove.length ? grouped.remove.map(item => <p key={item.detail} className="plan-item remove"><Icon glyph={X} size={12} />{item.action === 'package' ? 'Installed program: ' + item.detail : item.detail}</p>)
          : <p className="help">Nothing installed was found besides this running copy.</p>}
        {grouped.rescue.map(item => <p key={item.detail} className="plan-item"><Icon glyph={FolderOpen} size={12} />Moved to safety first: {item.detail}</p>)}
        <p className="settings-caption mt-3">Kept</p>
        {grouped.keep.map(item => <p key={item.detail} className="plan-item keep"><Icon glyph={Check} size={12} />{item.detail}</p>)}
        <p className="plan-item keep"><Icon glyph={Check} size={12} />Every project folder, your SSH keys, Git, Python, Java and Node</p>
        <label className="field-label mt-4">Type <b>uninstall</b> to confirm
          <input className="field mt-1" value={confirm} onChange={event => setConfirm(event.target.value)} spellCheck={false} autoComplete="off" /></label>
        <div className="flex gap-2 mt-2">
          <button className="text-btn" onClick={() => { setPlan(null); setConfirm('') }}>Cancel</button>
          <button className="text-btn primary danger" disabled={confirm.trim().toLowerCase() !== 'uninstall'}
            onClick={() => { void home.uninstall(confirm).catch(notify) }}><Icon glyph={Trash2} size={13} />Quit and uninstall</button>
        </div>
        <p className="help mt-2">Still closes, finishes removing itself in the background, and shows a notification when done.</p>
      </div>}
    </section>
  </>
}
