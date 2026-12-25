import { describe, expect, it } from 'vitest'
import { bestFiles } from './fileFinder'

describe('bestFiles', () => {
  it('puts names before folders, and earlier matches first', () => {
    expect(bestFiles(['orbit/a.py', 'my_orbit.py', 'src/orbit.py', 'other.txt'], 'orbit', 10)).toEqual(['src/orbit.py', 'my_orbit.py', 'orbit/a.py'])
  })
  it('names a file once, and keeps to the count', () => {
    expect(bestFiles(['a.py', 'b.py', 'a.py', 'c.py'], '', 2)).toEqual(['a.py', 'b.py'])
    expect(bestFiles(['a.py', 'a.py'], 'a', 5)).toEqual(['a.py'])
  })
  it('goes through 200,000 files between two key presses', () => {
    const paths = Array.from({ length: 200_000 }, (_, i) => `packages/module-${i % 500}/src/file_${i}.ts`)
    const start = performance.now()
    expect(bestFiles(paths, 'file_1999', 70)[0]).toContain('file_1999')
    expect(performance.now() - start).toBeLessThan(1000)
  })
})
