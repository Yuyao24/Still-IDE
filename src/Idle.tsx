import { useEffect, useMemo, useState } from 'react'
import { type DayStats, today } from './activity'
import { highlightToHtml } from './Editor'

export interface IdleSource { path: string; project: string; text: string; edited?: number }

/** Resolves after `minutes` without keyboard, pointer or wheel input. Zero turns it off. */
export function useIdle(minutes: number, paused = false) {
  const [idle, setIdle] = useState(false)
  useEffect(() => {
    if (!minutes || paused) { setIdle(false); return }
    let timer = 0
    const reset = () => {
      setIdle(false)
      clearTimeout(timer)
      timer = window.setTimeout(() => setIdle(true), minutes * 60000)
    }
    const events = ['keydown', 'pointerdown', 'pointermove', 'wheel'] as const
    events.forEach(name => addEventListener(name, reset, { passive: true, capture: true }))
    reset()
    return () => { clearTimeout(timer); events.forEach(name => removeEventListener(name, reset, { capture: true })) }
  }, [minutes, paused])
  return [idle, () => setIdle(false)] as const
}

const STARTS = /^\s*(def |class |public |private |protected |static |function |export |fn |pub fn |func |impl |interface |type \w+ = |const \w+ = (async )?\(|async |@\w)/
const LINE_COMMENT = /^\s*(\/\/|#(?!include|define|!)|--|;)/

/** Where each line stands: bracket depth after it, and whether it ends inside a block comment or a
 *  triple-quoted string. Strings and line comments are skipped so their brackets don't count. */
function scan(lines: string[]) {
  let depth = 0, block: '' | '*/' | '"""' | "'''" = ''
  return lines.map(line => {
    for (let i = 0; i < line.length; i++) {
      const rest = line.slice(i)
      if (block) { if (rest.startsWith(block)) { i += block.length - 1; block = '' } continue }
      if (rest.startsWith('/*')) { block = '*/'; i++; continue }
      if (rest.startsWith('"""') || rest.startsWith("'''")) { block = rest.slice(0, 3) as '"""'; i += 2; continue }
      if (rest.startsWith('//') || (rest[0] === '#' && !/^#(include|define|if|endif|\[)/.test(rest))) break
      const ch = line[i]
      if (ch === '"' || ch === "'" || ch === '`') { const close = line.indexOf(ch, i + 1); if (close < 0) break; i = close; continue }
      if ('([{'.includes(ch)) depth++
      else if (')]}'.includes(ch)) depth = Math.max(0, depth - 1)
    }
    return { depth, open: Boolean(block) }
  })
}

const indentOf = (line: string) => line.match(/^\s*/)![0].replace(/\t/g, '    ').length

/** A whole piece of code that starts at `from`: the comments and decorators just above it come along,
 *  and it ends where its brackets close and no comment or string is left open (or, for indented
 *  languages, where the indentation returns), so nothing is cut off mid-comment. Null when no clean
 *  end comes within `most` lines. */
function block(lines: string[], states: ReturnType<typeof scan>, from: number, most: number) {
  let first = from
  while (first > 0 && from - first < 3 && lines[first - 1].trim() && (LINE_COMMENT.test(lines[first - 1]) || /^\s*@\w/.test(lines[first - 1]))) first--
  const base = first > 0 ? states[first - 1].depth : 0
  if (first > 0 && states[first - 1].open) return null
  const startIndent = indentOf(lines[from])
  let last = -1
  for (let index = from; index < lines.length && index - first < most; index++) {
    const state = states[index], next = lines[index + 1]
    if (state.open || state.depth > base) continue
    if (LINE_COMMENT.test(lines[index]) && next !== undefined && LINE_COMMENT.test(next)) continue
    const blankOrOut = next === undefined || !next.trim() || indentOf(next) < startIndent || (indentOf(next) === startIndent && !/^\s*[)\]}]/.test(next))
    if (blankOrOut) { if (index === from) return null; last = index; break }
  }
  return last < 0 ? null : { first, last }
}

function excerpt(source: IdleSource, seed: number) {
  const lines = source.text.split('\n')
  const states = scan(lines)
  // Whole functions, classes and blocks that fit, with no line too long to read at a glance.
  const whole = lines.map((line, index) => STARTS.test(line) && !/^\s*@/.test(line) ? block(lines, states, index, 9) : null)
    .filter((found): found is { first: number; last: number } => Boolean(found) && found!.last - found!.first >= 2)
    .filter(found => lines.slice(found.first, found.last + 1).every(line => line.length <= 96))
    .filter(found => lines.slice(found.first, found.last + 1).some(line => line.trim() && !LINE_COMMENT.test(line)))
  let first: number, last: number
  if (whole.length) ({ first, last } = whole[seed % whole.length])
  else {
    // No whole piece fits: take lines from a start, stopping before anything is left half open.
    const readable = (index: number) => lines.slice(index, index + 4).every(line => line.length <= 96)
    const starts = lines.map((line, index) => STARTS.test(line) && readable(index) ? index : -1).filter(index => index >= 0)
    first = starts.length ? starts[seed % starts.length] : Math.max(0, (seed * 7) % Math.max(1, lines.length - 6))
    last = first
    const base = first > 0 ? states[first - 1].depth : 0
    for (let index = first; index < lines.length && index - first < 7; index++) {
      if (!lines[index].trim() && index - first >= 3) break
      if (states[index].depth < base) break
      if (!states[index].open && !(LINE_COMMENT.test(lines[index]) && LINE_COMMENT.test(lines[index + 1] ?? ''))) last = index
    }
  }
  const chunk = lines.slice(first, last + 1)
  const indent = Math.min(...chunk.filter(line => line.trim()).map(line => line.match(/^\s*/)![0].length))
  // Only a line that is still too long after all that is shortened, and it says so with an ellipsis.
  return { lines: chunk.map(line => line.slice(Number.isFinite(indent) ? indent : 0)).map(line => line.length > 96 ? line.slice(0, 95) + '…' : line), from: first + 1 }
}

/** The lines that carry the code: trailing lines that are only closing brackets are left out. */
function main(lines: string[]) {
  let end = lines.length
  while (end > 1 && /^\s*[)\]}>]+[;,)]*\s*$/.test(lines[end - 1])) end--
  return lines.slice(0, end)
}

function ago(time?: number) {
  if (!time) return ''
  const minutes = Math.round((Date.now() - time) / 60000)
  return minutes < 2 ? 'edited just now' : minutes < 60 ? 'edited ' + minutes + ' minutes ago' : 'edited ' + Math.round(minutes / 60) + ' hours ago'
}

function duration(ms: number) {
  const minutes = Math.round(ms / 60000)
  return minutes < 60 ? minutes + 'm' : Math.floor(minutes / 60) + 'h ' + (minutes % 60) + 'm'
}

/** A calm screen for when you step away: drifting code, one excerpt at a time, the time and today's numbers. */
export function Idle({ sources, onWake, sessionStats, leaving }: { sources: IdleSource[]; onWake: () => void; sessionStats?: Partial<DayStats>; leaving?: boolean }) {
  const [now, setNow] = useState(new Date())
  const [turn, setTurn] = useState(0)
  const [stats] = useState(today)
  const usable = sources.filter(source => source.text.split('\n').filter(line => line.trim()).length >= 3)
    .sort((a, b) => Number(/\.(md|txt|text)$/i.test(a.path)) - Number(/\.(md|txt|text)$/i.test(b.path)))
  useEffect(() => {
    const clockTimer = setInterval(() => setNow(new Date()), 15000)
    const turnTimer = setInterval(() => setTurn(value => value + 1), 12000)
    if (leaving) return () => { clearInterval(clockTimer); clearInterval(turnTimer) }
    const wake = (event: Event) => { event.preventDefault(); event.stopPropagation(); onWake() }
    // A short grace period so the move that hid the cursor doesn't wake it at once.
    const arm = setTimeout(() => {
      addEventListener('keydown', wake, true); addEventListener('pointerdown', wake, true); addEventListener('pointermove', wake, true)
    }, 600)
    return () => {
      clearInterval(clockTimer); clearInterval(turnTimer); clearTimeout(arm)
      removeEventListener('keydown', wake, true); removeEventListener('pointerdown', wake, true); removeEventListener('pointermove', wake, true)
    }
  }, [onWake, leaving])

  // Snippets from your open files float up behind, scattered at different depths: nearer ones
  // larger, clearer and quicker, further ones small and faint.
  const floaters = useMemo(() => {
    if (!usable.length) return []
    let seed = 7
    const random = () => { seed = (seed * 16807) % 2147483647; return (seed - 1) / 2147483646 }
    // Four lanes across the screen, each with snippets spaced out along it, so they rarely overlap.
    const lanes = 4, perLane = 3
    return Array.from({ length: lanes * perLane }, (_, index) => {
      const lane = index % lanes, slot = Math.floor(index / lanes)
      const depth = random()
      const source = usable[index % usable.length]
      const duration = 160 - depth * 70
      return {
        key: index, lines: excerpt(source, index * 3 + 1).lines.slice(0, 3 + Math.floor(random() * 3)),
        x: 3 + lane * 24 + random() * 6, size: 10.5 + depth * 3.5, alpha: 6 + depth * 10,
        duration, delay: -((slot + lane * 0.37 + random() * 0.2) / perLane) * duration,
      }
    })
  }, [usable.length])
  const source = usable.length ? usable[turn % usable.length] : null
  const shown = source ? excerpt(source, turn + source.path.length) : null
  const active = stats.activeMs + (sessionStats?.activeMs ?? 0)

  return <div className={'idle' + (leaving ? ' is-leaving' : '')} role="dialog" aria-label="Idle screen. Press any key to return." aria-hidden={leaving || undefined}>
    <div className="idle-drift" aria-hidden="true">
      {floaters.map(item => <pre key={item.key} className={item.x > 18 && item.x < 72 ? 'is-middle' : undefined} style={{ left: item.x + '%', fontSize: item.size + 'px', color: `color-mix(in srgb, var(--ink) ${item.alpha.toFixed(1)}%, var(--editor))`, animationDuration: item.duration + 's', animationDelay: item.delay + 's' }}>{item.lines.join('\n')}</pre>)}
    </div>
    <span className="idle-hint">Press any key to resume</span>
    {source && shown && <div className="idle-center"><section key={turn} className="idle-excerpt">
      <span className="idle-meta">{source.project} · {source.path} · lines {shown.from}–{shown.from + shown.lines.length - 1}{source.edited ? ' · ' + ago(source.edited) : ''}</span>
      {/* The main piece in the theme's syntax colours (highlightToHtml escapes the text). */}
      <pre dangerouslySetInnerHTML={{ __html: highlightToHtml(main(shown.lines).join('\n'), source.path.split('.').at(-1) ?? '') }} />
      {/* Closing brackets on their own lines hang below without pulling the code off centre. */}
      {shown.lines.length > main(shown.lines).length && <pre className="idle-tail">{shown.lines.slice(main(shown.lines).length).join('\n')}</pre>}
    </section></div>}
    <footer className="idle-foot">
      <div>
        <span className="idle-time">{now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })}</span>
        <span className="idle-date">{now.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long' })}</span>
      </div>
      <div className="idle-stats">
        <span><small>Today</small>{duration(active)}</span>
        <span><small>Lines</small>+{stats.added + (sessionStats?.added ?? 0)}</span>
        <span><small>Runs</small>{stats.runs + (sessionStats?.runs ?? 0) ? (stats.passed + (sessionStats?.passed ?? 0)) + ' passed' : 'none'}</span>
      </div>
    </footer>
  </div>
}
