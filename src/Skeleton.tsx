// What stands in for text that is still on its way: one hairline where each line of text will be, with a
// darker stretch gliding along them. A quick answer never shows them, and once they're there they stay
// long enough not to flash.
import { type CSSProperties, type ReactNode, useEffect, useRef, useState } from 'react'

/** Waiting for less than this shows nothing. */
export const SHOW_AFTER = 300
/** Once the hairlines are there, they stay at least this long. */
export const SHOW_AT_LEAST = 400
/** How long they take to fade out over what arrived (as .skeleton in styles.css). */
const LEAVE = 200

type Phase = 'blank' | 'lines' | 'leaving' | 'done'

/** `skeleton` holds the place of `children` while `waiting`. */
export function Arriving({ waiting, skeleton, children }: { waiting: boolean; skeleton: ReactNode; children: ReactNode }) {
  const [phase, setPhase] = useState<Phase>(waiting ? 'blank' : 'done')
  const since = useRef(0)
  useEffect(() => {
    let next: [Phase, number] | null = null
    if (waiting) {
      if (phase === 'blank') next = ['lines', SHOW_AFTER]
      else if (phase !== 'lines') next = ['blank', 0]
    } else if (phase === 'lines') next = ['leaving', Math.max(0, since.current + SHOW_AT_LEAST - performance.now())]
    else if (phase === 'leaving') next = ['done', LEAVE]
    else if (phase === 'blank') next = ['done', 0]
    if (!next) return
    const [to, wait] = next
    const go = () => { if (to === 'lines') since.current = performance.now(); setPhase(to) }
    if (!wait) { go(); return }
    const timer = setTimeout(go, wait)
    return () => clearTimeout(timer)
  }, [waiting, phase])
  // Nothing of what arrived is drawn under hairlines that still have to stay a moment.
  const arrived = !waiting && phase !== 'lines'
  return <div className="arriving" aria-busy={!arrived}>
    {phase !== 'done' && <div className={'skeleton is-' + phase} aria-hidden="true">{skeleton}</div>}
    {phase === 'lines' && <span className="spoken" role="status">Loading…</span>}
    {arrived && <div className={phase === 'done' ? undefined : 'arrived'}>{children}</div>}
  </div>
}

/** The hairline of one line of text: how wide it is, and its turn to be drawn. */
export function Hairline({ width, turn }: { width: string; turn: number }) {
  return <i className="hairline" style={{ '--width': width, '--turn': turn } as CSSProperties}>{'\u00a0'}</i>
}
