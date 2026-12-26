// Theme presets and the token system. A theme only has to name its core
// colors; everything else (hover, selection, drawer tones, terminal palette)
// is derived so custom themes stay consistent with the presets.

export type ThemeKind = 'dark' | 'light'

export interface ThemeColors {
  editor: string; panel: string; line: string; ink: string; muted: string; accent: string
  green: string; amber: string; red: string
  keyword: string; string: string; number: string; type: string; function: string; comment: string
  rail?: string; bar?: string; drawer?: string; hover?: string; selection?: string; secondary?: string; icon?: string
  accentFill?: string; accentBorder?: string; currentLine?: string
  variable?: string; property?: string; operator?: string; tag?: string; attribute?: string; shadow?: string
  textSelection?: string; occurrence?: string; occurrenceBorder?: string; indentGuide?: string
}

export interface TerminalColors {
  black: string; red: string; green: string; yellow: string; blue: string; magenta: string; cyan: string; white: string
  brightBlack?: string; brightRed?: string; brightGreen?: string; brightYellow?: string; brightBlue?: string; brightMagenta?: string; brightCyan?: string; brightWhite?: string
}

export interface Theme {
  id: string
  name: string
  kind: ThemeKind
  colors: ThemeColors
  terminal?: Partial<TerminalColors>
  italicComments?: boolean
  custom?: boolean
  basedOn?: string
}

function rgb(hex: string): [number, number, number, number] {
  let value = hex.trim().replace('#', '')
  if (value.length === 3 || value.length === 4) value = value.split('').map(char => char + char).join('')
  const number = (start: number) => parseInt(value.slice(start, start + 2), 16)
  return [number(0), number(2), number(4), value.length >= 8 ? number(6) / 255 : 1]
}

export function isHex(value: string) { return /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(value.trim()) }

/** Blend `from` toward `to` by `amount` (0–1). */
export function mix(from: string, to: string, amount: number) {
  const a = rgb(from), b = rgb(to)
  const channel = (index: number) => Math.round(a[index] + (b[index] - a[index]) * amount).toString(16).padStart(2, '0')
  return '#' + channel(0) + channel(1) + channel(2)
}

export function luminance(hex: string) {
  const [r, g, b] = rgb(hex).map(value => value / 255)
  const linear = (value: number) => value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
  return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

export function contrast(a: string, b: string) {
  const [light, dark] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (light + .05) / (dark + .05)
}

/** The colour, moved toward the text colour (and past it, if need be) until it reads well on the background: 4.5:1. */
export function readable(color: string, ink: string, background: string) {
  const furthest = luminance(background) > .18 ? '#000000' : '#ffffff'
  for (const [from, to] of [[color, ink], [ink, furthest]]) {
    for (let amount = 0; amount <= 20; amount++) {
      const next = amount ? mix(from, to, amount / 20) : from
      if (contrast(next, background) >= 4.5) return next
    }
  }
  return furthest
}

export type ResolvedColors = Required<ThemeColors>

export function resolve(theme: Theme): { colors: ResolvedColors; terminal: Required<TerminalColors> } {
  const c = theme.colors
  const dark = theme.kind === 'dark'
  // Themes whose accent is just the text colour get a soft blue for text selection.
  const tint = c.accent.toLowerCase() === c.ink.toLowerCase() || luminance(c.accent) < .02 || luminance(c.accent) > .9 ? (dark ? '#5b8def' : '#3d6fd9') : c.accent
  const colors: ResolvedColors = {
    ...c,
    rail: c.rail ?? mix(c.editor, c.panel, .55),
    bar: c.bar ?? mix(c.editor, c.panel, .8),
    drawer: c.drawer ?? mix(c.editor, c.panel, .4),
    hover: c.hover ?? mix(c.panel, c.ink, dark ? .07 : .06),
    selection: c.selection ?? mix(c.panel, c.accent, dark ? .2 : .13),
    secondary: c.secondary ?? mix(c.ink, c.muted, .45),
    icon: c.icon ?? c.muted,
    accentFill: c.accentFill ?? mix(c.editor, c.accent, dark ? .2 : .12),
    accentBorder: c.accentBorder ?? mix(c.editor, c.accent, dark ? .38 : .3),
    currentLine: c.currentLine ?? mix(c.editor, c.ink, dark ? .035 : .03),
    variable: c.variable ?? c.ink,
    property: c.property ?? c.variable ?? c.ink,
    operator: c.operator ?? mix(c.ink, c.muted, .45),
    tag: c.tag ?? c.keyword,
    attribute: c.attribute ?? c.type,
    shadow: c.shadow ?? (dark ? '#00000088' : '#32384633'),
    textSelection: c.textSelection ?? mix(c.editor, tint, dark ? .36 : .22),
    occurrence: c.occurrence ?? mix(c.editor, tint, dark ? .17 : .1),
    occurrenceBorder: c.occurrenceBorder ?? mix(c.editor, tint, dark ? .45 : .38),
    indentGuide: c.indentGuide ?? mix(c.editor, c.ink, dark ? .11 : .09),
  }
  const t = theme.terminal ?? {}
  const base: TerminalColors = {
    black: t.black ?? (dark ? mix(c.editor, c.ink, .18) : mix(c.ink, c.editor, .1)),
    red: t.red ?? c.red, green: t.green ?? c.green, yellow: t.yellow ?? c.amber,
    blue: t.blue ?? c.function, magenta: t.magenta ?? c.keyword, cyan: t.cyan ?? (c.operator ?? c.string),
    white: t.white ?? (dark ? c.ink : mix(c.editor, c.muted, .5)),
  }
  const bright = (value: string) => dark ? mix(value, '#ffffff', .18) : mix(value, '#000000', .12)
  return {
    colors,
    terminal: {
      ...base,
      brightBlack: t.brightBlack ?? c.muted,
      brightRed: t.brightRed ?? bright(base.red), brightGreen: t.brightGreen ?? bright(base.green),
      brightYellow: t.brightYellow ?? bright(base.yellow), brightBlue: t.brightBlue ?? bright(base.blue),
      brightMagenta: t.brightMagenta ?? bright(base.magenta), brightCyan: t.brightCyan ?? bright(base.cyan),
      brightWhite: t.brightWhite ?? (dark ? '#ffffff' : c.ink),
    },
  }
}

const kebab = (key: string) => key.replace(/[A-Z]/g, char => '-' + char.toLowerCase())

/** The colours that make up a syntax theme; everything else belongs to the editor theme. */
export const syntaxKeys = ['keyword', 'string', 'number', 'type', 'function', 'comment', 'variable', 'property', 'operator', 'tag', 'attribute'] as const

/** Paints only the code colours from another theme (Settings → Appearance → Syntax colours). */
export function applySyntax(theme: Theme) {
  const { colors } = resolve(theme)
  const root = document.documentElement
  for (const key of syntaxKeys) root.style.setProperty('--' + kebab(key), colors[key])
  root.style.setProperty('--comment-style', theme.italicComments === false ? 'normal' : 'italic')
}

/** A theme as CSS variables: for the whole app, or for a picture of it in another theme. */
export function themeVariables(theme: Theme): Record<string, string> {
  const { colors } = resolve(theme)
  return {
    // Small text that has to stay readable in every theme: line numbers, and the caption on a chosen card.
    '--line-number': readable(colors.muted, colors.ink, colors.editor),
    '--caption': readable(colors.secondary, colors.ink, colors.accentFill),
    ...Object.fromEntries(Object.entries(colors).map(([key, value]) => ['--' + kebab(key), value])),
    '--comment-style': theme.italicComments === false ? 'normal' : 'italic',
  }
}

export function applyTheme(theme: Theme) {
  const { colors } = resolve(theme)
  const root = document.documentElement
  for (const [key, value] of Object.entries(themeVariables(theme))) root.style.setProperty(key, value)
  root.dataset.theme = theme.kind
  root.style.colorScheme = theme.kind
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', colors.bar)
}

/** Changes the theme with a fade instead of a snap: a cross-fade where the web view can do one, else the colours ease over. */
export function fadeTheme(apply: () => void) {
  const root = document.documentElement
  if (root.classList.contains('reduce-motion')) { apply(); return }
  const view = (document as Document & { startViewTransition?: (callback: () => Promise<void>) => unknown }).startViewTransition
  // (What has a transition of its own would still be on its way when the new picture is taken, and arrive after the rest.
  // Reading a size settles the new colours while that is off; nothing is drawn in between, so they would otherwise start only then.)
  if (view) { view.call(document, () => new Promise<void>(resolve => { root.classList.add('theme-snap'); apply(); setTimeout(() => { void root.offsetWidth; root.classList.remove('theme-snap'); resolve() }, 60) })); return }
  root.classList.add('theme-fading')
  apply()
  setTimeout(() => root.classList.remove('theme-fading'), 300)
}

/** In the order they're shown. The dark and light versions of one theme sit side by side (see `pairs`). */
export const presets: Theme[] = [
  {
    id: 'still-dark', name: 'Still Dark', kind: 'dark',
    colors: {
      editor: '#1c1d20', panel: '#1c1d20', rail: '#1c1d20', bar: '#1c1d20', drawer: '#1c1d20', line: '#2f3034', hover: '#25262a',
      selection: '#33353b', ink: '#d2d2d6', secondary: '#a9a9b0', muted: '#86868e', icon: '#86868e', accent: '#d2d2d6',
      accentFill: '#2a2b30', accentBorder: '#43444b', green: '#93bd93', amber: '#d0a352', red: '#dc8d8d', currentLine: '#222327',
      keyword: '#c49ec4', string: '#b2c08f', number: '#d9a873', type: '#d0bc95', function: '#9dbdb1', comment: '#7e7f88',
      operator: '#a0a0a8', property: '#a7b7cb', variable: '#cfcfd4',
    },
    terminal: { black: '#3a3a40', blue: '#9fb3c8', magenta: '#c9a0c9', cyan: '#9fc1b4' },
  },
  {
    id: 'still-light', name: 'Still Light', kind: 'light',
    colors: {
      editor: '#ffffff', panel: '#ffffff', rail: '#ffffff', bar: '#ffffff', drawer: '#ffffff', line: '#e8e8eb', hover: '#f4f4f5',
      selection: '#ebebee', ink: '#18181b', secondary: '#45454c', muted: '#666670', icon: '#666670', accent: '#18181b',
      accentFill: '#f1f1f3', accentBorder: '#d4d4d8', green: '#3f7d4f', amber: '#a16207', red: '#b03a3a', currentLine: '#f7f7f8',
      keyword: '#7a4a7f', string: '#556b2f', number: '#9a5a1a', type: '#7d5f28', function: '#2f6a5e', comment: '#80808a',
      operator: '#55555c', property: '#3f5a7d', variable: '#202024',
    },
    terminal: { black: '#18181b', white: '#a1a1aa', blue: '#3d5f86', magenta: '#7a4a7f', cyan: '#2f6a5e' },
  },
  {
    id: 'paper-dark', name: 'Paper Dark', kind: 'dark',
    colors: {
      editor: '#201e1a', panel: '#201e1a', bar: '#201e1a', rail: '#201e1a', line: '#35322b', ink: '#d9d3c5',
      muted: '#8f8877', accent: '#d9d3c5', green: '#9bb380', amber: '#d0a352', red: '#d98a78',
      keyword: '#c79ab0', string: '#b0bd86', number: '#d9a873', type: '#d3bb88', function: '#95bcb0', comment: '#837c6c',
      variable: '#d6d0c2', operator: '#a8a190',
    },
  },
  {
    id: 'paper-yellow', name: 'Paper', kind: 'light', // the id is from when it was Paper Yellow; saved settings use it
    colors: {
      textSelection: '#e8dfc4', occurrence: '#f0ead8', occurrenceBorder: '#cfc4a4',
      editor: '#fbfaf5', panel: '#fbfaf5', rail: '#fbfaf5', bar: '#fbfaf5', drawer: '#fbfaf5', line: '#e8e4d9', hover: '#f4f1e8',
      selection: '#ebe7da', ink: '#292620', secondary: '#4d483c', muted: '#746e60', icon: '#746e60', accent: '#2a2516',
      accentFill: '#f1ede2', accentBorder: '#d5cebd', green: '#4b6b2f', amber: '#9a5b0f', red: '#a33a2a', currentLine: '#f6f4ec',
      keyword: '#7b3f5e', string: '#5a6b22', number: '#a0521b', type: '#77591d', function: '#2f5f57', comment: '#8f8878',
      operator: '#5d553e', property: '#3e5878', variable: '#2a2516',
    },
    terminal: { black: '#2a2516', white: '#9a8d68', blue: '#3e5878', magenta: '#7b3f5e', cyan: '#2f5f57' },
  },
  {
    id: 'one-dark', name: 'One Dark', kind: 'dark',
    colors: {
      editor: '#282c34', panel: '#21252b', bar: '#21252b', rail: '#21252b', drawer: '#21252b', line: '#181a1f', ink: '#abb2bf',
      muted: '#7f848e', accent: '#568af2', selection: '#2c313a', hover: '#2c313c', currentLine: '#2c313c',
      green: '#98c379', amber: '#e5c07b', red: '#e06c75',
      keyword: '#c678dd', string: '#98c379', number: '#d19a66', type: '#e5c07b', function: '#61afef', comment: '#5c6370',
      variable: '#e06c75', property: '#e06c75', operator: '#56b6c2', tag: '#e06c75', attribute: '#d19a66',
    },
    terminal: { black: '#3f4451', red: '#e06c75', green: '#98c379', yellow: '#e5c07b', blue: '#61afef', magenta: '#c678dd', cyan: '#56b6c2', white: '#d7dae0' },
  },
  {
    id: 'one-light', name: 'One Light', kind: 'light',
    colors: {
      editor: '#fafafa', panel: '#eaeaeb', bar: '#eaeaeb', rail: '#eaeaeb', drawer: '#f2f2f2', line: '#dbdbdc', ink: '#383a42',
      muted: '#696c77', accent: '#526fff', selection: '#dbdbdc', currentLine: '#f0f0f1',
      green: '#50a14f', amber: '#c18401', red: '#e45649',
      keyword: '#a626a4', string: '#50a14f', number: '#986801', type: '#c18401', function: '#4078f2', comment: '#a0a1a7',
      variable: '#e45649', property: '#e45649', operator: '#0184bc', tag: '#e45649', attribute: '#986801',
    },
    terminal: { black: '#383a42', red: '#e45649', green: '#50a14f', yellow: '#c18401', blue: '#4078f2', magenta: '#a626a4', cyan: '#0184bc', white: '#a0a1a7' },
  },
  {
    id: 'github-dark', name: 'GitHub Dark', kind: 'dark',
    colors: {
      editor: '#0d1117', panel: '#010409', bar: '#010409', rail: '#010409', drawer: '#0d1117', line: '#30363d', ink: '#e6edf3',
      muted: '#7d8590', accent: '#2f81f7', hover: '#161b22', selection: '#1c2a3e', currentLine: '#161b22',
      green: '#3fb950', amber: '#d29922', red: '#f85149',
      keyword: '#ff7b72', string: '#a5d6ff', number: '#79c0ff', type: '#ffa657', function: '#d2a8ff', comment: '#8b949e',
      variable: '#ffa657', property: '#79c0ff', operator: '#ff7b72', tag: '#7ee787', attribute: '#79c0ff',
    },
    italicComments: false,
    terminal: { black: '#484f58', red: '#ff7b72', green: '#3fb950', yellow: '#d29922', blue: '#58a6ff', magenta: '#bc8cff', cyan: '#39c5cf', white: '#b1bac4' },
  },
  {
    id: 'github-light', name: 'GitHub Light', kind: 'light',
    colors: {
      editor: '#ffffff', panel: '#f6f8fa', bar: '#f6f8fa', rail: '#f6f8fa', drawer: '#ffffff', line: '#d0d7de', ink: '#1f2328',
      muted: '#656d76', accent: '#0969da', hover: '#eaeef2', selection: '#ddf4ff', currentLine: '#f6f8fa',
      green: '#1a7f37', amber: '#9a6700', red: '#d1242f',
      keyword: '#cf222e', string: '#0a3069', number: '#0550ae', type: '#953800', function: '#8250df', comment: '#6e7781',
      variable: '#953800', property: '#0550ae', operator: '#cf222e', tag: '#116329', attribute: '#0550ae',
    },
    italicComments: false,
    terminal: { black: '#24292f', red: '#cf222e', green: '#116329', yellow: '#4d2d00', blue: '#0969da', magenta: '#8250df', cyan: '#1b7c83', white: '#6e7781' },
  },
  {
    id: 'jetbrains-dark', name: 'JetBrains Dark', kind: 'dark',
    colors: {
      editor: '#1e1f22', panel: '#2b2d30', bar: '#2b2d30', rail: '#2b2d30', drawer: '#1e1f22', line: '#393b40', ink: '#bcbec4',
      muted: '#6f737a', accent: '#3574f0', selection: '#2e436e', hover: '#393b40', currentLine: '#26282e',
      green: '#5fb865', amber: '#d6ae58', red: '#f75464',
      keyword: '#cf8e6d', string: '#6aab73', number: '#2aacb8', type: '#bcbec4', function: '#56a8f5', comment: '#7a7e85',
      variable: '#c77dbb', property: '#c77dbb', operator: '#bcbec4', tag: '#d5b778', attribute: '#bababa',
    },
    terminal: { black: '#1e1f22', red: '#f0524f', green: '#5c962c', yellow: '#a68a0d', blue: '#3993d4', magenta: '#a771bf', cyan: '#00a3a3', white: '#808080' },
  },
  {
    id: 'intellij-light', name: 'IntelliJ Light', kind: 'light',
    colors: {
      editor: '#ffffff', panel: '#f7f8fa', bar: '#f7f8fa', rail: '#f7f8fa', drawer: '#ffffff', line: '#ebecf0', ink: '#080808',
      muted: '#818594', accent: '#3574f0', selection: '#d5e1ff', hover: '#dfe1e5', currentLine: '#f5f8fe',
      green: '#067d17', amber: '#9e880d', red: '#f50000',
      keyword: '#0033b3', string: '#067d17', number: '#1750eb', type: '#000000', function: '#00627a', comment: '#8c8c8c',
      variable: '#871094', property: '#871094', operator: '#080808', tag: '#0033b3', attribute: '#174ad4',
    },
    terminal: { black: '#000000', red: '#d52753', green: '#23974a', yellow: '#df631c', blue: '#275fe4', magenta: '#823ff1', cyan: '#27618d', white: '#818594' },
  },
  {
    id: 'solarized-dark', name: 'Solarized Dark', kind: 'dark',
    colors: {
      editor: '#002b36', panel: '#073642', bar: '#00212b', rail: '#00212b', drawer: '#002b36', line: '#0e4452', ink: '#93a1a1',
      muted: '#657b83', accent: '#268bd2', selection: '#0a4555', currentLine: '#073642',
      green: '#859900', amber: '#b58900', red: '#dc322f',
      keyword: '#859900', string: '#2aa198', number: '#d33682', type: '#b58900', function: '#268bd2', comment: '#586e75',
      variable: '#cb4b16', operator: '#93a1a1',
    },
    terminal: { black: '#073642', red: '#dc322f', green: '#859900', yellow: '#b58900', blue: '#268bd2', magenta: '#d33682', cyan: '#2aa198', white: '#eee8d5' },
  },
  {
    id: 'solarized-light', name: 'Solarized Light', kind: 'light',
    colors: {
      editor: '#fbfaf4', panel: '#f2efe6', bar: '#f2efe6', rail: '#f2efe6', drawer: '#fbfaf4', line: '#e2ded2', ink: '#586e75',
      muted: '#74868a', accent: '#268bd2', selection: '#e7e3d7', currentLine: '#f5f3eb',
      green: '#859900', amber: '#b58900', red: '#dc322f',
      keyword: '#859900', string: '#2aa198', number: '#d33682', type: '#b58900', function: '#268bd2', comment: '#93a1a1',
      variable: '#cb4b16', operator: '#657b83',
    },
    terminal: { black: '#073642', red: '#dc322f', green: '#859900', yellow: '#b58900', blue: '#268bd2', magenta: '#d33682', cyan: '#2aa198', white: '#93a1a1' },
  },
  {
    id: 'catppuccin-mocha', name: 'Catppuccin Mocha', kind: 'dark',
    colors: {
      editor: '#1e1e2e', panel: '#181825', bar: '#181825', rail: '#11111b', drawer: '#1e1e2e', line: '#313244', ink: '#cdd6f4',
      muted: '#7f849c', accent: '#89b4fa', selection: '#313244', hover: '#26263a', currentLine: '#242436',
      green: '#a6e3a1', amber: '#f9e2af', red: '#f38ba8',
      keyword: '#cba6f7', string: '#a6e3a1', number: '#fab387', type: '#f9e2af', function: '#89b4fa', comment: '#6c7086',
      variable: '#cdd6f4', property: '#b4befe', operator: '#89dceb', tag: '#89b4fa', attribute: '#f9e2af',
    },
    terminal: { black: '#45475a', red: '#f38ba8', green: '#a6e3a1', yellow: '#f9e2af', blue: '#89b4fa', magenta: '#f5c2e7', cyan: '#94e2d5', white: '#bac2de' },
  },
  {
    id: 'catppuccin-latte', name: 'Catppuccin Latte', kind: 'light',
    colors: {
      editor: '#eff1f5', panel: '#e6e9ef', bar: '#e6e9ef', rail: '#dce0e8', drawer: '#eff1f5', line: '#ccd0da', ink: '#4c4f69',
      muted: '#7c7f93', accent: '#1e66f5', selection: '#ccd0da', currentLine: '#e9ecf2',
      green: '#40a02b', amber: '#df8e1d', red: '#d20f39',
      keyword: '#8839ef', string: '#40a02b', number: '#fe640b', type: '#df8e1d', function: '#1e66f5', comment: '#9ca0b0',
      variable: '#4c4f69', property: '#7287fd', operator: '#04a5e5',
    },
    terminal: { black: '#5c5f77', red: '#d20f39', green: '#40a02b', yellow: '#df8e1d', blue: '#1e66f5', magenta: '#ea76cb', cyan: '#179299', white: '#acb0be' },
  },
  {
    id: 'nord', name: 'Nord', kind: 'dark',
    colors: {
      editor: '#2e3440', panel: '#2b303b', bar: '#2b303b', rail: '#2b303b', drawer: '#2e3440', line: '#3b4252', ink: '#d8dee9',
      muted: '#7b88a1', accent: '#88c0d0', selection: '#3b4252', hover: '#3b4252', currentLine: '#3b4252',
      green: '#a3be8c', amber: '#ebcb8b', red: '#bf616a',
      keyword: '#81a1c1', string: '#a3be8c', number: '#b48ead', type: '#8fbcbb', function: '#88c0d0', comment: '#616e88',
      variable: '#d8dee9', operator: '#81a1c1',
    },
    terminal: { black: '#3b4252', red: '#bf616a', green: '#a3be8c', yellow: '#ebcb8b', blue: '#81a1c1', magenta: '#b48ead', cyan: '#88c0d0', white: '#e5e9f0' },
  },
  {
    id: 'nord-light', name: 'Nord Light', kind: 'light',
    colors: {
      editor: '#eceff4', panel: '#e5e9f0', bar: '#e5e9f0', rail: '#e5e9f0', line: '#d0d7e3', ink: '#2e3440',
      muted: '#66718a', accent: '#5e81ac', green: '#5f7f4c', amber: '#a5741f', red: '#b0505a',
      keyword: '#5e81ac', string: '#5f7f4c', number: '#9a628f', type: '#4d8184', function: '#3b7a94', comment: '#8a94a8',
      variable: '#2e3440', operator: '#5e81ac',
    },
  },
  {
    id: 'gruvbox-dark', name: 'Gruvbox Dark', kind: 'dark',
    colors: {
      editor: '#282828', panel: '#1d2021', bar: '#1d2021', rail: '#1d2021', drawer: '#282828', line: '#3c3836', ink: '#ebdbb2',
      muted: '#928374', accent: '#83a598', selection: '#3c3836', hover: '#32302f', currentLine: '#32302f',
      green: '#b8bb26', amber: '#fabd2f', red: '#fb4934',
      keyword: '#fb4934', string: '#b8bb26', number: '#d3869b', type: '#fabd2f', function: '#8ec07c', comment: '#928374',
      variable: '#83a598', operator: '#fe8019',
    },
    terminal: { black: '#3c3836', red: '#cc241d', green: '#98971a', yellow: '#d79921', blue: '#458588', magenta: '#b16286', cyan: '#689d6a', white: '#a89984' },
  },
  {
    id: 'gruvbox-light', name: 'Gruvbox Light', kind: 'light',
    colors: {
      editor: '#f9f6ea', panel: '#f1ecda', bar: '#f1ecda', rail: '#f1ecda', line: '#ddd3ba', ink: '#3c3836',
      muted: '#7c6f64', accent: '#076678', green: '#79740e', amber: '#b57614', red: '#9d0006',
      keyword: '#9d0006', string: '#79740e', number: '#8f3f71', type: '#b57614', function: '#427b58', comment: '#928374',
      variable: '#076678', operator: '#af3a03',
    },
  },
  {
    id: 'tokyo-night', name: 'Tokyo Night', kind: 'dark',
    colors: {
      editor: '#1a1b26', panel: '#16161e', bar: '#16161e', rail: '#16161e', drawer: '#1a1b26', line: '#292e42', ink: '#c0caf5',
      muted: '#737aa2', accent: '#7aa2f7', selection: '#283457', hover: '#202330', currentLine: '#1e202e',
      green: '#9ece6a', amber: '#e0af68', red: '#f7768e',
      keyword: '#bb9af7', string: '#9ece6a', number: '#ff9e64', type: '#2ac3de', function: '#7aa2f7', comment: '#565f89',
      variable: '#c0caf5', property: '#73daca', operator: '#89ddff', tag: '#f7768e', attribute: '#bb9af7',
    },
    terminal: { black: '#15161e', red: '#f7768e', green: '#9ece6a', yellow: '#e0af68', blue: '#7aa2f7', magenta: '#bb9af7', cyan: '#7dcfff', white: '#a9b1d6' },
  },
  {
    id: 'tokyo-day', name: 'Tokyo Night Day', kind: 'light',
    colors: {
      editor: '#e1e2e7', panel: '#d6d8df', bar: '#d6d8df', rail: '#d6d8df', line: '#c4c8da', ink: '#3760bf',
      muted: '#6172b0', accent: '#2e7de9', green: '#587539', amber: '#8c6c3e', red: '#f52a65',
      keyword: '#9854f1', string: '#587539', number: '#b15c00', type: '#007197', function: '#2e7de9', comment: '#848cb5',
      variable: '#3760bf', operator: '#006a83',
    },
  },
  {
    id: 'dracula', name: 'Dracula', kind: 'dark',
    colors: {
      editor: '#282a36', panel: '#21222c', bar: '#21222c', rail: '#21222c', drawer: '#282a36', line: '#343746', ink: '#f8f8f2',
      muted: '#7b83ad', accent: '#bd93f9', selection: '#44475a', hover: '#343746', currentLine: '#2f3141',
      green: '#50fa7b', amber: '#f1fa8c', red: '#ff5555',
      keyword: '#ff79c6', string: '#f1fa8c', number: '#bd93f9', type: '#8be9fd', function: '#50fa7b', comment: '#6272a4',
      variable: '#f8f8f2', operator: '#ff79c6', attribute: '#50fa7b',
    },
    terminal: { black: '#21222c', red: '#ff5555', green: '#50fa7b', yellow: '#f1fa8c', blue: '#bd93f9', magenta: '#ff79c6', cyan: '#8be9fd', white: '#f8f8f2' },
  },
  {
    id: 'dracula-light', name: 'Dracula Light', kind: 'light',
    colors: {
      editor: '#fdfbf4', panel: '#f5f2e7', bar: '#f5f2e7', rail: '#f5f2e7', line: '#dfdcd0', ink: '#1f1f1f',
      muted: '#6c664b', accent: '#644ac9', green: '#14710a', amber: '#a34d14', red: '#cb3a2a',
      keyword: '#a3144d', string: '#846e15', number: '#644ac9', type: '#036a96', function: '#14710a', comment: '#6c664b',
      variable: '#1f1f1f', operator: '#a3144d',
    },
  },
  {
    id: 'rose-pine', name: 'Rosé Pine', kind: 'dark',
    colors: {
      editor: '#191724', panel: '#1f1d2e', bar: '#1f1d2e', rail: '#1f1d2e', line: '#312f44', ink: '#e0def4',
      muted: '#908caa', accent: '#c4a7e7', green: '#9ccfd8', amber: '#f6c177', red: '#eb6f92',
      keyword: '#31748f', string: '#f6c177', number: '#ebbcba', type: '#9ccfd8', function: '#ebbcba', comment: '#6e6a86',
      variable: '#e0def4', operator: '#908caa',
    },
  },
  {
    id: 'rose-dawn', name: 'Rosé Pine Dawn', kind: 'light',
    colors: {
      editor: '#faf4ed', panel: '#f4ede8', bar: '#f4ede8', rail: '#f4ede8', line: '#dfdad9', ink: '#575279',
      muted: '#797593', accent: '#907aa9', green: '#56949f', amber: '#c98218', red: '#b4637a',
      keyword: '#286983', string: '#b97a18', number: '#d7827e', type: '#56949f', function: '#d7827e', comment: '#9893a5',
      variable: '#575279', operator: '#797593',
    },
  },
  {
    id: 'everforest-dark', name: 'Everforest Dark', kind: 'dark',
    colors: {
      editor: '#2d353b', panel: '#272e33', bar: '#272e33', rail: '#272e33', line: '#3d484d', ink: '#d3c6aa',
      muted: '#859289', accent: '#a7c080', green: '#a7c080', amber: '#dbbc7f', red: '#e67e80',
      keyword: '#e67e80', string: '#a7c080', number: '#d699b6', type: '#dbbc7f', function: '#a7c080', comment: '#859289',
      variable: '#d3c6aa', operator: '#e69875',
    },
  },
  {
    id: 'everforest-light', name: 'Everforest Light', kind: 'light',
    colors: {
      editor: '#fbf9f2', panel: '#f3f0e5', bar: '#f3f0e5', rail: '#f3f0e5', line: '#e0dccd', ink: '#5c6a72',
      muted: '#859089', accent: '#6f8a10', green: '#6f8a10', amber: '#b8860b', red: '#e0524f',
      keyword: '#e0524f', string: '#6f8a10', number: '#c05a9e', type: '#b8860b', function: '#35a77c', comment: '#939f91',
      variable: '#5c6a72', operator: '#e07a2f',
    },
  },
  {
    id: 'kanagawa', name: 'Kanagawa', kind: 'dark',
    colors: {
      editor: '#1f1f28', panel: '#1a1a22', bar: '#1a1a22', rail: '#1a1a22', line: '#363646', ink: '#dcd7ba',
      muted: '#938f7f', accent: '#7e9cd8', green: '#98bb6c', amber: '#e6c384', red: '#e46876',
      keyword: '#957fb8', string: '#98bb6c', number: '#d27e99', type: '#7aa89f', function: '#7e9cd8', comment: '#727169',
      variable: '#dcd7ba', operator: '#c0a36e',
    },
  },
  {
    id: 'kanagawa-lotus', name: 'Kanagawa Lotus', kind: 'light',
    colors: {
      editor: '#f7f5ea', panel: '#eeebdc', bar: '#eeebdc', rail: '#eeebdc', line: '#dbd6c2', ink: '#545464',
      muted: '#807d6c', accent: '#4d699b', green: '#6f894e', amber: '#a5711f', red: '#c84053',
      keyword: '#624c83', string: '#6f894e', number: '#b35b79', type: '#597b75', function: '#4d699b', comment: '#8a8980',
      variable: '#545464', operator: '#836f4a',
    },
  },
  {
    id: 'ayu-dark', name: 'Ayu Dark', kind: 'dark',
    colors: {
      editor: '#0d1017', panel: '#0b0e14', bar: '#0b0e14', rail: '#0b0e14', line: '#1e232b', ink: '#bfbdb6',
      muted: '#6c7380', accent: '#e6b450', green: '#7fd962', amber: '#e6b450', red: '#f07178',
      keyword: '#ff8f40', string: '#aad94c', number: '#d2a6ff', type: '#59c2ff', function: '#ffb454', comment: '#5a6673',
      variable: '#bfbdb6', operator: '#f29668',
    },
  },
  {
    id: 'ayu-light', name: 'Ayu Light', kind: 'light',
    colors: {
      editor: '#fcfcfc', panel: '#f3f4f5', bar: '#f3f4f5', rail: '#f3f4f5', line: '#e1e4e8', ink: '#5c6166',
      muted: '#7f868d', accent: '#f29718', green: '#6cbf43', amber: '#c98a1b', red: '#e65050',
      keyword: '#fa8d3e', string: '#86b300', number: '#a37acc', type: '#399ee6', function: '#e09a2b', comment: '#9aa0a6',
      variable: '#5c6166', operator: '#ed9366',
    },
  },
  {
    id: 'darcula', name: 'Darcula', kind: 'dark',
    colors: {
      editor: '#2b2b2b', panel: '#3c3f41', bar: '#3c3f41', rail: '#3c3f41', drawer: '#2b2b2b', line: '#323232', ink: '#a9b7c6',
      muted: '#808080', accent: '#4a88c7', selection: '#214283', hover: '#4b4f52', currentLine: '#323232',
      green: '#6a8759', amber: '#bbb529', red: '#bc3f3c',
      keyword: '#cc7832', string: '#6a8759', number: '#6897bb', type: '#a9b7c6', function: '#ffc66d', comment: '#808080',
      variable: '#9876aa', property: '#9876aa', operator: '#a9b7c6', tag: '#e8bf6a', attribute: '#bababa',
    },
    terminal: { black: '#000000', red: '#ff6b68', green: '#a8c023', yellow: '#d6bf55', blue: '#5394ec', magenta: '#ae8abe', cyan: '#299999', white: '#ffffff' },
  },
  {
    id: 'monokai', name: 'Monokai', kind: 'dark',
    colors: {
      editor: '#272822', panel: '#1e1f1c', bar: '#1e1f1c', rail: '#1e1f1c', drawer: '#272822', line: '#3e3d32', ink: '#f8f8f2',
      muted: '#90908a', accent: '#66d9ef', selection: '#414339', hover: '#3e3d32', currentLine: '#3e3d32',
      green: '#a6e22e', amber: '#e6db74', red: '#f92672',
      keyword: '#f92672', string: '#e6db74', number: '#ae81ff', type: '#66d9ef', function: '#a6e22e', comment: '#75715e',
      variable: '#f8f8f2', operator: '#f92672', attribute: '#a6e22e',
    },
    terminal: { black: '#333333', red: '#c4265e', green: '#86b42b', yellow: '#b3b42b', blue: '#6a7ec8', magenta: '#8c6bc8', cyan: '#56adbc', white: '#e3e3dd' },
  },
]

/** The dark and light version of each theme that has both. */
const pairs: [dark: string, light: string][] = [
  ['still-dark', 'still-light'],
  ['paper-dark', 'paper-yellow'],
  ['one-dark', 'one-light'],
  ['github-dark', 'github-light'],
  ['jetbrains-dark', 'intellij-light'],
  ['solarized-dark', 'solarized-light'],
  ['catppuccin-mocha', 'catppuccin-latte'],
  ['nord', 'nord-light'],
  ['gruvbox-dark', 'gruvbox-light'],
  ['tokyo-night', 'tokyo-day'],
  ['dracula', 'dracula-light'],
  ['rose-pine', 'rose-dawn'],
  ['everforest-dark', 'everforest-light'],
  ['kanagawa', 'kanagawa-lotus'],
  ['ayu-dark', 'ayu-light'],
]

/** The same theme in the other kind (its light version if it's dark, and the reverse), if it has one. */
export function counterpart(theme: Theme): Theme | undefined {
  const pair = pairs.find(pair => pair.includes(theme.id))
  const other = pair && (theme.id === pair[0] ? pair[1] : pair[0])
  return other ? presets.find(item => item.id === other) : undefined
}

/** Color fields shown in the theme editor, in display order. */
export const editableColors: { key: keyof ThemeColors; label: string; group: 'Interface' | 'Syntax' | 'Status' }[] = [
  { key: 'editor', label: 'Editor background', group: 'Interface' },
  { key: 'panel', label: 'Panels', group: 'Interface' },
  { key: 'bar', label: 'Title and status bars', group: 'Interface' },
  { key: 'line', label: 'Borders', group: 'Interface' },
  { key: 'ink', label: 'Text', group: 'Interface' },
  { key: 'muted', label: 'Muted text', group: 'Interface' },
  { key: 'accent', label: 'Accent', group: 'Interface' },
  { key: 'selection', label: 'Selection', group: 'Interface' },
  { key: 'keyword', label: 'Keywords', group: 'Syntax' },
  { key: 'string', label: 'Strings', group: 'Syntax' },
  { key: 'number', label: 'Numbers', group: 'Syntax' },
  { key: 'type', label: 'Types and classes', group: 'Syntax' },
  { key: 'function', label: 'Functions', group: 'Syntax' },
  { key: 'variable', label: 'Variables', group: 'Syntax' },
  { key: 'operator', label: 'Operators', group: 'Syntax' },
  { key: 'comment', label: 'Comments', group: 'Syntax' },
  { key: 'green', label: 'Success and additions', group: 'Status' },
  { key: 'amber', label: 'Warnings and changes', group: 'Status' },
  { key: 'red', label: 'Errors and deletions', group: 'Status' },
]

export function findTheme(id: string, custom: Theme[]) {
  return custom.find(theme => theme.id === id) ?? presets.find(theme => theme.id === id) ?? presets[0]
}

/** Accepts exported theme JSON, including VS Code-style `{ name, type, colors }` subsets. */
export function parseTheme(text: string): Theme {
  const value = JSON.parse(text)
  if (!value || typeof value !== 'object' || !value.colors || typeof value.colors !== 'object') throw new Error('Theme JSON needs a "colors" object.')
  const required: (keyof ThemeColors)[] = ['editor', 'panel', 'line', 'ink', 'muted', 'accent', 'green', 'amber', 'red', 'keyword', 'string', 'number', 'type', 'function', 'comment']
  const base = value.kind === 'light' || value.type === 'light' ? presets[1] : presets[0]
  const colors = { ...base.colors } as ThemeColors
  for (const [key, color] of Object.entries(value.colors)) {
    if (typeof color === 'string' && isHex(color) && (key in base.colors || editableColors.some(item => item.key === key))) (colors as unknown as Record<string, string>)[key] = color
  }
  for (const key of required) if (!isHex(colors[key] ?? '')) throw new Error('Theme color "' + key + '" is missing.')
  return {
    id: 'custom-' + Date.now().toString(36), name: String(value.name || 'Imported theme').slice(0, 60),
    kind: value.kind === 'light' || value.type === 'light' ? 'light' : 'dark', colors,
    terminal: typeof value.terminal === 'object' ? value.terminal : undefined, custom: true,
  }
}

export function exportTheme(theme: Theme) {
  const { id: _id, custom: _custom, ...rest } = theme
  return JSON.stringify(rest, null, 2)
}
