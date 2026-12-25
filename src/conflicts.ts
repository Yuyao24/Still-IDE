/** Conflicting versions of an open file.
 *
 *  When a tab has unsaved changes and another version arrives (the file changed on disk; for a notebook
 *  also the assistant wrote it, another pane sent older text, or a backup brought back a draft), Still
 *  keeps both instead of letting one silently replace the other. The tab's own text stays in `contents`;
 *  each other version goes into `theirs` until the person picks one. A tab with versions waiting can't be
 *  saved, and counts as unsaved, so closing or leaving asks first.
 *
 *  A notebook can collect several versions. Any other file has at most one: what's on disk now.
 *
 *  Everything here is pure: Ide.tsx applies the results through its one tab store (`commitTabs`). */

export type TheirsSource = 'disk' | 'agent' | 'pane' | 'restored'
/** Another version of the file, kept until the person chooses. `modified`: when that version was saved,
 *  where the disk says so. */
export type Theirs = { id: string; text: string; at: number; source: TheirsSource; modified?: number }

/** The parts of an open tab these helpers read and change. */
export type ConflictTab = { id: string; path: string; contents: string; saved: string; diff?: unknown; binary?: unknown; theirs?: Theirs[]; gone?: boolean }

/** Notebooks can collect several versions, and choose between them in the notebook itself. */
export const isNotebookPath = (path: string) => /\.ipynb$/i.test(path)

export const hasConflict = (tab: Pick<ConflictTab, 'theirs'>) => (tab.theirs?.length ?? 0) > 0

/** Edited: text that differs from what was last on disk, or versions still waiting for a choice. */
export const isEdited = (tab: ConflictTab) => (!tab.diff && tab.contents !== tab.saved) || hasConflict(tab)

/** Unsaved: edited, or the file was deleted, so the text is only in the tab. */
export const isDirty = (tab: ConflictTab) => isEdited(tab) || Boolean(tab.gone)

/** The version on disk that a file other than a notebook is waiting for a choice about. */
export const onDisk = (tab: ConflictTab) => isNotebookPath(tab.path) ? undefined : tab.theirs?.at(-1)

let counter = 0
export const versionId = () => 'v' + Date.now().toString(36) + '-' + (++counter).toString(36)

/** Adds a version unless it's the tab's own text or already kept (the newest copy of the same text wins its place). */
export function addTheirs(tab: ConflictTab, text: string, source: TheirsSource, at = Date.now(), id = versionId()): Theirs[] {
  const list = tab.theirs ?? []
  if (text === tab.contents) return list
  return [...list.filter(item => item.text !== text), { id, text, at, source }]
}

/** An edit from a pane that saw `base` when it made the change. Applied only if the tab still holds
 *  `base`; otherwise the tab keeps its text and the pane's text becomes a version to choose from, so
 *  a pane that missed a change never overwrites it. Without a base (or for other files) it applies as
 *  before. */
export function applyEdit<T extends ConflictTab>(tab: T, contents: string, base: string | undefined, at = Date.now(), id = versionId()): T {
  if (contents === tab.contents) return tab
  // Typed (or undone) back to what's on disk: nothing is left to choose.
  if (onDisk(tab)?.text === contents) return { ...tab, contents, theirs: undefined }
  if (base === undefined || base === tab.contents || !isNotebookPath(tab.path)) return { ...tab, contents }
  return { ...tab, theirs: addTheirs(tab, contents, 'pane', at, id) }
}

export type ExternalOutcome = 'same' | 'saved' | 'replaced' | 'conflict'
/** What to do with a tab when its file's text on disk is `disk`.
 *  - same: disk still matches what the tab last saved; nothing to do.
 *  - saved: disk now holds the tab's own text; it's saved (a notebook's versions waiting stay).
 *  - replaced: the tab had nothing unsaved, so it takes the new text.
 *  - conflict: a tab with unsaved work keeps it; the disk text becomes a version to choose from.
 *  `flushFailed`: a pane couldn't hand over its latest text, so the tab is treated as having unsaved
 *  work even if it looks clean. No outcome clears a notebook's versions already waiting. The file is
 *  there, so the tab stops counting as deleted. */
export function applyExternal<T extends ConflictTab>(tab: T, disk: string, source: TheirsSource, flushFailed = false, at = Date.now(), id = versionId(), modified?: number): { tab: T; outcome: ExternalOutcome } {
  if (tab.gone) tab = { ...tab, gone: undefined }
  const notebook = isNotebookPath(tab.path)
  if (disk === tab.saved) return { tab, outcome: 'same' }
  if (disk === tab.contents) return { tab: { ...tab, saved: disk, ...(notebook ? {} : { theirs: undefined }) }, outcome: 'saved' }
  if (!flushFailed && !isDirty(tab)) return { tab: { ...tab, contents: disk, saved: disk }, outcome: 'replaced' }
  if (notebook) return { tab: { ...tab, saved: disk, theirs: addTheirs(tab, disk, source, at, id) }, outcome: 'conflict' }
  return { tab: { ...tab, saved: disk, theirs: [{ id, text: disk, at, source, ...(modified === undefined ? {} : { modified }) }] }, outcome: 'conflict' }
}

/** The tab's file is no longer on disk: the text stays, and there's no other version to choose. */
export function markGone<T extends ConflictTab>(tab: T): T {
  if (tab.gone) return tab
  return isNotebookPath(tab.path) ? { ...tab, gone: true } : { ...tab, gone: true, theirs: undefined }
}

const sources: TheirsSource[] = ['disk', 'agent', 'pane', 'restored']
/** Versions read back from a backup file, checked item by item (anything malformed is left out). */
export function keptVersions(value: unknown): Theirs[] | undefined {
  if (!Array.isArray(value)) return undefined
  const list = value.filter((item): item is Theirs => Boolean(item) && typeof item.id === 'string' && typeof item.text === 'string'
    && typeof item.at === 'number' && sources.includes(item.source))
  return list.length ? list : undefined
}

/** A save refused because versions are waiting for a choice. */
export class ConflictError extends Error {
  constructor(public path: string) {
    super(fileName(path) + (isNotebookPath(path) ? ' has other versions waiting. Choose which to keep before saving.' : ' changed outside Still. Choose which version to keep before saving.'))
    this.name = 'ConflictError'
  }
}

/** A save refused because the file was deleted: only the person brings it back. */
export class DeletedError extends Error {
  constructor(public path: string) {
    super(fileName(path) + ' was deleted outside Still. Save it again to bring it back.')
    this.name = 'DeletedError'
  }
}

/** A pane couldn't hand over its latest text. */
export class FlushError extends Error {
  constructor(public failed: { path: string; error: string }[]) {
    super('Still couldn’t collect the latest changes in ' + failed.map(item => fileName(item.path)).join(', ') + ', so it stopped. Nothing was lost; try again.')
    this.name = 'FlushError'
  }
}

/** After a save of `written` that started when the tab's saved text was `base`: marks it saved only if
 *  nothing changed the tab's idea of the disk meanwhile (an outside change that arrived during the save wins). */
export function markSaved<T extends ConflictTab>(tab: T, base: string, written: string): T {
  return tab.saved === base ? { ...tab, saved: written } : tab
}

/** A draft from a backup, over the file as it is now. If the disk changed since the draft was written
 *  (`changed`), or a choice was still waiting, the disk's text waits as a version to choose from. */
export function draftOver<T extends ConflictTab>(tab: T, draft: string, changed: boolean, kept: Theirs[] | undefined, at = Date.now(), id = versionId()): T {
  const next = { ...tab, contents: draft }
  if (tab.gone) return isNotebookPath(tab.path) && kept ? { ...next, theirs: kept } : next
  if (isNotebookPath(tab.path)) {
    const theirs = changed ? addTheirs({ ...next, theirs: kept }, tab.saved, 'disk', at, id) : kept
    return theirs?.length ? { ...next, theirs } : next
  }
  if ((!changed && !kept) || draft === tab.saved) return next
  return { ...next, theirs: [{ id, text: tab.saved, at, source: 'disk' }] }
}

/** A backup's draft for a file. `current` is the open tab, if any; `fresh` is the tab as the backup
 *  would restore it. A notebook tab changed since it opened keeps its text and gets the draft as a
 *  version; versions kept in the backup come back too. `flushFailed`: a pane couldn't hand over its
 *  text, so the tab counts as changed. */
export function restoreDraft<T extends ConflictTab>(current: T | undefined, fresh: T, flushFailed = false, at = Date.now(), id = versionId()): T {
  if (!current) return fresh
  if (!isNotebookPath(current.path) || (!flushFailed && current.contents === current.saved && !hasConflict(current))) return fresh
  let theirs = addTheirs(current, fresh.contents, 'restored', at, id)
  for (const item of fresh.theirs ?? []) theirs = addTheirs({ ...current, theirs }, item.text, item.source, item.at, item.id)
  return { ...current, theirs }
}

/** Keeps one version: `null` keeps the tab's own text, otherwise the version with that id. Refused
 *  (returns null) if the tab changed since the choice was offered: `snapshot` is what was shown. Never
 *  changes `saved`, so the result still has to be saved. */
export function resolveConflict<T extends ConflictTab>(tab: T, keep: string | null, snapshot: { contents: string; theirs: string[] }): T | null {
  const ids = (tab.theirs ?? []).map(item => item.id)
  if (tab.contents !== snapshot.contents || ids.length !== snapshot.theirs.length || ids.some((item, index) => item !== snapshot.theirs[index])) return null
  if (keep === null) return { ...tab, theirs: undefined }
  const chosen = tab.theirs?.find(item => item.id === keep)
  if (!chosen) return null
  return { ...tab, contents: chosen.text, theirs: undefined }
}

/** The texts a choice would throw away (to copy to local history first). */
export function discardedBy(tab: ConflictTab, keep: string | null): string[] {
  const all = [tab.contents, ...(tab.theirs ?? []).map(item => item.text)]
  const kept = keep === null ? tab.contents : tab.theirs?.find(item => item.id === keep)?.text
  return [...new Set(all.filter(text => text !== kept))]
}

function fileName(path: string) {
  return path.split('/').at(-1) || path
}
