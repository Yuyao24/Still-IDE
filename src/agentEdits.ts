/** The assistant's edits, applied to a file the person may have changed while the approval card waited.
 *
 *  Everything here is pure: Ide.tsx decides what goes to the editor and what goes to disk. */
import { diff } from '@codemirror/merge'
import { normalize } from './bridge'

/** Lines `from` to `to` (not included) replaced by `lines`. */
type Hunk = { from: number; to: number; lines: string[] }

/** The line changes from `a` to `b`. Each different line stands for one character, so the text diff
 *  works line by line. */
function hunks(a: string[], b: string[]): Hunk[] {
  let start = 0, endA = a.length, endB = b.length
  while (start < endA && start < endB && a[start] === b[start]) start++
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) { endA--; endB-- }
  if (start === endA && start === endB) return []
  const ids = new Map<string, number>()
  const encode = (lines: string[]) => lines.map(line => {
    let id = ids.get(line)
    if (id === undefined) ids.set(line, id = ids.size)
    return String.fromCharCode(id)
  }).join('')
  const left = encode(a.slice(start, endA)), right = encode(b.slice(start, endB))
  // More different lines than there are characters: one change covering them all.
  if (ids.size > 0xffff) return [{ from: start, to: endA, lines: b.slice(start, endB) }]
  return diff(left, right, { scanLimit: 5000 }).map(change => ({ from: start + change.fromA, to: start + change.toA, lines: b.slice(start + change.fromB, start + change.toB) }))
    // The diff can include a change that changes nothing.
    .filter(hunk => hunk.to > hunk.from || hunk.lines.length)
}

/** Makes the change from `before` to `after` in `now`, a later version of `before`. Null when `now` changed
 *  the same lines, or added lines at the same place: neither side is ever dropped to make it fit. */
export function rebaseEdit(before: string, after: string, now: string): string | null {
  before = normalize(before); after = normalize(after); now = normalize(now)
  if (now === before) return after
  if (now === after || after === before) return now
  const lines = before.split('\n')
  const all = [...hunks(lines, after.split('\n')), ...hunks(lines, now.split('\n'))].sort((a, b) => a.from - b.from || a.to - b.to)
  // The empty text after a file's last newline isn't a line of its own: typing there is adding at the end.
  const end = lines.at(-1) === '' ? lines.length - 1 : lines.length
  const adds = (hunk: Hunk) => hunk.lines.length > 0 && Math.min(hunk.to, end) <= hunk.from
  const out: string[] = []
  let at = 0
  for (const [index, hunk] of all.entries()) {
    const previous = all[index - 1]
    if (hunk.from < at || (previous && previous.from === hunk.from && adds(previous) && adds(hunk))) return null
    out.push(...lines.slice(at, hunk.from), ...hunk.lines)
    at = hunk.to
  }
  return [...out, ...lines.slice(at)].join('\n')
}
