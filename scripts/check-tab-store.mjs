// Static checks for the open-tabs store in src/Ide.tsx. The tabs live in one place (`tabsRef`), React
// state is only a copy for rendering, and every change goes through `commitTabs`; anything else could
// let a render that hasn't caught up roll the tabs back, or let a write skip the conflict rules.
// Run: npm run test:tab-store
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('..', import.meta.url))
const source = readFileSync(root + 'src/Ide.tsx', 'utf8')
const lines = source.split('\n')

const results = []
function check(name, ok, detail = '') { results.push(Boolean(ok)); console.log((ok ? 'PASS ' : 'FAIL ') + name + (ok ? '' : ' — ' + String(detail).slice(0, 400))) }
const where = pattern => lines.flatMap((line, index) => pattern.test(line) ? [(index + 1) + ': ' + line.trim().slice(0, 120)] : [])

// The body of commitTabs: from its declaration to the first line that closes it.
const start = lines.findIndex(line => /const commitTabs = useCallback\(/.test(line))
const end = start < 0 ? -1 : lines.findIndex((line, index) => index > start && /^\s*\}, \[\]\)/.test(line))
check('commitTabs is declared once', start >= 0 && end > start && lines.filter(line => /const commitTabs\b/.test(line)).length === 1)

const inside = index => index > start && index < end
const setTabsCalls = lines.flatMap((line, index) => /(?<![.\w])setTabs\(/.test(line) ? [index] : [])
check('setTabs( is only called inside commitTabs', setTabsCalls.length === 1 && setTabsCalls.every(inside), setTabsCalls.map(index => (index + 1) + ': ' + lines[index].trim()).join(' | '))

const refWrites = lines.flatMap((line, index) => /tabsRef\.current\s*=[^=]/.test(line) ? [index] : [])
check('tabsRef.current is only assigned inside commitTabs', refWrites.length === 1 && refWrites.every(inside), refWrites.map(index => (index + 1) + ': ' + lines[index].trim()).join(' | '))

check('no latest.current.tabs (the render-time copy is gone)', where(/latest\.current\.tabs/).length === 0, where(/latest\.current\.tabs/).join(' | '))
check('the render-time latest ref does not carry tabs', !/latest\.current = \{[^}]*\btabs\b/.test(source), where(/latest\.current = \{/).join(' | '))

// Conflict rules (conflicts.ts): every way a tab is saved, closed or replaced goes through the guards.
const body = name => {
  const from = lines.findIndex(line => new RegExp('^\\s*(async )?function ' + name + '\\(').test(line))
  if (from < 0) return ''
  const indent = lines[from].match(/^\s*/)[0]
  const to = lines.findIndex((line, index) => index > from && line === indent + '}')
  return lines.slice(from, to + 1).join('\n')
}
const store = body('store')
check('store collects pending pane text before saving', store.indexOf('flushPendingFor(') >= 0 && store.indexOf('flushPendingFor(') < store.indexOf('fs.save('))
check('store refuses a tab with versions waiting', /throw new ConflictError/.test(store) && store.indexOf('ConflictError') < store.indexOf('fs.save('))
check('store marks saved by compare-and-set', /markSavedIf\(item, base,/.test(store))
check('storeAll is gone (Save all, auto save and stop-on-failure are separate)', where(/\bstoreAll\b/).length === 0, where(/\bstoreAll\b/).join(' | '))
const closeCalls = lines.flatMap((line, index) => /(?<![.\w])closeTabs\(/.test(line) && !/function closeTabs\(/.test(line) ? [index + 1] : [])
// Besides those: a tab with nothing unsaved whose file Still's own Git action removed (lookAt), text just
// saved under another name (saveAs), and comparisons, which hold no text of their own (followFiles).
const allowed = ['closeTabsSafely', 'deleteEntry', 'discard', 'lookAt', 'saveAs', 'followFiles'].map(name => {
  const from = lines.findIndex(line => new RegExp('function ' + name + '\\(').test(line))
  const indent = lines[from].match(/^\s*/)[0]
  return [from + 1, lines.findIndex((line, index) => index > from && line === indent + '}') + 1]
})
check('tabs close only through closeTabsSafely (or after a delete that asked first)', closeCalls.every(line => allowed.some(([from, to]) => line > from && line < to)), closeCalls.join(', '))
check('lookAt closes only a tab with nothing unsaved', /if \(now && !dirty\(now\)\) \{ closeTabs\(\[now\]\)/.test(body('lookAt')))
check('saveAs closes only a deleted file’s tab, and never one with versions waiting', /if \(now\?\.gone\) \{ if \(!holdsVersions\(now\)\) closeTabs\(\[now\]\) \}/.test(body('saveAs')))
check('followFiles closes only comparisons', /tabs\.filter\(item => item\.compare\)/.test(body('followFiles')))
for (const name of ['closePane', 'setDocView', 'finishMove', 'deleteEntry', 'unsavedWarning', 'takeExternal']) {
  check(name + ' collects pending pane text first', /flushPendingFor\(/.test(body(name)))
}
check('the window close collects pending pane text first', /onCloseRequested\(async event => \{\s*if \(windowCloseApproved\.current\) return\s*const flush = flushPendingFor\(null\)/.test(source))

// Every edit names the text it was made on, so an edit against older text can't overwrite newer text.
const editedCalls = []
for (const match of source.matchAll(/(?<![\w.])edited\(/g)) {
  if (/function edited\($/.test(source.slice(Math.max(0, match.index - 9), match.index + 7))) continue
  let depth = 0, commas = 0, at = match.index + 'edited('.length
  for (; at < source.length; at++) {
    const char = source[at]
    if ('([{'.includes(char)) depth++
    else if (')]}'.includes(char)) { if (depth === 0) break; depth-- }
    else if (char === ',' && depth === 0) commas++
  }
  editedCalls.push({ line: source.slice(0, match.index).split('\n').length, args: commas + 1 })
}
check('every edited( call passes a base', editedCalls.length >= 5 && editedCalls.every(call => call.args === 3), JSON.stringify(editedCalls))
check('edited requires a base', /function edited\(tab: Tab, contents: string, base: string\)/.test(source))

const notebook = readFileSync(root + 'src/Notebook.tsx', 'utf8')
check('Notebook sends every edit with the text it was made on', /const base = sent\.current\s*\n\s*sent\.current = out\s*\n\s*onChangeRef\.current\(out, base\)/.test(notebook))
check('Notebook unmount hands over waiting edits, then stops answering, then unregisters', /return \(\) => \{ flushRef\.current\(\); mounted\.current = false; unregister\(\) \}/.test(notebook))
check('Notebook cells ignore their own sync and keep it out of undo', /if \(!syncing\.current\) latest\.current\.onChange/.test(notebook) && /Transaction\.addToHistory\.of\(false\)/.test(notebook))
const editor = readFileSync(root + 'src/Editor.tsx', 'utf8')
check('Editor reads the base before replacing it', /const base = emitted\.current \?\? callbacks\.current\.text\s*\n\s*emitted\.current = text\s*\n\s*callbacks\.current\.onEdit\(text, base\)/.test(editor))

const failed = results.filter(ok => !ok).length
console.log(`\n${results.length - failed} of ${results.length} checks passed.`)
process.exit(failed ? 1 : 0)
