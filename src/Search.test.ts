import { describe, expect, it } from 'vitest'
import type { SearchResult } from './bridge'
import { joined, summary } from './Search'

const result = (paths: string[], more: Partial<SearchResult> = {}): SearchResult =>
  ({ matches: paths.map((path, line) => ({ path, line, column: 1, preview: '' })), files: new Set(paths).size, truncated: false, scanned: 10, rest: null, large: [], ...more })

describe('search results', () => {
  it('says how much was found, and when there may be more', () => {
    expect(summary(result(['a']), '')).toBe('1 result in 1 file')
    expect(summary(result(['a', 'a', 'b'], { rest: {}, truncated: true }), '')).toBe('3 results in 2 files so far')
    expect(summary(result(Array(2000).fill('a'), { truncated: true }), 'src')).toBe('2,000+ results in 1 file in src')
    expect(summary(result([], { large: ['x', 'y'] }), '')).toBe('No results in 8 files')
    expect(summary(result([], { rest: {}, truncated: true }), '')).toBe('No results so far')
    expect(summary(result([]), 'a/src')).toBe('No results in src')
    // A server doesn't say how many files it went through.
    expect(summary({ matches: [], files: 0, truncated: false }, '')).toBe('No results')
  })
  it('joins the next part to the first, keeping what is still left out', () => {
    const first = result(['a'], { rest: { at: 1 }, truncated: true, large: ['x'] })
    const next = joined(first, result(['b'], { large: ['y'] }), { rest: { at: 1 } })
    expect(next).toMatchObject({ files: 2, scanned: 20, rest: null, large: ['x', 'y'], truncated: false })
  })
  it('joins large files without losing the place to go on', () => {
    const first = result(['a'], { rest: { at: 1 }, truncated: true, large: ['x'] })
    expect(joined(first, result(['x']), { only: ['x'] })).toMatchObject({ files: 2, scanned: 10, rest: { at: 1 }, large: [], truncated: true })
  })
  it('stops at 2,000 results', () => {
    const all = joined(result(Array(1500).fill('a'), { rest: {}, truncated: true }), result(Array(900).fill('b'), { rest: {} }), { rest: {} })
    expect(all.matches).toHaveLength(2000)
    expect(all).toMatchObject({ rest: null, truncated: true })
  })
})
