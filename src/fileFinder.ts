import { useCallback, useEffect, useRef, useState } from 'react'
import type { FileSystem, Walked } from './bridge'

/** The project's list holds this many files; Quick open looks up the others itself (LISTED in workspace.rs). */
export const LISTED = 4000
/** Looking stops here until you ask for more. */
export const STEP = 100_000
const PAGE = 10_000

export interface Finder {
  /** Files found beyond the project's list (some may be in both). */
  files: string[]
  state: 'done' | 'looking' | 'stopped' | 'failed'
  /** How many files it went through. */
  looked: number
}
const nothing: Finder = { files: [], state: 'done', looked: 0 }

/** Quick open in a large project: goes through the files the project's list leaves out, a part at a time.
 *  What was found stays for the next time, when it's looked up again. */
export function useFinder(fs: FileSystem) {
  const [finder, setFinder] = useState<Finder>(nothing)
  const known = useRef<string[]>([])
  const found = useRef<string[]>([])
  const rest = useRef<Walked['rest']>(null)
  const limit = useRef(STEP)
  const run = useRef(0)

  const stop = useCallback(() => { run.current++ }, [])
  const look = useCallback(async () => {
    const id = ++run.current
    // What an earlier look found is shown until this one has found as much.
    const show = (state: Finder['state']) => {
      if (state !== 'looking' && state !== 'failed' || found.current.length > known.current.length) known.current = found.current
      setFinder({ files: known.current, state, looked: found.current.length })
    }
    show('looking')
    try {
      do {
        const page = await fs.find(rest.current, fs.findPage ?? PAGE)
        if (id !== run.current) return
        found.current = found.current.concat(page.files)
        rest.current = page.rest
        show(!page.rest ? 'done' : found.current.length >= limit.current ? 'stopped' : 'looking')
      } while (rest.current && found.current.length < limit.current)
    } catch { if (id === run.current) show('failed') }
  }, [fs])

  /** Quick open was opened, and the project has `listed` files in its list. */
  const start = useCallback((listed: number) => {
    found.current = []
    rest.current = null
    if (listed >= LISTED) void look()
    else { run.current++; known.current = []; setFinder(nothing) }
  }, [look])
  /** Another STEP files, or on from where it failed. */
  const more = useCallback(() => {
    if (found.current.length >= limit.current) limit.current += STEP
    void look()
  }, [look])

  // Another project.
  useEffect(() => () => { run.current++; known.current = []; found.current = []; rest.current = null; limit.current = STEP; setFinder(nothing) }, [fs])
  return { finder, start, more, stop }
}

/** All the project's files, up to `STEP`. `more`: there were more than that. */
export async function everyFile(fs: Pick<FileSystem, 'find' | 'findPage'>) {
  let files: string[] = [], rest: Walked['rest'] = null
  do {
    const page = await fs.find(rest, fs.findPage ?? PAGE)
    files = files.concat(page.files)
    rest = page.rest
  } while (rest && files.length < STEP)
  return { files, more: Boolean(rest) }
}

/** How well a name fits what was typed: lower is better, Infinity is not at all. */
export function score(term: string, candidate: string) {
  const text = candidate.toLowerCase()
  if (!term) return 0
  const exact = text.indexOf(term)
  if (exact >= 0) return exact
  let offset = 0
  for (const character of term) {
    offset = text.indexOf(character, offset) + 1
    if (!offset) return Infinity
  }
  return 100 + offset
}

/** The files that fit best, best first. Goes through all of them once: there can be hundreds of thousands. */
export function bestFiles(paths: Iterable<string>, term: string, count: number) {
  const byScore: string[][] = []
  for (const path of paths) {
    const cut = path.lastIndexOf('/')
    const fit = Math.min(score(term, path.slice(cut + 1)), cut > 0 ? score(term, path.slice(0, cut)) + 15 : Infinity)
    if (fit < Infinity) (byScore[fit] ??= []).push(path)
  }
  const best = new Set<string>()
  for (const group of byScore) for (const path of group ?? []) {
    best.add(path)
    if (best.size === count) return [...best]
  }
  return [...best]
}
