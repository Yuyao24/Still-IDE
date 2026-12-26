// Notifications: what is on screen now, and the list behind the bell. One store for the whole window, so
// code without a component (saving settings) can report too.
import { useSyncExternalStore } from 'react'
import type { LucideIcon } from 'lucide-react'

export type NoticeKind = 'info' | 'done' | 'warn' | 'error' | 'busy'
export interface NoticeAction { label: string; run: () => void }
export interface NoticeOptions {
  kind?: NoticeKind
  /** A second, quieter line. Without it, a message of several sentences is split after the first. */
  detail?: string
  actions?: NoticeAction[]
  icon?: LucideIcon
  /** What this is about ("save:src/app.py"), for settle(). A newer notice about the same thing replaces it. */
  about?: string
}
export interface Notice extends Required<Pick<NoticeOptions, 'kind' | 'detail' | 'actions'>> {
  id: number
  /** Stays the same when a newer one takes its place on screen, so that the card changes and doesn’t come in again. */
  key: number
  title: string
  icon?: LucideIcon
  about?: string
  time: number
  /** How often it was reported in a row. */
  times: number
  seen: boolean
}
/** Reports something. Text is information; an Error, or anything given to `fail`, is a failure. */
export interface Notify {
  (message: unknown, options?: NoticeOptions): void
  fail: (error: unknown, options?: NoticeOptions) => void
  done: (message: string, options?: NoticeOptions) => void
}

interface State {
  /** The newest first. */
  list: Notice[]
  /** The ids on screen, the newest last (at the bottom). */
  shown: number[]
  /** The list behind the bell is open. */
  open: boolean
  /** Counts what arrived, for the bell's swing. */
  arrived: number
}

const MOST_SHOWN = 3
const MOST_KEPT = 100

let state: State = { list: [], shown: [], open: false, arrived: 0 }
let lastId = 0
const listeners = new Set<() => void>()
function set(next: Partial<State>) { state = { ...state, ...next }; listeners.forEach(listener => listener()) }
const change = (id: number, next: Partial<Notice>) => state.list.map(item => item.id === id ? { ...item, ...next } : item)

export const notices = {
  subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener) } },
  get: () => state,
  unseen: () => state.list.filter(item => !item.seen).length,

  add(message: unknown, options: NoticeOptions = {}) {
    const { title, detail } = options.detail === undefined ? split(plainText(message)) : { title: plainText(message), detail: options.detail }
    if (!title) return
    const kind = options.kind ?? (message instanceof Error ? 'error' : 'info')
    const same = state.list.find(item => item.kind === kind && item.title === title && item.detail === detail)
    // About the same thing but no longer the same: the older one is out of date.
    const old = same ?? state.list.find(item => options.about !== undefined && item.about === options.about)
    const id = ++lastId
    const notice: Notice = {
      id, key: old && state.shown.includes(old.id) ? old.key : id, kind, title, detail, icon: options.icon, about: options.about, actions: options.actions ?? [],
      time: Date.now(), times: same ? same.times + 1 : 1, seen: state.open,
    }
    let shown = state.open ? [] : [...state.shown.filter(id => id !== old?.id), notice.id]
    if (shown.length > MOST_SHOWN) {
      // The oldest makes room, but an error only when all are errors: those stay until closed.
      const out = shown.slice(0, -1).find(id => state.list.find(item => item.id === id)?.kind !== 'error') ?? shown[0]
      shown = shown.filter(id => id !== out)
    }
    set({ list: [notice, ...state.list.filter(item => item !== old)].slice(0, MOST_KEPT), shown, arrived: state.arrived + (kind === 'busy' ? 0 : 1) })
  },

  /** Off the screen, still in the list. `seen`: the person closed or used it, so the bell doesn't count it. */
  hide(id: number, seen: boolean) {
    set({ shown: state.shown.filter(item => item !== id), list: seen ? change(id, { seen: true }) : state.list })
  },
  run(id: number, action: NoticeAction) { notices.hide(id, true); action.run() },
  /** What a notice was about is over (the file did save): it leaves the screen, and offers nothing more. */
  settle(about: string) {
    const over = state.list.filter(item => item.about === about)
    if (!over.length) return
    const ids = new Set(over.map(item => item.id))
    set({ shown: state.shown.filter(id => !ids.has(id)), list: state.list.map(item => ids.has(item.id) ? { ...item, actions: [], about: undefined, seen: true } : item) })
  },
  /** Something under way is over, or can be seen elsewhere: nothing is left of it. */
  drop(about: string) {
    const over = state.list.find(item => item.kind === 'busy' && item.about === about)
    if (over) set({ shown: state.shown.filter(id => id !== over.id), list: state.list.filter(item => item !== over) })
  },
  /** The person went elsewhere: it isn't in the way there, and stays in the list. */
  leave(about: string) {
    const ids = new Set(state.list.filter(item => item.about === about).map(item => item.id))
    if (state.shown.some(id => ids.has(id))) set({ shown: state.shown.filter(id => !ids.has(id)) })
  },
  /** The project closed: what the notices offered can't be done any more. */
  retire() { if (state.list.some(item => item.actions.length)) set({ list: state.list.map(item => item.actions.length ? { ...item, actions: [], about: undefined } : item) }) },
  /** Whether a failure about this was reported and isn’t over. */
  reported: (about: string) => state.list.some(item => item.about === about),
  /** Opening the list shows everything in it, so nothing is left to count once it closes. */
  open() { set({ open: true, shown: [] }) },
  close() { set({ open: false, list: state.list.some(item => !item.seen) ? state.list.map(item => ({ ...item, seen: true })) : state.list }) },
  clear() { set({ list: [], shown: [] }) },
}

export const useNotices = () => useSyncExternalStore(notices.subscribe, notices.get)

const plainText = (message: unknown) => (message instanceof Error ? message.message : String(message)).trim()

/** The first sentence, and the rest as the quieter line. */
export function split(text: string): { title: string; detail: string } {
  const parts = /^([^\n]{8,110}?[.!?])\s+(?=[\p{Lu}“‘"])([\s\S]+)$/u.exec(text)
  return parts ? { title: parts[1].replace(/\.$/, ''), detail: parts[2] } : { title: text, detail: '' }
}

export const notify: Notify = Object.assign((message: unknown, options?: NoticeOptions) => notices.add(message, options), {
  fail: (error: unknown, options?: NoticeOptions) => notices.add(error, { kind: 'error', ...options }),
  done: (message: string, options?: NoticeOptions) => notices.add(message, { kind: 'done', ...options }),
})

/** Why something couldn't be written, as a sentence. */
export function writeProblem(error: unknown): string {
  const text = plainText(error).replace(/^Error: /, '')
  if (/os error (28|112|39)\b|no space left|not enough space|disk is full/i.test(text)) return 'The disk is full.'
  if (/os error (13|5|30)\b|permission denied|access is denied|read-only file system/i.test(text)) return 'Still isn’t allowed to write there.'
  return /[.!?…]$/.test(text) ? text : text + '.'
}

const failing = new Set<string>()
/** Watches a save that happens by itself. Its first failure is reported, and then none until it has worked again:
 *  it would fail at each keystroke. */
export function watchSave(about: string, task: Promise<unknown>, title: string, after: string): Promise<void> {
  return task.then(() => { if (failing.delete(about)) notices.settle(about) }, error => {
    if (failing.has(about)) return
    failing.add(about)
    notify.fail(title, { about, detail: writeProblem(error) + ' ' + after })
  })
}
