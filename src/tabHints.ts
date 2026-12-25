import { fileName, parentPath } from './bridge'

/** For open files with the same name: the part of the folder that tells each apart ("src", or "a/models"
 *  where "models" is there twice). The one in the project's own folder needs none. */
export function tabHints(paths: string[]): Map<string, string> {
  const hints = new Map<string, string>()
  const named = new Map<string, Set<string>>()
  for (const path of paths) named.set(fileName(path), (named.get(fileName(path)) ?? new Set()).add(path))
  for (const same of named.values()) {
    if (same.size < 2) continue
    const folders = [...same].map(path => parentPath(path).split('/').filter(Boolean))
    ;[...same].forEach((path, index) => {
      const own = folders[index]
      const end = (parts: string[], count: number) => parts.slice(-count).join('/')
      let count = 1
      while (count < own.length && folders.some((other, at) => at !== index && end(other, count) === end(own, count))) count++
      if (own.length) hints.set(path, end(own, count))
    })
  }
  return hints
}
