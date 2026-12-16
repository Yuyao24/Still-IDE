import { useEffect, useState } from 'react'
import { type JournalEntry, clock, journal, sameDay } from './activity'
import { Modal } from './ui'

export function useJournal() {
  const [entries, setEntries] = useState(journal.list)
  useEffect(() => journal.subscribe(() => setEntries(journal.list())), [])
  return entries
}

export function entryText(entry: JournalEntry) {
  return <>{entry.text}{entry.detail && <span className="muted"> {entry.detail}</span>}</>
}

/** Records split where more than half an hour passes between one and the next. */
function runs(items: JournalEntry[]) {
  const out: JournalEntry[][] = []
  for (const entry of items) {
    const last = out.at(-1)?.at(-1)
    if (last && Math.abs(entry.time - last.time) <= 30 * 60000) out.at(-1)!.push(entry)
    else out.push([entry])
  }
  return out
}

function dayLabel(time: number) {
  const now = Date.now()
  if (sameDay(time, now)) return 'Today'
  if (sameDay(time, now - 86400000)) return 'Yesterday'
  return new Date(time).toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long' })
}

/** Every recorded step, newest first, grouped by day. Optionally only one project. */
export function JournalSheet({ root, onClose, onOpen }: { root?: string; onClose: () => void; onOpen?: (entry: JournalEntry) => void }) {
  const all = useJournal()
  const [mine, setMine] = useState(Boolean(root))
  const entries = [...all].reverse().filter(entry => !mine || entry.root === root)
  const days: { label: string; items: JournalEntry[] }[] = []
  for (const entry of entries.slice(0, 300)) {
    const label = dayLabel(entry.time)
    if (days.at(-1)?.label === label) days.at(-1)!.items.push(entry)
    else days.push({ label, items: [entry] })
  }
  return <Modal title="Journal" onClose={onClose} wide centered>
    <div className="sheet-body journal-sheet">
      {root && <nav className="under-tabs small" aria-label="Journal scope">
        <button className={mine ? 'is-active' : ''} onClick={() => setMine(true)}>This project</button>
        <button className={!mine ? 'is-active' : ''} onClick={() => setMine(false)}>Everything</button>
      </nav>}
      {!days.length && <p className="help">Nothing yet. Saving files, running code and committing are noted here as you work.</p>}
      {days.map(day => <section key={day.label}>
        <h3>{day.label}</h3>
        {/* Like a chat: records close in time run together under one time; a gap of more than
            half an hour starts a new run with its own time. Each record's time shows on hover. */}
        {runs(day.items).map(run => <div key={run[0].id} className="journal-run">
          <time className="journal-run-time">{clock(run[0].time)}</time>
          {run.map(entry => <button key={entry.id} className="journal-row" onClick={() => onOpen?.(entry)} disabled={!onOpen}>
            <time>{clock(entry.time)}</time><span>{entryText(entry)}</span>{!mine && <small>{entry.project}</small>}
          </button>)}
        </div>)}
      </section>)}
      {entries.length > 0 && <div className="sheet-actions"><button className="text-btn" onClick={() => journal.clear()}>Clear journal</button></div>}
    </div>
  </Modal>
}
