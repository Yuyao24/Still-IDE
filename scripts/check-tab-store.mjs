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

const failed = results.filter(ok => !ok).length
console.log(`\n${results.length - failed} of ${results.length} checks passed.`)
process.exit(failed ? 1 : 0)
