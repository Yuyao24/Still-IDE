import { describe, expect, it } from 'vitest'
import { colouredRanges } from './highlight'

const span = (from: number, to: number) => ({ from, to })

describe('colouredRanges', () => {
  it('leaves everything as it is without long lines', () => {
    expect(colouredRanges([span(0, 50), span(60, 90)], [], [])).toEqual([span(0, 50), span(60, 90)])
  })
  it('keeps the lines around a long one, and of that one only its part', () => {
    expect(colouredRanges([span(0, 10_000)], [span(100, 9000)], [span(2000, 4000)])).toEqual([span(0, 100), span(2000, 4000), span(9000, 10_000)])
  })
  it('colours nothing of a long line whose part isn’t known yet', () => {
    expect(colouredRanges([span(0, 10_000)], [span(0, 9000)], [])).toEqual([span(9000, 10_000)])
  })
  it('stays inside the ranges when a long line is drawn in pieces', () => {
    expect(colouredRanges([span(0, 3000), span(5000, 9000)], [span(0, 20_000)], [span(2500, 6000)])).toEqual([span(2500, 3000), span(5000, 6000)])
  })
  it('gives each long line its own part, in order', () => {
    expect(colouredRanges([span(0, 20_000)], [span(0, 8000), span(8001, 20_000)], [span(0, 500), span(9000, 9500)])).toEqual([span(0, 500), span(8000, 8001), span(9000, 9500)])
  })
})
