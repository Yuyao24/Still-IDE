import { describe, expect, it } from 'vitest'
import { bestFiles, everyFile, STEP } from './fileFinder'
import { importUpdatesForMove } from './imports'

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

describe('everyFile', () => {
  const project = (count: number) => ({ find: async (rest: unknown, limit: number) => {
    const from = Number(rest ?? 0), to = Math.min(count, from + limit)
    return { files: Array.from({ length: to - from }, (_, i) => `src/m${from + i}.py`), rest: to < count ? to : null }
  } })
  it('goes past the first 4,000 files, and says when it stops', async () => {
    const all = await everyFile(project(25_000))
    expect([new Set(all.files).size, all.more]).toEqual([25_000, false])
    const part = await everyFile(project(STEP + 1))
    expect([part.files.length, part.more]).toEqual([STEP, true])
  })
  it('updates an import in the last of many files', async () => {
    const { files } = await everyFile(project(6000))
    const read = async (path: string) => path === 'src/m5999.py' ? 'import m1\n' : ''
    const found = await importUpdatesForMove(files, read, 'src/m1.py', 'src/renamed.py', false, 20_000)
    expect(found).toEqual({ updates: [{ path: 'src/m5999.py', before: 'import m1\n', after: 'import renamed\n' }], unread: 0 })
    expect(await importUpdatesForMove(files, read, 'src/m1.py', 'src/renamed.py', false, 4000)).toEqual({ updates: [], unread: 2000 })
  })
})
