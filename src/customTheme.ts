// Custom themes: building one from the colours picked in the theme window, and the settings that change
// when one is saved or deleted. A theme shows 19 colours to edit; the rest (hover, the current line,
// the terminal's palette…) follow from those, so a change never leaves an old shade behind.

import type { Settings } from './settings'
import { type TerminalColors, type Theme, type ThemeColors, type ThemeKind, editableColors, presets, resolve, syntaxKeys } from './themes'

export type ColorKey = keyof ThemeColors
export type Edits = Partial<Record<ColorKey, string>>

/** What each colour that isn't shown is made from. */
const madeFrom: [ColorKey, ColorKey[]][] = [
  ['rail', ['panel', 'editor']], ['drawer', ['editor', 'panel']], ['hover', ['panel', 'ink']], ['secondary', ['ink', 'muted']], ['icon', ['muted']],
  ['accentFill', ['editor', 'accent']], ['accentBorder', ['editor', 'accent']], ['currentLine', ['editor', 'ink']], ['indentGuide', ['editor', 'ink']],
  ['textSelection', ['editor', 'accent']], ['occurrence', ['editor', 'accent']], ['occurrenceBorder', ['editor', 'accent']],
]
const terminalFrom: [keyof TerminalColors, keyof TerminalColors, ColorKey][] = [
  ['black', 'brightBlack', 'editor'], ['red', 'brightRed', 'red'], ['green', 'brightGreen', 'green'], ['yellow', 'brightYellow', 'amber'],
  ['blue', 'brightBlue', 'function'], ['magenta', 'brightMagenta', 'keyword'], ['cyan', 'brightCyan', 'operator'], ['white', 'brightWhite', 'ink'],
]

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()

/** The editable colours in which two themes differ. */
export function changedColors(theme: Theme, from: Theme): ColorKey[] {
  const mine = resolve(theme).colors, theirs = resolve(from).colors
  return editableColors.filter(({ key }) => !same(mine[key], theirs[key])).map(({ key }) => key)
}

/** `origin` with some of its colours replaced. */
export function compose(origin: Theme, edits: Edits): Theme {
  const full = resolve(origin).colors
  // The shown colours are fixed by name, so changing one never moves another.
  const colors: ThemeColors = { ...origin.colors, bar: full.bar, selection: full.selection, variable: full.variable, operator: full.operator }
  const changed = new Set<ColorKey>()
  for (const { key } of editableColors) {
    const value = edits[key]
    if (value && !same(value, full[key])) { colors[key] = value; changed.add(key) }
  }
  for (const [key, sources] of madeFrom) {
    const value = origin.colors[key]
    if (!value || !sources.some(source => changed.has(source))) continue
    // The same as one of its sources (a rail like the panels): it stays the same. Otherwise it's worked out again.
    const twin = sources.find(source => same(full[source], value))
    if (twin) colors[key] = colors[twin]!
    else delete colors[key]
  }
  // Properties, tags and attributes keep their own colour unless it was one of the edited ones.
  for (const key of ['property', 'tag', 'attribute'] as const) {
    const value = origin.colors[key]
    const twin = value && syntaxKeys.find(source => changed.has(source) && same(full[source], value))
    if (twin) colors[key] = colors[twin]
  }
  const terminal = origin.terminal && { ...origin.terminal }
  if (terminal) for (const [key, bright, source] of terminalFrom) if (changed.has(source)) { delete terminal[key]; delete terminal[bright] }
  return { ...origin, colors, terminal }
}

/** `name`, with a number after it if another theme already has it. */
export function uniqueName(name: string, customThemes: Theme[], except?: string) {
  const taken = new Set([...presets, ...customThemes].filter(item => item.id !== except).map(item => item.name.trim().toLowerCase()))
  const tidy = name.trim()
  if (!taken.has(tidy.toLowerCase())) return tidy
  for (let number = 2; ; number++) if (!taken.has((tidy + ' ' + number).toLowerCase())) return tidy + ' ' + number
}

const slotOf = (kind: ThemeKind) => kind === 'dark' ? 'darkTheme' as const : 'lightTheme' as const
const plain = (kind: ThemeKind) => kind === 'dark' ? 'still-dark' : 'still-light'

/** The settings that make `id` the theme in use (in its light or dark slot when following the system). */
export const themeSlots = (settings: Settings, id: string, kind: ThemeKind): Partial<Settings> => settings.followSystem ? { [slotOf(kind)]: id } : { theme: id }

/** Adds a theme and starts using it, or saves changes to one. */
export function saveTheme(settings: Settings, theme: Theme, activeId: string): Partial<Settings> {
  const before = settings.customThemes.find(item => item.id === theme.id)
  const change: Partial<Settings> = {
    customThemes: before ? settings.customThemes.map(item => item.id === theme.id ? theme : item) : [...settings.customThemes, theme],
  }
  if (!before || activeId === theme.id) Object.assign(change, themeSlots(settings, theme.id, theme.kind))
  // Based on a theme of the other kind now: it leaves the slot it was in.
  const other = theme.kind === 'dark' ? 'light' : 'dark'
  if (settings[slotOf(other)] === theme.id) change[slotOf(other)] = plain(other)
  // Code colours chosen from another theme would hide the ones just made here.
  const code = !before || (activeId === theme.id && changedColors(theme, before).some(key => (syntaxKeys as readonly string[]).includes(key)))
  if (code) Object.assign(change, { [theme.kind === 'dark' ? 'syntaxDark' : 'syntaxLight']: '', syntaxTheme: '' })
  return change
}

/** The theme Still goes back to when a custom one is deleted: the one it was based on, if that's of the same kind. */
export function fallbackFor(theme: Theme, customThemes: Theme[], kind: ThemeKind = theme.kind): Theme {
  const base = theme.basedOn ? [...presets, ...customThemes].find(item => item.id === theme.basedOn && item.id !== theme.id) : undefined
  return base?.kind === kind ? base : presets.find(item => item.id === plain(kind))!
}

export function removeTheme(settings: Settings, theme: Theme): Partial<Settings> {
  const back = (kind: ThemeKind) => fallbackFor(theme, settings.customThemes, kind).id
  return {
    customThemes: settings.customThemes.filter(item => item.id !== theme.id),
    ...(settings.theme === theme.id ? { theme: back(theme.kind) } : {}),
    ...(settings.darkTheme === theme.id ? { darkTheme: back('dark') } : {}),
    ...(settings.lightTheme === theme.id ? { lightTheme: back('light') } : {}),
    ...(settings.syntaxDark === theme.id ? { syntaxDark: '' } : {}),
    ...(settings.syntaxLight === theme.id ? { syntaxLight: '' } : {}),
  }
}
