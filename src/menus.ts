// The right-click menus for files, folders, tabs and changes. An action that is left out doesn't apply
// there, and neither does its row; what is left falls into the same groups everywhere.
import { ClipboardPaste, Columns2, Copy, CopyPlus, FilePlus2, Files, FolderPlus, FolderSearch, GitCompareArrows, History, Minus, Pencil, Plus, RefreshCw, Rows2, Scissors, Search, SquareTerminal, Trash2, Undo2, X } from 'lucide-react'
import { mod } from './bridge'
import type { MenuEntry, MenuItem } from './ui'

type Row = MenuItem | false | null | undefined
/** Joins the groups that have rows with a line between them. */
export function grouped(...groups: Row[][]): MenuEntry[] {
  return groups.map(group => group.filter(row => Boolean(row)) as MenuItem[]).filter(group => group.length)
    .flatMap((group, index): MenuEntry[] => index ? ['separator', ...group] : group)
}

type Act = (() => void) | false | undefined
export interface FileActions {
  history?: Act; changes?: Act; copyPath?: Act; copyRelative?: Act; reveal?: Act
  open?: Act; openSide?: Act; openBelow?: Act
  newFile?: Act; newFolder?: Act; search?: Act; terminal?: Act; deleted?: Act
  cut?: Act; copy?: Act; paste?: Act; duplicate?: Act; rename?: Act; trash?: Act; refresh?: Act
}
const row = (action: Act, item: Omit<MenuItem, 'action'>): Row => action && { ...item, action }
const looks = (a: FileActions) => [
  row(a.history, { label: 'History of this file…', icon: History }),
  row(a.changes, { label: 'Changes since last commit', icon: GitCompareArrows }),
]
const paths = (a: FileActions) => [
  row(a.copyPath, { label: 'Copy path' }),
  row(a.copyRelative, { label: 'Copy relative path' }),
]
const reveal = (a: FileActions) => row(a.reveal, { label: 'Reveal in file manager', icon: FolderSearch })

/** A file or folder in the sidebar, or the project itself. */
export function fileMenu(a: FileActions, { canPaste, permanent, root }: { canPaste: boolean; permanent: boolean; root?: boolean }): MenuEntry[] {
  return grouped([
    row(a.open, { label: 'Open', icon: Files, shortcut: 'Enter' }),
    row(a.openSide, { label: 'Open to the side', icon: Columns2 }),
    row(a.openBelow, { label: 'Open below', icon: Rows2 }),
  ], looks(a), [
    row(a.newFile, { label: 'New file…', icon: FilePlus2 }),
    row(a.newFolder, { label: 'New folder…', icon: FolderPlus }),
  ], [
    row(a.search, { label: 'Search in this folder…', icon: Search }),
    row(a.terminal, { label: 'Open in terminal', icon: SquareTerminal }),
    row(a.deleted, { label: 'Deleted files…', icon: History }),
  ], [
    row(a.cut, { label: 'Cut', icon: Scissors, shortcut: mod + '+X' }),
    row(a.copy, { label: 'Copy', icon: Copy, shortcut: mod + '+C' }),
    row(a.paste, { label: 'Paste', icon: ClipboardPaste, shortcut: root ? undefined : mod + '+V', disabled: !canPaste }),
    row(a.duplicate, { label: 'Duplicate', icon: CopyPlus }),
  ], [
    row(a.rename, { label: 'Rename…', icon: Pencil, shortcut: 'F2' }),
    row(a.trash, { label: permanent ? 'Delete' : 'Move to trash', icon: Trash2, shortcut: 'Del', danger: true }),
  ], [...paths(a), reveal(a), row(a.refresh, { label: 'Refresh', icon: RefreshCw })])
}

export function tabMenu(a: FileActions & { close: () => void; closeOthers: () => void; closeSaved: () => void; show?: Act }, selected: boolean): MenuEntry[] {
  return grouped([
    { label: 'Close', icon: X, shortcut: selected ? mod + '+W' : undefined, action: a.close },
    { label: 'Close others', action: a.closeOthers },
    { label: 'Close saved tabs', action: a.closeSaved },
  ], [
    row(a.openSide, { label: 'Open to the side', icon: Columns2, shortcut: selected ? mod + '+\\' : undefined }),
    row(a.openBelow, { label: 'Open below', icon: Rows2 }),
  ], looks(a), [
    row(a.duplicate, { label: 'Duplicate', icon: CopyPlus }),
    row(a.rename, { label: 'Rename…', icon: Pencil, shortcut: 'F2' }),
  ], [...paths(a), row(a.show, { label: 'Show in the sidebar', icon: Files }), reveal(a)])
}

/** A changed file in source control. */
export function changeMenu(a: FileActions & { stage: () => void; ignore?: Act; discard?: Act }, { staged, untracked, busy }: { staged: boolean; untracked: boolean; busy: boolean }): MenuEntry[] {
  return grouped([
    row(a.changes, { label: 'Open changes', icon: GitCompareArrows, shortcut: 'Enter' }),
    row(a.open, { label: 'Open file', icon: Files }),
    row(a.history, { label: 'History of this file…', icon: History }),
  ], [
    { label: staged ? 'Unstage' : 'Stage', icon: staged ? Minus : Plus, disabled: busy, action: a.stage },
    row(a.ignore, { label: 'Add to .gitignore', disabled: busy }),
    row(a.discard, untracked ? { label: 'Move to trash…', icon: Trash2, danger: true, disabled: busy } : { label: 'Discard changes…', icon: Undo2, danger: true, disabled: busy }),
  ], [...paths(a), reveal(a)])
}
