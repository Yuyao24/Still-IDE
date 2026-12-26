import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Check, Search } from 'lucide-react'
import { fileName, parentPath } from './bridge'
import { FileIcon, Icon, useExitAnimation } from './ui'
import { usedPointer } from './motion'

export interface OpenTab { id: string; path: string; /** " · diff" and the like. */ note: string; unsaved: boolean }

/** Every open tab, narrowed as you type: for when they don't all fit. The arrow keys move, Enter goes there,
 *  Escape closes. It hangs from `from`, their right edges together. */
export function OpenTabs({ tabs, selected, from, onPick, onCloseSaved, onClose }: {
  tabs: OpenTab[]; selected: string; from: HTMLElement; onPick: (id: string) => void; onCloseSaved: () => void; onClose: () => void
}) {
  const ref = useRef<HTMLDivElement>(null)
  const [byPointer] = useState(usedPointer)
  const [query, setQuery] = useState('')
  const [chosen, setChosen] = useState(selected)
  const [box] = useState(() => {
    const at = from.getBoundingClientRect()
    const top = Math.max(6, Math.min(at.bottom + 8, innerHeight - 252))
    return { left: Math.max(6, Math.min(at.right - 280, innerWidth - 286)), top, maxHeight: Math.min(460, innerHeight - top - 12), transformOrigin: '100% 0' }
  })
  useExitAnimation(ref, 120)
  useLayoutEffect(() => {
    const node = ref.current
    return () => { if (document.activeElement === document.body || node?.contains(document.activeElement)) from.focus({ preventScroll: true }) }
  }, [from])
  useEffect(() => {
    const close = (event: Event) => { if (!ref.current?.contains(event.target as Node)) onClose() }
    addEventListener('mousedown', close, true)
    addEventListener('blur', onClose)
    addEventListener('resize', onClose)
    return () => { removeEventListener('mousedown', close, true); removeEventListener('blur', onClose); removeEventListener('resize', onClose) }
  }, [onClose])

  const term = query.trim().toLowerCase()
  const found = tabs.filter(tab => tab.path.toLowerCase().includes(term))
  const at = Math.max(0, found.findIndex(tab => tab.id === chosen))
  const current = found[at]?.id
  useEffect(() => { ref.current?.querySelector('.is-open')?.scrollIntoView({ block: 'nearest' }) }, [current])
  const pick = (id: string) => { onClose(); onPick(id) }

  return <div ref={ref} className={'menu branch-menu open-tabs' + (byPointer ? ' by-pointer' : '')} role="dialog" aria-label="Open tabs" style={box}>
    <label className="menu-search"><Icon glyph={Search} size={13} />
      <input autoFocus value={query} spellCheck={false} autoComplete="off" placeholder="Find an open tab" role="combobox" aria-label="Find an open tab" aria-expanded="true" aria-controls="open-tabs" aria-autocomplete="list"
        aria-activedescendant={current ? 'open-tab-' + tabs.findIndex(tab => tab.id === current) : undefined} onChange={event => setQuery(event.target.value)}
        onKeyDown={event => {
          if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault()
            if (found.length) setChosen(found[(at + (event.key === 'ArrowDown' ? 1 : found.length - 1)) % found.length].id)
          } else if (event.key === 'Enter') { event.preventDefault(); if (current) pick(current) }
          else if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose() }
        }} />
    </label>
    <div id="open-tabs" className="branch-list" role="listbox" aria-label="Open tabs">
      {found.map(tab => <button key={tab.id} id={'open-tab-' + tabs.indexOf(tab)} type="button" role="option" tabIndex={-1} aria-selected={tab.id === current} aria-current={tab.id === selected || undefined} title={tab.path}
        className={'menu-item' + (tab.id === current ? ' is-open' : '')} onMouseMove={() => setChosen(tab.id)} onClick={() => pick(tab.id)}>
        <FileIcon path={tab.path} size={13} /><span className="menu-label">{fileName(tab.path)}{tab.note}<small className="tab-hint">{parentPath(tab.path)}</small></span>
        {tab.unsaved && <i className="unsaved-mark" aria-label="unsaved" />}{tab.id === selected && <Icon glyph={Check} size={13} />}
      </button>)}
      {!found.length && <p className="menu-group">No open tab has that name.</p>}
    </div>
    <div className="menu-separator" />
    <button type="button" className="menu-item" onClick={() => { onClose(); onCloseSaved() }}><span className="menu-label">Close saved tabs</span></button>
  </div>
}
