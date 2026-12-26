import { describe, expect, it } from 'vitest'
import { changedColors, compose, fallbackFor, removeTheme, saveTheme, uniqueName } from './customTheme'
import { defaults, type Settings } from './settings'
import { type Theme, counterpart, isHex, presets, resolve } from './themes'

const preset = (id: string) => presets.find(theme => theme.id === id)!
const custom = (id: string, from: string, edits = {}): Theme => ({ ...compose(preset(from), edits), id, name: id, custom: true, basedOn: from })

describe('presets', () => {
  it('have unique ids and names, and only real colours', () => {
    expect(new Set(presets.map(theme => theme.id)).size).toBe(presets.length)
    expect(new Set(presets.map(theme => theme.name)).size).toBe(presets.length)
    for (const theme of presets) for (const [key, value] of Object.entries(resolve(theme).colors)) expect(isHex(value), theme.id + ' ' + key).toBe(true)
  })
  it('pair up both ways, always with the other kind', () => {
    for (const theme of presets) {
      const other = counterpart(theme)
      if (!other) continue
      expect(other.kind).not.toBe(theme.kind)
      expect(counterpart(other)).toBe(theme)
    }
    expect(presets.filter(theme => !counterpart(theme)).map(theme => theme.id)).toEqual(['darcula', 'monokai'])
  })
  it('still has every theme that saved settings may name', () => {
    for (const id of ['paper-yellow', 'solarized-light', 'nord', 'monokai', 'still-dark', 'still-light']) expect(preset(id)).toBeTruthy()
  })
})

describe('compose', () => {
  it('changes nothing without edits', () => {
    for (const theme of presets) expect(resolve(compose(theme, {})), theme.id).toEqual(resolve(theme))
  })
  it('changes only the colours asked for among those shown', () => {
    for (const theme of presets) expect(changedColors(compose(theme, { panel: '#123456', accent: '#654321' }), theme), theme.id).toEqual(['panel', 'accent'])
  })
  it('takes the shades made from a colour along with it', () => {
    const { colors } = resolve(compose(preset('still-dark'), { editor: '#ffffff', panel: '#eeeeee' }))
    expect(colors.drawer).toBe('#ffffff')
    expect(colors.rail).toBe('#eeeeee')
    expect(colors.currentLine).not.toBe(preset('still-dark').colors.currentLine)
  })
  it('gives the terminal the new colour too', () => {
    const { terminal } = resolve(compose(preset('one-dark'), { red: '#ff0000' }))
    expect(terminal.red).toBe('#ff0000')
    expect(terminal.green).toBe(preset('one-dark').terminal!.green)
  })
})

describe('saving and deleting', () => {
  const settings = (change: Partial<Settings>): Settings => ({ ...defaults, ...change })
  it('uses a new theme, with its own code colours', () => {
    const change = saveTheme(settings({ syntaxDark: 'nord' }), custom('mine', 'still-dark'), 'still-light')
    expect(change).toMatchObject({ theme: 'mine', syntaxDark: '' })
    expect(change.customThemes).toHaveLength(1)
  })
  it('fills only its own slot when following the system', () => {
    const change = saveTheme(settings({ followSystem: true }), custom('mine', 'still-dark'), 'still-light')
    expect(change.darkTheme).toBe('mine')
    expect(change).not.toHaveProperty('theme')
  })
  it('leaves the theme in use alone when another one is edited', () => {
    const change = saveTheme(settings({ customThemes: [custom('mine', 'still-dark')], syntaxDark: 'nord' }), custom('mine', 'still-dark', { keyword: '#ff0000' }), 'nord')
    expect(Object.keys(change)).toEqual(['customThemes'])
  })
  it('moves out of the dark slot when it becomes light', () => {
    const change = saveTheme(settings({ customThemes: [custom('mine', 'still-dark')], darkTheme: 'mine' }), custom('mine', 'still-light'), 'nord')
    expect(change.darkTheme).toBe('still-dark')
  })
  it('goes back to the theme it was based on', () => {
    const mine = custom('mine', 'nord')
    const change = removeTheme(settings({ customThemes: [mine], theme: 'mine', darkTheme: 'mine', syntaxDark: 'mine' }), mine)
    expect(change).toEqual({ customThemes: [], theme: 'nord', darkTheme: 'nord', syntaxDark: '' })
  })
  it('goes back to Still when the base is gone or of the other kind', () => {
    expect(fallbackFor({ ...custom('mine', 'nord'), basedOn: 'deleted' }, []).id).toBe('still-dark')
    expect(fallbackFor({ ...custom('mine', 'nord'), kind: 'light' }, []).id).toBe('still-light')
  })
  it('numbers a name that is taken', () => {
    expect(uniqueName(' nord ', [])).toBe('nord 2')
    expect(uniqueName('Mine', [custom('mine', 'nord')], 'mine')).toBe('Mine')
  })
})
