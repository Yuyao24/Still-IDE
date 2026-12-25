import { useEffect, useMemo, useRef, useState } from 'react'
import { CaseSensitive, ChevronDown, ChevronRight, Regex, WholeWord, X } from 'lucide-react'
import { type SearchMore, type SearchOptions, type SearchResult, count, fileName, parentPath } from './bridge'
import { FileIcon, Icon, IconButton } from './ui'

interface Props {
  search: (query: string, options: SearchOptions, more?: SearchMore) => Promise<SearchResult>
  remote: boolean
  focusKey: number
  onOpen: (path: string, line: number, column: number, length: number) => void
  seed?: { query: string; key: number; /** Search only in this folder. */ folder?: string } | null
  /** The search was cleared: the seed no longer stands, nor its folder. */
  onClear: () => void
}

const MAX_MATCHES = 2000

/** The results so far and the next ones, as one. */
export function joined(first: SearchResult, next: SearchResult, more: SearchMore): SearchResult {
  const all = first.matches.concat(next.matches)
  const matches = all.slice(0, MAX_MATCHES)
  const full = all.length >= MAX_MATCHES
  const large = 'only' in more
  const rest = full ? null : large ? first.rest : next.rest
  return {
    matches, files: new Set(matches.map(match => match.path)).size,
    truncated: full || !!rest || next.truncated,
    // Large files were counted when they were left out.
    scanned: (first.scanned ?? 0) + (large ? 0 : next.scanned ?? 0),
    rest,
    large: full || large ? [] : (first.large ?? []).concat(next.large ?? []),
  }
}

export function summary(result: SearchResult, folder: string) {
  const place = folder ? ' in ' + fileName(folder) : ''
  const { matches, files, rest, scanned = 0, large = [] } = result
  if (!matches.length) return 'No results' + (rest ? place + ' so far' : folder || scanned <= large.length ? place : ` in ${count(scanned - large.length)} ${scanned - large.length === 1 ? 'file' : 'files'}`)
  // Without a place to go on, it stopped because there were too many.
  return `${count(matches.length)}${result.truncated && !rest ? '+' : ''} ${matches.length === 1 ? 'result' : 'results'} in ${count(files)} ${files === 1 ? 'file' : 'files'}${place}${rest ? ' so far' : ''}`
}

export function SearchPanel({ search, remote, focusKey, onOpen, seed, onClear }: Props) {
  const [query, setQuery] = useState('')
  const [options, setOptions] = useState<SearchOptions>({ regex: false, caseSensitive: false, wholeWord: false })
  const [result, setResult] = useState<SearchResult | null>(null)
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [collapsed, setCollapsed] = useState(new Set<string>())
  const input = useRef<HTMLInputElement>(null)
  const folder = seed?.folder ?? ''
  const request = useRef(0)
  const notes = useRef<HTMLDivElement>(null)

  useEffect(() => { input.current?.focus(); input.current?.select() }, [focusKey])
  useEffect(() => { if (seed && (seed.query || seed.folder)) { setQuery(seed.query); requestAnimationFrame(() => { input.current?.focus(); input.current?.select() }) } }, [seed?.key])

  useEffect(() => {
    const id = ++request.current
    if (!query.trim()) { setResult(null); setError(''); setBusy(false); return }
    setBusy(true)
    const timer = setTimeout(() => {
      search(query, folder ? { ...options, folder } : options).then(found => {
        if (id !== request.current) return
        setResult(found); setError(''); setCollapsed(new Set())
      }).catch(failure => { if (id === request.current) { setError(String(failure)); setResult(null) } })
        .finally(() => { if (id === request.current) setBusy(false) })
    }, remote ? 600 : 250)
    return () => clearTimeout(timer)
  }, [query, options, search, remote, folder])

  /** Keep searching, or search the large files too: the results join the ones already there. */
  function goOn(more: SearchMore) {
    if (busy || !result) return
    const id = ++request.current
    setBusy(true)
    search(query, folder ? { ...options, folder } : options, more).then(found => {
      if (id !== request.current) return
      // The line that was pressed goes away.
      if (notes.current?.contains(document.activeElement)) input.current?.focus({ preventScroll: true })
      setResult(joined(result, found, more)); setError('')
    }).catch(failure => { if (id === request.current) setError(String(failure)) })
      .finally(() => { if (id === request.current) setBusy(false) })
  }

  const groups = useMemo(() => {
    const map = new Map<string, SearchResult['matches']>()
    for (const match of result?.matches ?? []) map.set(match.path, [...(map.get(match.path) ?? []), match])
    return [...map.entries()]
  }, [result])

  const toggle = (key: 'regex' | 'caseSensitive' | 'wholeWord', label: string, glyph: typeof Regex) =>
    <IconButton glyph={glyph} size={15} label={label} className={'small' + (options[key] ? ' is-on' : '')} aria-pressed={options[key]}
      onClick={() => setOptions(value => ({ ...value, [key]: !value[key] }))} />

  function preview(text: string, column: number, skipped = 0) {
    const start = Math.max(0, column - 1 - skipped)
    let length = query.length
    if (options.regex) {
      try { length = new RegExp(query, options.caseSensitive ? '' : 'i').exec(text.slice(start))?.[0].length ?? query.length } catch { /* invalid */ }
    }
    const head = text.slice(Math.max(0, start - 14), start).trimStart()
    return <><span>{start > 14 || skipped ? '…' : ''}{head}</span><mark>{text.slice(start, start + length)}</mark><span>{text.slice(start + length)}</span></>
  }

  return <>
    <div className="side-head"><h2 className="section-label">Search</h2>{(query || folder) && <IconButton glyph={X} label="Clear search" onClick={() => { setQuery(''); onClear() }} />}</div>
    <div className="px-5 pb-2">
      <div className="search-field">
        <input ref={input} className="field" placeholder={folder ? 'Search in ' + fileName(folder) : remote ? 'Search files on the server' : 'Search in files'} title={folder || undefined} value={query} spellCheck={false}
          aria-label={'Search in ' + (folder || 'files')} onChange={event => setQuery(event.target.value)}
          onKeyDown={event => { if (event.key === 'Enter' && result?.matches[0]) { const m = result.matches[0]; onOpen(m.path, m.line, m.column, query.length) } }} />
        <div className="search-toggles">
          {toggle('caseSensitive', 'Match case', CaseSensitive)}
          {toggle('wholeWord', 'Match whole word', WholeWord)}
          {toggle('regex', 'Use regular expression', Regex)}
        </div>
      </div>
      <p className="help mt-1.5" aria-live="polite">
        {busy ? 'Searching…' : error ? error : result ? summary(result, folder) : ''}
      </p>
    </div>
    {result && !!(result.rest || result.large?.length) && <div ref={notes} className="search-notes" role="status">
      {!!result.rest && <p>Stopped after {count(result.scanned ?? 0)} files.
        <button type="button" className="more-link" aria-disabled={busy} onClick={() => goOn({ rest: result.rest })}>Keep searching</button></p>}
      {!!result.large?.length && <p>{count(result.large.length)} {result.large.length === 1 ? 'file over 1 MB was' : 'files over 1 MB were'} left out.
        <button type="button" className="more-link" aria-disabled={busy} onClick={() => goOn({ only: result.large! })}>Search {result.large.length === 1 ? 'it' : 'them'} too</button></p>}
    </div>}
    <div className="tree-scroll search-results">
      {groups.map(([path, matches]) => {
        const open = !collapsed.has(path)
        return <div key={path}>
          <button className="search-file" onClick={() => setCollapsed(value => { const next = new Set(value); if (open) next.add(path); else next.delete(path); return next })} aria-expanded={open} title={path}>
            <Icon glyph={open ? ChevronDown : ChevronRight} size={12} /><FileIcon path={path} size={13} />
            <span className="truncate">{fileName(path)}</span><span className="help truncate">{parentPath(path)}</span><span className="search-count">{matches.length}</span>
          </button>
          {open && matches.map(match => <button key={match.line + ':' + match.column} className="search-hit" title={'Line ' + match.line}
            onClick={() => onOpen(match.path, match.line, match.column, options.regex ? 0 : query.length)}>
            <span className="search-line">{match.line}</span><span className="search-preview">{preview(match.preview, match.column, match.skipped)}</span>
          </button>)}
        </div>
      })}
    </div>
  </>
}
