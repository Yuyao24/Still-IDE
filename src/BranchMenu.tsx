import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Check, GitBranch, Plus, Search } from 'lucide-react'
import type { Branches } from './bridge'
import { Icon, useExitAnimation } from './ui'
import { usedPointer } from './motion'

interface Props {
  x: number
  y: number
  branches: Branches
  /** What the remote branches are listed under ("On GitHub"). */
  remoteLabel: string
  /** The button it hangs from: it has the focus again after. */
  from: HTMLElement
  onCheckout: (branch: string) => void
  onCreate: (name: string) => void
  onClose: () => void
}

/** Every branch, narrowed as you type. The arrow keys move, Enter chooses, Escape closes. */
export function BranchMenu({ x, y, branches, remoteLabel, from, onCheckout, onCreate, onClose }: Props) {
  const ref = useRef<HTMLDivElement>(null)
  const [byPointer] = useState(usedPointer)
  const [query, setQuery] = useState('')
  const [index, setIndex] = useState(-1)
  const [position, setPosition] = useState({ left: x, top: y, height: innerHeight - y - 12 })
  useExitAnimation(ref, 120)
  useLayoutEffect(() => {
    const width = ref.current?.offsetWidth ?? 290
    // Below the button; in a short window it moves up rather than shrink to nothing.
    const top = Math.max(6, Math.min(y, innerHeight - 252))
    setPosition({ left: Math.max(6, Math.min(x, innerWidth - width - 6)), top, height: Math.min(460, innerHeight - top - 12) })
  }, [x, y])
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

  const term = query.trim()
  const matches = (name: string) => name.toLowerCase().includes(term.toLowerCase())
  const local = branches.local.filter(matches)
  // A remote branch that is already here is listed once, under this computer.
  const here = new Set(branches.local)
  const remote = branches.remote.filter(name => !here.has(name.split('/').slice(1).join('/')) && matches(name))
  const choices: { key: string; run: () => void }[] = [
    ...local.filter(name => name !== branches.current).map(name => ({ key: 'l:' + name, run: () => onCheckout(name) })),
    ...remote.map(name => ({ key: 'r:' + name, run: () => onCheckout(name) })),
    ...(here.has(term) ? [] : [{ key: 'new', run: () => onCreate(term) }]),
  ]
  const at = Math.min(index, choices.length - 1)
  const chosen = choices[at]?.key
  useEffect(() => { ref.current?.querySelector('.is-open')?.scrollIntoView({ block: 'nearest' }) }, [chosen])
  const choose = (key: string) => { onClose(); choices.find(item => item.key === key)?.run() }

  const option = (key: string, label: string, glyph: typeof Check, current = false) =>
    <button key={key} id={'branch-' + key} type="button" role="option" tabIndex={-1} aria-selected={chosen === key} aria-current={current || undefined} disabled={current} title={label}
      className={'menu-item' + (chosen === key ? ' is-open' : '')} onMouseMove={() => { const next = choices.findIndex(item => item.key === key); if (next >= 0) setIndex(next) }} onClick={() => choose(key)}>
      <Icon glyph={glyph} size={13} /><span className="menu-label">{label}</span>
    </button>

  return <div ref={ref} className={'menu branch-menu' + (byPointer ? ' by-pointer' : '')} role="dialog" aria-label="Switch branch" style={{ left: position.left, top: position.top, maxHeight: position.height, transformOrigin: `${x - position.left}px 0` }}>
    <label className="menu-search"><Icon glyph={Search} size={13} />
      <input autoFocus value={query} spellCheck={false} autoComplete="off" placeholder="Find a branch" role="combobox" aria-label="Find a branch" aria-expanded="true" aria-controls="branch-list" aria-autocomplete="list"
        aria-activedescendant={chosen ? 'branch-' + chosen : undefined}
        // With nothing typed nothing is chosen, so Enter alone can't switch branch.
        onChange={event => { setQuery(event.target.value); setIndex(event.target.value.trim() ? 0 : -1) }}
        onKeyDown={event => {
          if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault()
            if (choices.length) setIndex(event.key === 'ArrowDown' ? (at + 1) % choices.length : at <= 0 ? choices.length - 1 : at - 1)
          } else if (event.key === 'Enter') { event.preventDefault(); if (chosen) choose(chosen) }
          else if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose() }
          else if (event.key === 'Tab') event.preventDefault()
        }} />
    </label>
    <div id="branch-list" className="branch-list" role="listbox" aria-label="Branches">
      {local.length > 0 && <div role="group" aria-label="On this computer"><div className="menu-group" aria-hidden="true">On this computer</div>
        {local.map(name => option('l:' + name, name, name === branches.current ? Check : GitBranch, name === branches.current))}</div>}
      {remote.length > 0 && <div role="group" aria-label={remoteLabel}><div className="menu-group" aria-hidden="true">{remoteLabel}</div>
        {remote.map(name => option('r:' + name, name, GitBranch))}</div>}
      {choices.some(item => item.key === 'new') && <div className="branch-new">
        {(local.length > 0 || remote.length > 0) && <div className="menu-separator" />}
        {option('new', term ? `Create branch “${term}”…` : 'Create branch…', Plus)}
      </div>}
    </div>
  </div>
}
