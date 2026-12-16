import { describe, expect, it } from 'vitest'
import { lineChanges } from './activity'

describe('lineChanges', () => {
  it('counts nothing for identical text', () => {
    expect(lineChanges('a\nb', 'a\nb')).toEqual({ added: 0, removed: 0 })
  })
  it('counts an edited line as one added and one removed', () => {
    expect(lineChanges('a\nb\nc', 'a\nB\nc')).toEqual({ added: 1, removed: 1 })
  })
  it('treats repeated lines as a multiset', () => {
    expect(lineChanges('x\nx', 'x\nx\nx')).toEqual({ added: 1, removed: 0 })
  })
})
