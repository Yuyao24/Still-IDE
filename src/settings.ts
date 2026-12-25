import { createContext, useContext } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { type Theme, applySyntax, applyTheme, findTheme, presets , resolve as resolveTheme } from './themes'
import { desktop } from './bridge'
import { type Snippet, setCustomSnippets } from './completion'
import { type BadSetting, badSettings, clean, lostSettings } from './settingsCheck'
import { type SpellVariant, setSpellVariant, setSpellWords } from './spell'
import { watchSave } from './notices'

export interface Settings {
  theme: string
  followSystem: boolean
  lightTheme: string
  darkTheme: string
  customThemes: Theme[]
  uiFontSize: number
  editorFont: string
  editorFontSize: number
  editorLineHeight: number
  ligatures: boolean
  tabSize: 'auto' | 2 | 4 | 8
  wordWrap: boolean
  lineNumbers: boolean
  highlightLine: boolean
  autoSave: 'off' | 'delay' | 'blur'
  diffLayout: 'inline' | 'split'
  terminalShell: string
  terminalFontSize: number
  terminalCursor: 'block' | 'bar' | 'underline'
  newProjectTemplate: string
  newProjectGit: boolean
  confirmDelete: boolean
  idleMinutes: number
  smoothCaret: boolean
  journal: boolean
  autocomplete: boolean
  autoUpdate: boolean
  aiProvider: 'anthropic' | 'ollama' | 'github' | 'openai' | 'gemini' | 'deepseek' | 'kimi'
  /** The chosen chat model for OpenAI, Gemini, DeepSeek and Kimi. */
  compatModels: Partial<Record<'openai' | 'gemini' | 'deepseek' | 'kimi' | 'github', string>>
  aiModel: string
  aiEffort: 'low' | 'medium' | 'high'
  ollamaUrl: string
  ollamaModel: string
  aiAutoApprove: boolean
  githubModel: string
  aiComplete: boolean
  aiCompleteProvider: 'anthropic' | 'ollama' | 'github' | 'openai' | 'gemini' | 'deepseek' | 'kimi'
  aiCompleteModel: string
  /** Legacy: one syntax palette for both kinds. */
  syntaxTheme: string
  /** The code colours for dark and for light themes ('' = the editor theme's own). */
  syntaxDark: string
  syntaxLight: string
  cursorStyle: 'line' | 'block' | 'underline'
  cursorBlink: boolean
  occurrences: boolean
  whitespace: 'none' | 'trailing' | 'all'
  indentGuides: boolean
  closeBrackets: boolean
  scrollPastEnd: boolean
  folding: boolean
  errors: boolean
  gitGutter: boolean
  trimOnSave: boolean
  finalNewline: boolean
  reduceMotion: boolean
  /** How tightly the interface is spaced. */
  density: 'compact' | 'comfortable' | 'roomy'
  /** With the left sidebar hidden, the code sits in the middle of the window, or stays at the left. */
  centerCode: boolean
  /** Vim or Emacs keys in the editor, on top of Still's own. */
  editorKeymap: 'default' | 'vim' | 'emacs'
  /** The first-run introduction has been seen (or skipped). */
  introSeen: boolean
  autoHideTopBar: boolean
  settingsVersion: number
  /** Shown on Home: “Good morning, Name.” (empty: no name). */
  userName: string
  /** Focus mode keeps the line you're on in the middle of the screen. */
  focusCenter: boolean
  /** The Client ID of a GitHub OAuth app (with device flow on), for signing in through the browser. */
  githubClientId: string
  newProjectReadme: boolean
  newProjectRequirements: boolean
  openOnStart: 'last' | 'readme'
  formatOnSave: boolean
  /** A small map of the file beside each editor (its own strip, not the right bar). */
  minimap: boolean
  /** Line guide: 0 off, -1 match the formatter's line length, or a column. */
  lineGuide: number
  /** Formatting (Settings → Formatting); a project's own config file wins. */
  javaFormatStyle: 'google' | 'aosp'
  pythonLineLength: number
  pythonIndent: number
  pythonQuotes: 'double' | 'single' | 'preserve'
  webIndent: number
  webTabs: boolean
  webSemicolons: boolean
  webQuotes: 'double' | 'single'
  webPrintWidth: number
  webTrailingCommas: 'all' | 'es5' | 'none'
  cStyle: 'LLVM' | 'Google' | 'Chromium' | 'Mozilla' | 'WebKit' | 'Microsoft' | 'GNU'
  cIndent: number
  rustIndent: number
  inlineBlame: boolean
  /** Fill in __init__ / the constructor when a new class is started. */
  fillConstructors: boolean
  docTemplates: boolean
  autoFString: boolean
  continueComments: boolean
  hotExit: boolean
  shellIntegration: boolean
  spellCheck: boolean
  /** When a file moves or is renamed, offer to update the imports that point at it. */
  updateImports: boolean
  spellWords: string[]
  /** Which English the spell checker accepts: British and American (the default), or one of them. */
  spellLanguage: SpellVariant
  /** Keep the header of the function or class you're in pinned at the top of the editor. */
  stickyScroll: boolean
  /** Load the project's .env file into runs, debugging and tests. */
  loadDotEnv: boolean
  /** When the debugger stops for an exception. */
  pauseOnExceptions: 'uncaught' | 'all' | 'none'
  /** Measure which lines the tests run (pytest-cov) and mark them in the editor. */
  testCoverage: boolean
  /** Show the language server's hints (parameter names, inferred types) in the code. */
  inlayHints: boolean
  /** Shortcut preset and your own keys (action id → key, '' to turn a preset key off). */
  keymap: 'still' | 'vscode' | 'jetbrains'
  keybindings: Record<string, string>
  lintWithRuff: boolean
  /** Start Pyright, jdtls, typescript-language-server and others when they're installed. */
  languageServers: boolean
  customSnippets: Snippet[]
  openLastProject: boolean
  terminalScrollback: number
  terminalCopyOnSelect: boolean
  terminalScreenReader: boolean
}

export const defaults: Settings = {
  theme: 'still-light',
  followSystem: false,
  lightTheme: 'still-light',
  darkTheme: 'still-dark',
  customThemes: [],
  uiFontSize: 13,
  editorFont: '"IBM Plex Mono"',
  editorFontSize: 14,
  editorLineHeight: 1.6,
  ligatures: false,
  tabSize: 'auto',
  wordWrap: true,
  lineNumbers: true,
  highlightLine: true,
  autoSave: 'off',
  diffLayout: 'inline',
  terminalShell: '',
  terminalFontSize: 14,
  terminalCursor: 'block',
  newProjectTemplate: 'python',
  newProjectGit: true,
  confirmDelete: true,
  idleMinutes: 5,
  smoothCaret: true,
  journal: true,
  autocomplete: true,
  autoUpdate: true,
  aiProvider: 'anthropic',
  compatModels: {},
  aiModel: 'claude-opus-5-5',
  aiEffort: 'medium',
  ollamaUrl: 'http://localhost:11434',
  ollamaModel: '',
  aiAutoApprove: false,
  githubModel: 'openai/gpt-4.1',
  aiComplete: false,
  aiCompleteProvider: 'anthropic',
  aiCompleteModel: 'claude-opus-5-5',
  syntaxTheme: '',
  syntaxDark: '',
  syntaxLight: '',
  cursorStyle: 'line',
  cursorBlink: true,
  occurrences: true,
  whitespace: 'none',
  indentGuides: true,
  closeBrackets: true,
  scrollPastEnd: false,
  folding: true,
  errors: true,
  gitGutter: true,
  trimOnSave: false,
  finalNewline: false,
  reduceMotion: false,
  density: 'comfortable',
  centerCode: false,
  editorKeymap: 'default',
  introSeen: false,
  autoHideTopBar: false,
  settingsVersion: 3,
  userName: '',
  focusCenter: true,
  githubClientId: '',
  newProjectReadme: true,
  newProjectRequirements: true,
  openOnStart: 'last',
  formatOnSave: false,
  minimap: false,
  lineGuide: -1,
  javaFormatStyle: 'google',
  pythonLineLength: 88,
  pythonIndent: 4,
  pythonQuotes: 'double',
  webIndent: 2,
  webTabs: false,
  webSemicolons: true,
  webQuotes: 'double',
  webPrintWidth: 80,
  webTrailingCommas: 'all',
  cStyle: 'LLVM',
  cIndent: 2,
  rustIndent: 4,
  inlineBlame: true,
  fillConstructors: true,
  docTemplates: true,
  autoFString: true,
  continueComments: false,
  hotExit: true,
  shellIntegration: true,
  spellCheck: true,
  updateImports: true,
  spellWords: [],
  spellLanguage: 'both',
  stickyScroll: true,
  loadDotEnv: true,
  pauseOnExceptions: 'uncaught',
  testCoverage: false,
  inlayHints: true,
  keymap: 'still',
  keybindings: {},
  lintWithRuff: true,
  languageServers: true,
  customSnippets: [],
  openLastProject: false,
  terminalScrollback: 5000,
  terminalCopyOnSelect: false,
  terminalScreenReader: false,
}

export const editorFonts = [
  { label: 'IBM Plex Mono', value: '"IBM Plex Mono"' },
  { label: 'JetBrains Mono', value: '"JetBrains Mono Variable"' },
  { label: 'System monospace', value: 'ui-monospace, SFMono-Regular, Menlo' },
  { label: 'Cascadia Code', value: '"Cascadia Code", "Cascadia Mono"' },
  { label: 'Fira Code', value: '"Fira Code"' },
  { label: 'Consolas', value: 'Consolas' },
  { label: 'Menlo', value: 'Menlo' },
]

const cacheKey = 'still.settings'

export function merge(value: unknown): Settings {
  const stored = value && typeof value === 'object' && !Array.isArray(value) ? value as Partial<Settings> : {}
  const merged = { ...defaults, ...stored }
  // Version 2: word suggestions became smart and on by default; AI completion is its own setting.
  if (typeof stored.settingsVersion !== 'number' || stored.settingsVersion < 2) { merged.autocomplete = true; merged.settingsVersion = 2 }
  // Version 3: the line guide is on by default (at the formatter's line length).
  if (merged.settingsVersion < 3) { if (!merged.lineGuide) merged.lineGuide = -1; merged.settingsVersion = 3 }
  // Version 4: the background picture and window transparency are gone; drop what they kept (a picture is large).
  if (merged.settingsVersion < 4) {
    for (const key of ['backgroundImage', 'backgroundFade', 'backgroundTint', 'backgroundTintStrength', 'translucency', 'translucencyStyle']) delete (merged as unknown as Record<string, unknown>)[key]
    merged.settingsVersion = 4
  }
  // Someone who already used Still before the introduction existed doesn't get it at startup.
  if (stored.settingsVersion && stored.introSeen === undefined) merged.introSeen = true
  return clean(merged, defaults)
}

/** Synchronous first read from the web view cache, so the first paint uses the right theme. */
export function cachedSettings(): Settings {
  try {
    const legacy = localStorage.getItem('still.theme')
    const cached = localStorage.getItem(cacheKey)
    if (cached) return merge(JSON.parse(cached))
    if (legacy === 'light') return { ...defaults, theme: 'still-light' }
  } catch { /* storage unavailable */ }
  return defaults
}

/** The settings as they are kept, unchecked: the settings file, or the web view's cache. */
async function storedSettings(): Promise<unknown> {
  if (desktop) {
    try {
      const stored = await invoke<Record<string, unknown>>('settings_get')
      if (stored && Object.keys(stored).length) return stored
    } catch { /* fall back to the cache */ }
  }
  try { return JSON.parse(localStorage.getItem(cacheKey) ?? 'null') } catch { return null }
}

/** `bad`: values Still can't open a project with. Nothing may be saved until the person has decided.
 *  `lost`: what else in them couldn't be used, in words ('' for nothing). */
export async function loadSettings(): Promise<{ settings: Settings; bad: BadSetting[]; lost: string }> {
  const stored = await storedSettings()
  return stored ? { settings: merge(stored), bad: badSettings(stored, defaults), lost: lostSettings(stored, defaults) } : { settings: cachedSettings(), bad: [], lost: '' }
}

/** Puts the default in place of the unusable settings, or of all of them, and saves. Reads the settings
 *  file again first, as it may have been changed by hand from the error screen. */
export async function repairSettings(which: 'bad' | 'all') {
  clearTimeout(timer)
  if (desktop) await invoke('settings_reload')
  const { settings } = await loadSettings()
  const repaired = which === 'all' ? { ...defaults, settingsVersion: settings.settingsVersion, introSeen: settings.introSeen } : settings
  if (desktop) await invoke('settings_set', { settings: repaired })
  localStorage.setItem(cacheKey, JSON.stringify(repaired))
}

let timer: ReturnType<typeof setTimeout> | undefined
export function saveSettings(settings: Settings) {
  try { localStorage.setItem(cacheKey, JSON.stringify(settings)) } catch { /* storage unavailable */ }
  if (!desktop) return
  clearTimeout(timer)
  timer = setTimeout(() => { void watchSave('settings', invoke('settings_set', { settings }), 'Your settings couldn’t be saved', 'What you change now is lost when Still closes.') }, 250)
}

export function activeTheme(settings: Settings, systemDark: boolean): Theme {
  const id = settings.followSystem ? (systemDark ? settings.darkTheme : settings.lightTheme) : settings.theme
  return findTheme(id, settings.customThemes)
}

/** The theme whose code colours are used, when it isn't the editor theme itself. Only themes of the same kind (light or dark) apply. */
export function syntaxThemeFor(settings: Settings, theme: Theme): Theme | null {
  const id = syntaxIdFor(settings, theme.kind)
  if (!id || id === theme.id) return null
  const found = [...presets, ...settings.customThemes].find(item => item.id === id)
  return found && found.kind === theme.kind ? found : null
}
/** The chosen code-colour theme for dark or light ('' = follow the editor theme). */
export function syntaxIdFor(settings: Settings, kind: 'dark' | 'light'): string {
  const own = kind === 'dark' ? settings.syntaxDark : settings.syntaxLight
  if (own) return own
  const legacy = settings.syntaxTheme && [...presets, ...settings.customThemes].find(item => item.id === settings.syntaxTheme)
  return legacy && legacy.kind === kind ? legacy.id : ''
}

let editorFont = ''
export function applySettings(settings: Settings, systemDark: boolean) {
  const theme = activeTheme(settings, systemDark)
  applyTheme(theme)
  const syntax = syntaxThemeFor(settings, theme)
  if (syntax) applySyntax(syntax)
  const root = document.documentElement.style
  root.setProperty('--ui-font-size', settings.uiFontSize + 'px')
  root.setProperty('--font-mono', settings.editorFont + ', ui-monospace, Consolas, monospace')
  root.setProperty('--editor-font-size', settings.editorFontSize + 'px')
  root.setProperty('--editor-line-height', String(settings.editorLineHeight))
  root.setProperty('--ligatures', settings.ligatures ? 'contextual common-ligatures' : 'none')
  root.setProperty('--font-features', settings.ligatures ? '"liga" 1, "calt" 1' : '"liga" 0, "calt" 0')
  const classes = document.documentElement.classList
  const resolved = resolveTheme(theme).colors
  classes.toggle('theme-dark', theme.kind === 'dark')
  const solid = resolved.editor
  root.setProperty('--editor-solid', solid)
  // A new editor font size, line height or font: open editors measure their lines again (their gutters and
  // highlights would otherwise keep the old heights).
  const font = [settings.editorFontSize, settings.editorLineHeight, settings.editorFont, settings.ligatures].join('|')
  if (font !== editorFont) { const first = !editorFont; editorFont = font; if (!first) dispatchEvent(new Event('still-editor-font')) }
  classes.toggle('smooth-caret', settings.smoothCaret)
  classes.toggle('cursor-block', settings.cursorStyle === 'block')
  classes.toggle('cursor-underline', settings.cursorStyle === 'underline')
  classes.toggle('reduce-motion', settings.reduceMotion)
  classes.toggle('density-compact', settings.density === 'compact')
  classes.toggle('density-roomy', settings.density === 'roomy')
  watchKeyRepeat()
  setCustomSnippets(settings.customSnippets)
  setSpellWords(Array.isArray(settings.spellWords) ? settings.spellWords : [])
  setSpellVariant(['both', 'uk', 'us'].includes(settings.spellLanguage) ? settings.spellLanguage : 'both')
  return theme
}

export interface SettingsContextValue {
  settings: Settings
  theme: Theme
  update: (change: Partial<Settings>) => void
}

export const SettingsContext = createContext<SettingsContextValue>({ settings: defaults, theme: findTheme('still-dark', []), update: () => {} })
export const useSettings = () => useContext(SettingsContext)

let watching = false
/** Marks the page while a key auto-repeats, so the gliding caret can keep up. */
function watchKeyRepeat() {
  if (watching) return
  watching = true
  const root = document.documentElement
  addEventListener('keydown', event => { if (event.repeat) root.classList.add('caret-repeat') }, true)
  addEventListener('keyup', () => requestAnimationFrame(() => root.classList.remove('caret-repeat')), true)
  addEventListener('blur', () => root.classList.remove('caret-repeat'))
}
