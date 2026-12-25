// The New file window's rules: which type a name is, what each type can start with, and what the
// typed path means. Kept apart from the window (NewFileWindow.tsx) so they can be tested alone.
import { type Entry, fileName, fileTemplate, type FileStart } from './bridge'

export interface FileType { name: string; ending: string; starts?: { id: FileStart; label: string }[] }
const test = { id: 'test' as const, label: 'Test' }
export const fileTypes: FileType[] = [
  { name: 'Python', ending: '.py', starts: [{ id: 'empty', label: 'Empty file' }, { id: 'main', label: 'Main program' }, test] },
  { name: 'Java', ending: '.java', starts: [{ id: 'class', label: 'Class' }, { id: 'interface', label: 'Interface' }, { id: 'record', label: 'Record' }, { id: 'enum', label: 'Enum' }, test] },
  { name: 'JavaScript', ending: '.js' },
  { name: 'TypeScript', ending: '.ts' },
  { name: 'HTML', ending: '.html' },
  { name: 'Markdown', ending: '.md' },
  { name: 'Notebook', ending: '.ipynb' },
  { name: 'Other', ending: '' },
]
const other = fileTypes.at(-1)!

/** The type a path's ending means; "Other" for any other ending, or none. */
export function typeOf(path: string): FileType {
  const name = fileName(path).toLowerCase()
  return fileTypes.find(type => type.ending && name.endsWith(type.ending)) ?? other
}

/** The path with the type's ending in place of the one it has. "Other" takes a known ending off. */
export function withEnding(path: string, type: FileType) {
  const folder = path.slice(0, path.length - fileName(path).length)
  const name = fileName(path)
  const dot = name.lastIndexOf('.')
  const base = dot > 0 || (dot === 0 && typeOf(name) !== other) ? name.slice(0, dot) : name
  if (type === other) return typeOf(name) === other ? path : folder + base
  return folder + base + type.ending
}

/** The part of the path to type over: the name, without its folders and ending. */
export function nameRange(path: string): [number, number] {
  const start = path.lastIndexOf('/') + 1
  const dot = path.lastIndexOf('.')
  return [start, dot > start ? dot : path.length]
}

/** Only the name is selected at first, so typing "test.py" or "index.html" over it would leave the old ending
 *  behind it: an ending that was just typed takes its place. `before`: the text until this key. */
export function typedPath(typed: string, before: string): string {
  const { ending } = typeOf(before)
  if (!ending || !typed.toLowerCase().endsWith(ending)) return typed
  const rest = typed.slice(0, -ending.length)
  const own = typeOf(rest) !== other && fileName(rest).lastIndexOf('.') > 0
  return own && typeOf(before.slice(0, -ending.length)) === other ? rest : typed
}

/** What the name itself asks for: test_orbit.py starts as a test. */
export function startFor(path: string): FileStart | undefined {
  const type = typeOf(path), name = fileName(path)
  if (!type.starts) return undefined
  if (type.name === 'Python') return /^test_|_test\.py$/.test(name) ? 'test' : name === '__main__.py' ? 'main' : 'empty'
  return /Test\.java$/.test(name) ? 'test' : 'class'
}

export const newFileText = (path: string, start?: FileStart) => fileTemplate(path, start ?? startFor(path))

/** The typed text as a path inside the project. The project's own name at the front is only a label. */
export function projectPath(typed: string, project: string, windows = false): { path: string } | { problem: string } {
  let path = typed.trim().replaceAll('\\', '/')
  if (path === project || path.startsWith(project + '/')) path = path.slice(project.length + 1)
  const parts = path.split('/')
  const name = parts.at(-1)!
  if (!name || fileTypes.some(type => type.ending && type.ending === name.toLowerCase())) return { problem: 'Type a name for the file.' }
  if (name === '.' || name === '..' || parts.some(part => part === '.' || part === '..')) return { problem: 'The file has to be inside ' + project + '.' }
  if (parts.some(part => !part.trim())) return { problem: 'A folder’s name is missing between two slashes.' }
  const wrong = windows && parts.find(part => /[<>:"|?*]|[. ]$/.test(part) || /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\.|$)/i.test(part))
  if (wrong) return { problem: `Windows doesn’t allow the name ${wrong}.` }
  return { path }
}

// The file lists leave these folders out, so their absence says nothing.
const unlisted = new Set(['.git', '.venv', 'node_modules', 'target', '__pycache__', 'bin', '.gradle'])

export interface PathCheck { problem?: string; /** Folders that will be made too. */ folders: string[] }
/** Looks along the path, folder by folder, for what is already there. `caseless`: a and A are the same file. */
export async function checkPath(path: string, project: string, list: (folder: string) => Promise<Entry[]>, caseless: boolean): Promise<PathCheck> {
  const same = (a: string, b: string) => a === b || (caseless && a.toLowerCase() === b.toLowerCase())
  const parts = path.split('/')
  let folder = ''
  for (let index = 0; index < parts.length; index++) {
    const part = parts[index], last = index === parts.length - 1
    const entries = await list(folder)
    const found = entries.find(entry => entry.name === part) ?? entries.find(entry => same(entry.name, part))
    if (last) return found ? { problem: `There is already ${article(found.name)} ${found.name} in ${fileName(folder) || project}. Pick another name.`, folders: [] } : { folders: [] }
    if (!found) return { folders: unlisted.has(part) ? [] : parts.slice(index, -1) }
    if (!found.directory) return { problem: `${found.name} is a file, so nothing can go inside it.`, folders: [] }
    folder = found.path
  }
  return { folders: [] }
}
const article = (name: string) => /^[aeiou]/i.test(name) ? 'an' : 'a'

/** A free name for a copy in the same folder: "app copy.py", then "app copy 2.py". */
export function copyName(name: string, directory: boolean, taken: string[]) {
  const used = new Set(taken.map(item => item.toLowerCase()))
  if (!used.has(name.toLowerCase())) return name
  const dot = directory ? -1 : name.lastIndexOf('.')
  const [base, ending] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, '']
  for (let count = 1; ; count++) {
    const next = base + ' copy' + (count > 1 ? ' ' + count : '') + ending
    if (!used.has(next.toLowerCase())) return next
  }
}

/** The .gitignore line for one path, with the characters that mean something there escaped. */
export const ignoreLine = (path: string) => '/' + path.replace(/[\\*?[]/g, '\\$&').replace(/ +$/, spaces => '\\ '.repeat(spaces.length))

