import type { ButtonHTMLAttributes } from 'react'
import { Roll, Tick, useMoment } from './motion'

/** Run, Running while the program does, and a tick for a moment when it ended well. After a failure it is just Run
 *  again: the output and the notice say what went wrong. */
export function RunButton({ running, last, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { running: boolean; last: { code: number | null; time: number } | null }) {
  const ended = useMoment(last?.time, 1400) !== null
  const state = running ? 'running' : ended && last?.code === 0 ? 'done' : 'run'
  return <button type="button" className={'run is-' + state} aria-label={running ? 'Running' : 'Run'} {...props}>
    <Roll id={state} grow text={running ? 'Running' : state === 'done' ? 'Done' : 'Run'} icon={running ? <i className="run-mark" /> : state === 'done' ? <Tick /> : undefined} />
  </button>
}
