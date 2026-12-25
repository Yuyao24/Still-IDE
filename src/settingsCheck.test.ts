import { describe, expect, it } from 'vitest'
import { type Settings, applySettings, defaults, merge } from './settings'
import { badSettings, lostSettings } from './settingsCheck'
import { importable } from './settingsFile'
import { presets } from './themes'

const stored = (change: object) => ({ ...defaults, settingsVersion: 4, ...change })

describe('settings with impossible values', () => {
  it('keeps every usable value as it is', () => {
    const mine = stored({ tabSize: 8, editorFontSize: 28, editorLineHeight: 1.3, lineGuide: 0, idleMinutes: 0, terminalScrollback: 50000, keymap: 'vscode', customThemes: [{ ...presets[3], id: 'mine', custom: true }], keybindings: { save: '' }, spellWords: ['orbit'], compatModels: { openai: 'x' } })
    expect(merge(mine)).toEqual(mine)
    expect(merge(defaults)).toEqual({ ...defaults, settingsVersion: 4 })
  })
  it.each([0, -1, -4, 3, 'abc', '4', null, [], {}, Infinity])('tab size %j becomes Auto, and is reported', value => {
    expect(merge(stored({ tabSize: value })).tabSize).toBe('auto')
    expect(badSettings(stored({ tabSize: value }), defaults)).toHaveLength(1)
  })
  it('names the value and what it can be', () => {
    expect(badSettings({ tabSize: -4 }, defaults)[0].message).toBe('Tab size is set to −4. It has to be Auto, 2, 4 or 8.')
    expect(badSettings({}, defaults)).toEqual([])
    expect(badSettings({ tabSize: 4 }, defaults)).toEqual([])
  })
  it('replaces every value of a wrong kind, whatever the setting', () => {
    for (const key of Object.keys(defaults) as (keyof Settings)[]) {
      if (key === 'settingsVersion') continue
      for (const wrong of [null, -99999, 'nonsense!', true, [], {}, [null, 1], { a: null }]) {
        const result = merge(stored({ [key]: wrong }))
        expect(typeof result[key], key + ' ' + JSON.stringify(wrong)).toBe(key === 'tabSize' ? 'string' : typeof defaults[key])
        expect(Array.isArray(result[key]), key).toBe(Array.isArray(defaults[key]))
        expect(() => applySettings(result, false), key + ' ' + JSON.stringify(wrong)).not.toThrow()
      }
    }
  })
  it('goes back to Claude, with its own model, from a provider that has closed', () => {
    const result = merge(stored({ aiProvider: 'github', aiCompleteProvider: 'github', aiCompleteModel: 'openai/gpt-4.1-mini' }))
    expect([result.aiProvider, result.aiCompleteProvider, result.aiCompleteModel]).toEqual([defaults.aiProvider, defaults.aiCompleteProvider, defaults.aiCompleteModel])
  })
  it('keeps a custom theme with a missing or unreadable colour', () => {
    const broken = { id: 'mine', name: 'Mine', kind: 'light', colors: { editor: '#abcdef', ink: 7, panel: 'red' } }
    const result = merge(stored({ theme: 'mine', customThemes: [broken, null, 4, { name: 'no id' }] }))
    expect(result.customThemes).toHaveLength(1)
    expect(result.customThemes[0].colors.editor).toBe('#abcdef')
    expect(result.customThemes[0].colors.ink).toBe(presets.find(theme => theme.id === 'still-light')!.colors.ink)
    expect(() => applySettings(result, false)).not.toThrow()
  })
  it('says what else can’t be used, entries left out of a list included', () => {
    expect(lostSettings(stored({ tabSize: -4 }), defaults)).toBe('')
    const text = lostSettings(stored({ autoSave: 'afterDelay', customSnippets: [{ prefix: 'a', body: ['x', 'y'] }, { prefix: 'b', body: 'z' }], customThemes: [{ name: 'no id' }] }), defaults)
    expect(text).toContain('value of autoSave and')
    expect(text).toContain('Some entries in customThemes, customSnippets can’t')
    expect(lostSettings(stored({ keybindings: { save: 5 } }), defaults)).toContain('keybindings')
  })
  it('imports only what can be used, and counts the rest', () => {
    const { change, refused } = importable({ tabSize: -4, theme: 'nord', editorFontSize: '12', wordWrap: false, introSeen: false, unknown: 1, toString: 'x' })
    expect(change).toEqual({ theme: 'nord', wordWrap: false })
    expect(refused).toBe(2)
    expect(importable({ tabSize: 4 }).change).toEqual({ tabSize: 4 })
  })
})
