// Which values each setting can have. Settings come from a file a person, another version or a sync tool
// may have changed, and one impossible value (a tab size of -4) used to leave the window blank.
import type { Settings } from './settings'
import { type Theme, isHex, presets } from './themes'

const oneOf = (...values: unknown[]) => (value: unknown) => values.includes(value)
const between = (low: number, high: number) => (value: unknown) => typeof value === 'number' && value >= low && value <= high
const whole = (low: number, high: number) => (value: unknown) => Number.isInteger(value) && between(low, high)(value)
const isRecord = (value: unknown): value is Record<string, unknown> => Boolean(value) && typeof value === 'object' && !Array.isArray(value)
const isObject = (value: unknown) => Boolean(value) && typeof value === 'object'
const providers = oneOf('anthropic', 'ollama', 'openai', 'gemini', 'deepseek', 'kimi')

/** Settings with fewer possible values than their type. The rest are checked against their default's type. */
const allowed: Partial<Record<keyof Settings, (value: unknown) => boolean>> = {
  uiFontSize: between(8, 32), editorFontSize: between(6, 72), editorLineHeight: between(1, 4), terminalFontSize: between(6, 72),
  tabSize: oneOf('auto', 2, 4, 8),
  autoSave: oneOf('off', 'delay', 'blur'), diffLayout: oneOf('inline', 'split'), terminalCursor: oneOf('block', 'bar', 'underline'),
  idleMinutes: between(0, 1440), aiProvider: providers, aiCompleteProvider: providers, aiEffort: oneOf('low', 'medium', 'high'),
  cursorStyle: oneOf('line', 'block', 'underline'), whitespace: oneOf('none', 'trailing', 'all'),
  density: oneOf('compact', 'comfortable', 'roomy'), editorKeymap: oneOf('default', 'vim', 'emacs'), openOnStart: oneOf('last', 'readme'),
  lineGuide: whole(-1, 1000), javaFormatStyle: oneOf('google', 'aosp'), pythonQuotes: oneOf('double', 'single', 'preserve'),
  pythonLineLength: whole(20, 1000), pythonIndent: whole(1, 16), webIndent: whole(1, 16), webPrintWidth: whole(20, 1000), cIndent: whole(1, 16), rustIndent: whole(1, 16),
  webQuotes: oneOf('double', 'single'), webTrailingCommas: oneOf('all', 'es5', 'none'),
  cStyle: oneOf('LLVM', 'Google', 'Chromium', 'Mozilla', 'WebKit', 'Microsoft', 'GNU'),
  spellLanguage: oneOf('both', 'uk', 'us'), pauseOnExceptions: oneOf('uncaught', 'all', 'none'), keymap: oneOf('still', 'vscode', 'jetbrains'),
  terminalScrollback: whole(0, 1_000_000),
}

/** Can Still work with this value? (Lists and maps can be: their unusable entries are left out by `clean`.) */
export function usable(key: keyof Settings, value: unknown, defaults: Settings): boolean {
  const rule = allowed[key]
  if (rule) return rule(value)
  const standard = defaults[key]
  if (Array.isArray(standard)) return Array.isArray(value)
  if (isRecord(standard)) return isRecord(value)
  return typeof value === typeof standard && (typeof value !== 'number' || Number.isFinite(value))
}

const strings = (value: Record<string, unknown>) => Object.fromEntries(Object.entries(value).filter(([, item]) => typeof item === 'string')) as Record<string, string>

const coreColors = ['editor', 'panel', 'line', 'ink', 'muted', 'accent', 'green', 'amber', 'red', 'keyword', 'string', 'number', 'type', 'function', 'comment'] as const

/** A saved theme with every colour usable: a core one that is missing or unreadable comes from the standard
 *  theme of its kind; the others are derived (themes.ts). */
function wholeTheme(value: unknown): Theme[] {
  if (!isRecord(value) || typeof value.id !== 'string') return []
  const kind = value.kind === 'light' ? 'light' : 'dark'
  const base = presets.find(theme => theme.id === 'still-' + kind)!
  const usableColors = (colors: unknown) => isRecord(colors) ? Object.fromEntries(Object.entries(strings(colors)).filter(([, color]) => isHex(color))) : {}
  return [{
    ...value, id: value.id, name: typeof value.name === 'string' ? value.name : 'Custom theme', kind,
    colors: { ...Object.fromEntries(coreColors.map(key => [key, base.colors[key]])), ...usableColors(value.colors) } as unknown as Theme['colors'],
    ...(value.terminal === undefined ? {} : { terminal: usableColors(value.terminal) }),
  }]
}

/** The settings with every unusable value replaced by its default. */
export function clean(settings: Settings, defaults: Settings): Settings {
  const result = { ...settings }
  const set = (key: keyof Settings, value: unknown) => { (result as unknown as Record<string, unknown>)[key] = value }
  // The model belongs to its provider (GitHub Models, which has closed, was one).
  if (!usable('aiCompleteProvider', result.aiCompleteProvider, defaults)) set('aiCompleteModel', defaults.aiCompleteModel)
  for (const key of Object.keys(defaults) as (keyof Settings)[]) if (!usable(key, result[key], defaults)) set(key, defaults[key])
  result.customThemes = result.customThemes.flatMap(wholeTheme)
  result.spellWords = result.spellWords.filter(word => typeof word === 'string')
  result.customSnippets = result.customSnippets.filter(item => isRecord(item) && typeof item.prefix === 'string' && typeof item.body === 'string')
    .map(item => ({ ...item, description: typeof item.description === 'string' ? item.description : '', language: typeof item.language === 'string' ? item.language : 'any' }))
  result.keybindings = strings(result.keybindings)
  result.compatModels = strings(result.compatModels)
  return result
}

/** A stored value Still can't open a project with. The person is asked before it changes (ErrorScreen). */
export interface BadSetting { key: keyof Settings; message: string; fix: string }

export function badSettings(stored: unknown, defaults: Settings): BadSetting[] {
  if (!isRecord(stored) || stored.tabSize === undefined || usable('tabSize', stored.tabSize, defaults)) return []
  const value = typeof stored.tabSize === 'number' ? String(stored.tabSize).replace('-', '\u2212') : JSON.stringify(stored.tabSize)
  return [{ key: 'tabSize', message: 'Tab size is set to ' + (value.length > 40 ? value.slice(0, 40) + '…' : value) + '. It has to be Auto, 2, 4 or 8.', fix: 'Use Auto' }]
}

/** What else in the stored settings can't be used, in words, or '' when nothing is lost. */
export function lostSettings(stored: unknown, defaults: Settings): string {
  if (!isRecord(stored)) return ''
  const size = (value: unknown) => Object.keys(value as object).length
  const present = (Object.keys(defaults) as (keyof Settings)[]).filter(key => key !== 'tabSize' && stored[key] !== undefined)
  const reset = present.filter(key => !usable(key, stored[key], defaults))
  const cleaned = clean({ ...defaults, ...stored } as Settings, defaults)
  const trimmed = present.filter(key => !reset.includes(key) && isObject(stored[key]) && size(cleaned[key]) < size(stored[key]))
  return [
    reset.length ? 'Still can’t use the stored value of ' + reset.join(', ') + ' and goes back to the default.' : '',
    trimmed.length ? 'Some entries in ' + trimmed.join(', ') + ' can’t be used and are left out.' : '',
  ].filter(Boolean).join(' ')
}
