import { describe, expect, it } from 'vitest'
import { contrast, presets, readable, resolve, themeVariables } from './themes'

describe('small text', () => {
  it.each(presets.map(theme => [theme.name, theme] as const))('reads well in %s', (_, theme) => {
    const { colors } = resolve(theme), variables = themeVariables(theme)
    expect(contrast(variables['--line-number'], colors.editor)).toBeGreaterThanOrEqual(4.5)
    expect(contrast(variables['--caption'], colors.accentFill)).toBeGreaterThanOrEqual(4.5)
  })
  it('keeps a colour that reads well already', () => {
    expect(readable('#666670', '#18181b', '#ffffff')).toBe('#666670')
  })
  it('goes past the text colour when that is too faint itself', () => {
    expect(contrast(readable('#aaaaaa', '#999999', '#ffffff'), '#ffffff')).toBeGreaterThanOrEqual(4.5)
    expect(contrast(readable('#555555', '#666666', '#000000'), '#000000')).toBeGreaterThanOrEqual(4.5)
  })
})
