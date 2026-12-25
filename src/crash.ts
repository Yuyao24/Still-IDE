// What the error screen needs from the window that failed.
import type { Workspace } from './bridge'

export const crash: {
  /** The open project, to come back to it after a reload. */
  workspace: Workspace | null
  /** Keeps the unsaved edits for next time. Resolves to the files it couldn't keep. */
  keepEdits: (() => Promise<string[]>) | null
  /** Stops the program that is running: a reloaded window couldn't show or stop it. */
  stopJob: (() => Promise<unknown>) | null
} = { workspace: null, keepEdits: null, stopJob: null }

const key = 'still.afterReload'

/** Reloads the page, then opens `workspace` again, or Home. */
export function reloadInto(workspace: Workspace | null) {
  try { sessionStorage.setItem(key, JSON.stringify({ workspace })) } catch { /* the usual start */ }
  location.reload()
}

/** What a reload asked for, once: null when this is an ordinary start. */
export function afterReload(): { workspace: Workspace | null } | null {
  try {
    const value = sessionStorage.getItem(key)
    sessionStorage.removeItem(key)
    return value ? JSON.parse(value) as { workspace: Workspace | null } : null
  } catch { return null }
}

/** The components around a failure, innermost first ("Editor · Ide · App"). */
export function componentPath(stack: string | null | undefined): string {
  const names = [...(stack ?? '').matchAll(/^\s*(?:at )?([A-Z][\w$]*)/gm)].map(match => match[1])
  return names.filter(name => !/^(Suspense|Lazy|Profiler|WindowBoundary|PanelBoundary)$/.test(name)).slice(0, 8).join(' · ')
}

export function describe(error: unknown, stack: string | null | undefined): string {
  const text = error instanceof Error ? error.name + ': ' + error.message : String(error)
  const path = componentPath(stack)
  return text.slice(0, 600) + (path ? '\n  at ' + path : '')
}
