// A Notion-style to-do list: tasks in toggle groups (Today, This week, Someday), each with optional
// steps and an optional link to a line of code. Kept on this computer (local storage), shared by
// Home and every project window.
import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent } from 'react'
import { ChevronRight, X } from 'lucide-react'
import { Icon, Modal } from './ui'

export type TaskGroup = 'Today' | 'This week' | 'Someday'
export const taskGroups: TaskGroup[] = ['Today', 'This week', 'Someday']
export interface TaskStep { text: string; done: boolean }
export interface Task {
  id: string; text: string; group: TaskGroup; done: boolean; created: number
  /** A line of code the task is about: the project's root, the file in it, and a 1-based line. */
  link?: { root: string; path: string; line: number }
  steps: TaskStep[]
}

const key = 'still.tasks'
let cache: Task[] | null = null
const listeners = new Set<() => void>()

function read(): Task[] {
  if (cache) return cache
  try {
    const parsed = JSON.parse(localStorage.getItem(key) || '[]') as unknown
    cache = Array.isArray(parsed) ? parsed.filter((item): item is Task => Boolean(item) && typeof (item as Task).text === 'string')
      .map(item => ({ ...item, group: taskGroups.includes(item.group) ? item.group : 'Today', steps: Array.isArray(item.steps) ? item.steps : [] })) : []
  } catch { cache = [] }
  return cache
}
function write(next: Task[]) {
  cache = next
  try { localStorage.setItem(key, JSON.stringify(next)) } catch { /* storage unavailable: kept for this session */ }
  listeners.forEach(listener => listener())
}
// Another window (a second project) changed the list.
addEventListener('storage', event => { if (event.key === key) { cache = null; listeners.forEach(listener => listener()) } })

export const tasks = {
  list: read,
  add(text: string, group: TaskGroup = 'Today', link?: Task['link']) {
    const clean = text.trim()
    if (!clean) return
    write([...read(), { id: Date.now().toString(36) + Math.random().toString(36).slice(2, 6), text: clean, group, done: false, created: Date.now(), link, steps: [] }])
  },
  update(id: string, change: Partial<Task>) { write(read().map(task => task.id === id ? { ...task, ...change } : task)) },
  remove(id: string) { write(read().filter(task => task.id !== id)) },
  clearDone() { write(read().filter(task => !task.done)) },
}

export function useTasks() {
  return useSyncExternalStore(listener => { listeners.add(listener); return () => { listeners.delete(listener) } }, read)
}

const fileName = (path: string) => path.split(/[\\/]/).at(-1) ?? path

/** "/" at the start of the new-task field opens this menu; each choice sets where the task goes. */
const slashChoices: { label: string; hint: string; group?: TaskGroup; link?: boolean }[] = [
  { label: 'Today', hint: 'Due today', group: 'Today' },
  { label: 'This week', hint: 'Later this week', group: 'This week' },
  { label: 'Someday', hint: 'No date', group: 'Someday' },
  { label: 'Link to this line', hint: 'The caret’s line in the open file', link: true },
]

interface ListProps {
  /** Which groups to show (Home shows Today and This week). */
  groups?: TaskGroup[]
  /** The line the caret is on, offered by "/" → Link to this line. */
  here?: () => Task['link'] | null
  onOpen?: (task: Task) => void
  /** Groups that start folded. */
  folded?: TaskGroup[]
  /** The new task starts linked to the caret's line. */
  linked?: boolean
}

export function TaskList({ groups = taskGroups, here, onOpen, folded = [], linked }: ListProps) {
  const all = useTasks()
  const [closed, setClosed] = useState<Record<string, boolean>>(() => Object.fromEntries(folded.map(group => [group, true])))
  const [openSteps, setOpenSteps] = useState<Record<string, boolean>>({})
  const [draft, setDraft] = useState('')
  const [target, setTarget] = useState<{ group: TaskGroup; link?: Task['link'] }>(() => ({ group: groups[0] ?? 'Today', link: linked ? here?.() ?? undefined : undefined }))
  const [slash, setSlash] = useState(0)
  const [editing, setEditing] = useState<string | null>(null)
  const input = useRef<HTMLInputElement>(null)
  useEffect(() => { if (linked) input.current?.focus() }, [linked])
  const slashOpen = draft.startsWith('/')
  const choices = slashChoices.filter(choice => (!choice.link || here) && (!choice.group || groups.includes(choice.group)))
    .filter(choice => choice.label.toLowerCase().includes(draft.slice(1).trim().toLowerCase()))

  function pick(choice: typeof slashChoices[number]) {
    if (choice.group) setTarget(previous => ({ ...previous, group: choice.group! }))
    if (choice.link) { const link = here?.(); if (link) setTarget(previous => ({ ...previous, link })) }
    setDraft(''); setSlash(0)
    input.current?.focus()
  }
  function onKey(event: KeyboardEvent<HTMLInputElement>) {
    if (slashOpen) {
      if (event.key === 'ArrowDown') { event.preventDefault(); setSlash(value => Math.min(choices.length - 1, value + 1)); return }
      if (event.key === 'ArrowUp') { event.preventDefault(); setSlash(value => Math.max(0, value - 1)); return }
      if (event.key === 'Enter') { event.preventDefault(); const choice = choices[slash]; if (choice) pick(choice); return }
      if (event.key === 'Escape') { event.stopPropagation(); setDraft(''); return }
    }
    if (event.key === 'Enter' && draft.trim()) {
      tasks.add(draft, target.group, target.link)
      setDraft(''); setTarget(previous => ({ group: previous.group }))
      if (closed[target.group]) setClosed(previous => ({ ...previous, [target.group]: false }))
    }
    if (event.key === 'Backspace' && !draft && target.link) setTarget(previous => ({ group: previous.group }))
  }

  return <div className="tasks">
    {groups.map(group => {
      const list = all.filter(task => task.group === group)
      const open = !closed[group]
      const left = list.filter(task => !task.done).length
      return <section key={group} className="task-group">
        <button className="task-toggle" aria-expanded={open} onClick={() => setClosed(previous => ({ ...previous, [group]: open }))}>
          <Icon glyph={ChevronRight} size={13} className={open ? 'is-open' : ''} />{group}<span className="task-count">{left ? left + ' open' : list.length ? 'all done' : ''}</span>
        </button>
        {open && <div className="task-rows">
          {list.map(task => <div key={task.id} className={'task' + (task.done ? ' is-done' : '')}>
            <div className="task-row">
              <button className="task-steps-toggle" style={{ visibility: task.steps.length || openSteps[task.id] ? 'visible' : 'hidden' }} aria-label={openSteps[task.id] ? 'Hide steps' : 'Show steps'}
                onClick={() => setOpenSteps(previous => ({ ...previous, [task.id]: !previous[task.id] }))}><Icon glyph={ChevronRight} size={12} className={openSteps[task.id] ? 'is-open' : ''} /></button>
              <Check done={task.done} label={task.text} onChange={() => tasks.update(task.id, { done: !task.done })} />
              {editing === task.id
                ? <EditText value={task.text} onDone={text => { setEditing(null); if (text.trim()) tasks.update(task.id, { text: text.trim() }); else tasks.remove(task.id) }} />
                : <span className="task-text" onDoubleClick={() => setEditing(task.id)} title="Double-click to edit">{task.text}</span>}
              {task.steps.length > 0 && <span className="task-progress">{task.steps.filter(step => step.done).length}/{task.steps.length}</span>}
              {task.link && <button className="task-link" title={'Open ' + task.link.path + ', line ' + task.link.line} onClick={() => onOpen?.(task)} disabled={!onOpen}>{fileName(task.link.path)}:{task.link.line}</button>}
              <span className="task-actions">
                {!task.steps.length && !openSteps[task.id] && <button className="task-act" onClick={() => setOpenSteps(previous => ({ ...previous, [task.id]: true }))}>Add steps</button>}
                <select className="task-move" aria-label="Move to" value={task.group} onChange={event => tasks.update(task.id, { group: event.target.value as TaskGroup })}>
                  {taskGroups.map(item => <option key={item} value={item}>{item}</option>)}
                </select>
                <button className="task-act" aria-label="Delete task" onClick={() => tasks.remove(task.id)}><Icon glyph={X} size={12} /></button>
              </span>
            </div>
            {openSteps[task.id] && <div className="task-steps">
              {task.steps.map((step, index) => <div key={index} className={'task-row task-step' + (step.done ? ' is-done' : '')}>
                <Check done={step.done} label={step.text} small onChange={() => tasks.update(task.id, { steps: task.steps.map((item, at) => at === index ? { ...item, done: !item.done } : item) })} />
                <span className="task-text">{step.text}</span>
                <span className="task-actions"><button className="task-act" aria-label="Delete step" onClick={() => tasks.update(task.id, { steps: task.steps.filter((_, at) => at !== index) })}><Icon glyph={X} size={11} /></button></span>
              </div>)}
              <input className="task-step-new" placeholder="Add a step, press Enter" aria-label={'New step for ' + task.text}
                onKeyDown={event => { const value = event.currentTarget.value.trim(); if (event.key === 'Enter' && value) { tasks.update(task.id, { steps: [...task.steps, { text: value, done: false }] }); event.currentTarget.value = '' } }} />
            </div>}
          </div>)}
        </div>}
      </section>
    })}
    <div className="task-new">
      <span className="task-plus" aria-hidden="true">+</span>
      <input ref={input} value={draft} onChange={event => { setDraft(event.target.value); setSlash(0) }} onKeyDown={onKey} aria-label="New task"
        placeholder={'Add a task to ' + target.group + (here ? ', / for more' : '') + ', press Enter'} spellCheck={false} />
      {(target.group !== (groups[0] ?? 'Today') || target.link) && <span className="task-target">{target.group}{target.link ? ' · ' + fileName(target.link.path) + ':' + target.link.line : ''}</span>}
      {slashOpen && choices.length > 0 && <div className="task-slash" role="listbox">
        {choices.map((choice, index) => <button key={choice.label} role="option" aria-selected={index === slash} className={index === slash ? 'is-active' : ''}
          onMouseDown={event => event.preventDefault()} onClick={() => pick(choice)}><span>{choice.label}</span><small>{choice.hint}</small></button>)}
      </div>}
    </div>
  </div>
}

function Check({ done, label, onChange, small }: { done: boolean; label: string; onChange: () => void; small?: boolean }) {
  return <button className={'task-check' + (done ? ' is-done' : '') + (small ? ' is-small' : '')} role="checkbox" aria-checked={done} aria-label={(done ? 'Mark not done: ' : 'Mark done: ') + label} onClick={onChange}>
    <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M1.5 5.2l2.3 2.3 4.7-5" /></svg>
  </button>
}

function EditText({ value, onDone }: { value: string; onDone: (text: string) => void }) {
  const [text, setText] = useState(value)
  const field = useRef<HTMLInputElement>(null)
  useEffect(() => { field.current?.focus(); field.current?.select() }, [])
  return <input ref={field} className="task-edit" value={text} onChange={event => setText(event.target.value)} onBlur={() => onDone(text)}
    onKeyDown={event => { if (event.key === 'Enter') onDone(text); if (event.key === 'Escape') { event.stopPropagation(); onDone(value) } }} />
}

/** The whole list as a page of its own (from the command palette or the Tasks button). */
export function TasksSheet({ onClose, here, onOpen, linked }: { onClose: () => void; here?: ListProps['here']; onOpen?: ListProps['onOpen']; linked?: boolean }) {
  const all = useTasks()
  const done = all.filter(task => task.done).length
  return <Modal title="Tasks" onClose={onClose} wide centered className="tasks-sheet">
    <div className="sheet-body">
      <p className="tasks-sub">{all.length ? done + ' of ' + all.length + ' done' : 'Nothing yet. Type below and press Enter.'}{done > 0 && <> · <button className="link" onClick={() => tasks.clearDone()}>Clear done</button></>}</p>
      <TaskList here={here} onOpen={onOpen} folded={['Someday']} linked={linked} />
    </div>
  </Modal>
}
