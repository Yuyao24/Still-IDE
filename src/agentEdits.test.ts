import { describe, expect, it } from 'vitest'
import { rebaseEdit } from './agentEdits'

const text = (...lines: string[]) => lines.join('\n')
const base = text('one', 'two', 'three', 'four', '')

describe('rebaseEdit', () => {
  it('gives the assistant’s text when nothing else changed', () => {
    expect(rebaseEdit(base, 'new', base)).toBe('new')
  })
  it('leaves the text alone when the change is already there, or there is none', () => {
    expect(rebaseEdit(base, 'new', 'new')).toBe('new')
    expect(rebaseEdit(base, base, 'mine')).toBe('mine')
  })
  it('keeps lines typed elsewhere', () => {
    expect(rebaseEdit(base, text('ONE', 'two', 'three', 'four', ''), text('one', 'two', 'three', 'four', 'typed'))).toBe(text('ONE', 'two', 'three', 'four', 'typed'))
  })
  it('merges changes on adjacent lines, and an insertion beside a changed line', () => {
    expect(rebaseEdit(base, text('one', 'TWO', 'three', 'four', ''), text('one', 'two', 'THREE', 'four', ''))).toBe(text('one', 'TWO', 'THREE', 'four', ''))
    expect(rebaseEdit(base, text('one', 'two', 'new', 'three', 'four', ''), text('one', 'two', 'THREE', 'four', ''))).toBe(text('one', 'two', 'new', 'THREE', 'four', ''))
    expect(rebaseEdit(base, text('one', 'TWO', 'three', 'four', ''), text('one', 'two', 'new', 'three', 'four', ''))).toBe(text('one', 'TWO', 'new', 'three', 'four', ''))
  })
  it('refuses when both sides changed the same line, or typed inside a block the other replaced', () => {
    expect(rebaseEdit(base, text('one', 'TWO', 'three', 'four', ''), text('one', 'two!', 'three', 'four', ''))).toBeNull()
    expect(rebaseEdit(base, text('one', 'x', 'four', ''), text('one', 'two', 'typed', 'three', 'four', ''))).toBeNull()
    expect(rebaseEdit(base, text('one', 'four', ''), text('one', 'two', 'three!', 'four', ''))).toBeNull()
  })
  it('refuses when both sides insert at the same place', () => {
    expect(rebaseEdit(base, text('one', 'a', 'two', 'three', 'four', ''), text('one', 'b', 'two', 'three', 'four', ''))).toBeNull()
  })
  it('refuses when both sides add at the end, whether or not the last line typed is finished', () => {
    for (const typed of ['a\nb\ntyped', 'a\nb\ntyped\n', 'a\nb\ntyped\nmore']) expect(rebaseEdit('a\nb\n', 'a\nb\nc\n', typed)).toBeNull()
  })
  it('never joins lines at the end of a file, whichever side adds or drops the last newline', () => {
    // The person removed the final newline; the assistant added a line at the end.
    expect(rebaseEdit('a\nb\n', 'a\nb\nc\n', 'a\nb')).toBe('a\nb\nc')
    // The assistant's text ends without one; the person changed the first line.
    expect(rebaseEdit('a\nb\n', 'a\nb', 'A\nb\n')).toBe('A\nb')
    expect(rebaseEdit('a\nb', 'A\nb', 'a\nb\nc')).toBe('A\nb\nc')
    expect(rebaseEdit('a\nb', 'a\nb\nc', 'a\nb\nd')).toBeNull()
  })
  it('handles empty files and deleted text', () => {
    expect(rebaseEdit('', 'new\n', '')).toBe('new\n')
    expect(rebaseEdit('', 'new\n', 'typed')).toBeNull()
    expect(rebaseEdit('a\nb', 'b', 'a')).toBe('')
    expect(rebaseEdit(base, '', text('one', 'two', 'three', 'four!', ''))).toBeNull()
  })
  it('treats CRLF and LF as the same line ending', () => {
    expect(rebaseEdit('a\r\nb\r\nc', 'A\r\nb\r\nc', 'a\nb\nC')).toBe('A\nb\nC')
    expect(rebaseEdit('a\r\nb', 'a\nB', 'a\nb')).toBe('a\nB')
  })
  it('copes with very many different lines', () => {
    const lines = Array.from({ length: 70000 }, (_, index) => 'line ' + index)
    const agent = lines.map(line => line + '!'), mine = [...lines]
    mine[0] = 'mine'
    expect(rebaseEdit(lines.join('\n'), agent.join('\n'), mine.join('\n'))).toBeNull()
    const last = [...lines]; last[69999] = 'end'
    expect(rebaseEdit(lines.join('\n'), last.join('\n'), mine.join('\n'))).toBe(['mine', ...lines.slice(1, -1), 'end'].join('\n'))
  })

  // Random edits by both sides, with a fixed seed so a failure can be repeated.
  const random = (seed: number) => () => { seed = Math.imul(seed ^ (seed >>> 15), seed | 1); seed ^= seed + Math.imul(seed ^ (seed >>> 7), seed | 61); return ((seed ^ (seed >>> 14)) >>> 0) / 4294967296 }
  it('merges random edits of different lines exactly', () => {
    const next = random(63)
    for (let round = 0; round < 1500; round++) {
      const lines = Array.from({ length: 1 + Math.floor(next() * 14) }, (_, index) => 'line ' + index)
      const mine: string[] = [], theirs: string[] = [], both: string[] = []
      lines.forEach((line, index) => {
        const side = next(), kind = next()
        // One side changes, removes or adds to a line; an addition goes after its own unchanged line.
        const changed = kind < .4 ? ['new ' + index] : kind < .6 ? [] : kind < .8 ? ['new ' + index, 'more ' + index] : [line, 'added ' + index]
        const a = side < .35 ? changed : [line], b = side > .65 ? changed : [line]
        theirs.push(...a); mine.push(...b); both.push(...(side < .35 ? a : b))
      })
      if (!theirs.length || !mine.length) continue
      expect(rebaseEdit(lines.join('\n'), theirs.join('\n'), mine.join('\n')), JSON.stringify([lines, theirs, mine])).toBe(both.join('\n'))
    }
  })
  it('for any random edits, keeps every line both sides added, or refuses', () => {
    const next = random(66)
    const edit = (lines: string[], name: string) => {
      const out = [...lines]
      for (let count = 1 + Math.floor(next() * 3); count; count--) out.splice(Math.floor(next() * (out.length + 1)), Math.floor(next() * 3), ...Array.from({ length: Math.floor(next() * 3) }, () => name + Math.floor(next() * 1e6)))
      return out
    }
    let merged = 0, refused = 0
    for (let round = 0; round < 1500; round++) {
      // Few different lines, so the same text repeats (blank lines, closing brackets).
      const lines = Array.from({ length: Math.floor(next() * 12) }, () => ['', '}', 'x', 'y'][Math.floor(next() * 4)])
      const before = lines.join('\n'), after = edit(lines, 'A').join('\n'), now = edit(lines, 'P').join('\n')
      const result = rebaseEdit(before, after, now)
      if (result === null) { refused++; continue }
      merged++
      const has = result.split('\n')
      for (const line of [...after.split('\n').filter(item => item.startsWith('A')), ...now.split('\n').filter(item => item.startsWith('P'))]) expect(has, JSON.stringify([before, after, now])).toContain(line)
    }
    expect(merged).toBeGreaterThan(200)
    expect(refused).toBeGreaterThan(200)
  })
})
