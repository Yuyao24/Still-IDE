// Checks that the interface's display hint (src/sensitive.ts) agrees with the shared test cases that the
// Rust authority (src-tauri/src/sensitive.rs) is tested against, so the two can't drift apart.
// Both read the same pattern file, src/sensitive.json. Run: npm run test:sensitive
import { build } from 'esbuild'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('..', import.meta.url))
const bundled = await build({ entryPoints: [root + 'src/sensitive.ts'], bundle: true, write: false, format: 'esm', platform: 'node', logLevel: 'silent' })
const { sensitiveHint } = await import('data:text/javascript;base64,' + Buffer.from(bundled.outputFiles[0].text).toString('base64'))
const cases = JSON.parse(readFileSync(root + 'src-tauri/src/sensitive_cases.json', 'utf8'))

const wrong = [
  ...cases.sensitive.filter(path => !sensitiveHint(path)).map(path => 'should be sensitive: ' + JSON.stringify(path)),
  ...cases.notSensitive.filter(path => sensitiveHint(path)).map(path => 'should not be sensitive: ' + JSON.stringify(path)),
]
for (const line of wrong) console.error('FAIL ' + line)
console.log(`${cases.sensitive.length + cases.notSensitive.length - wrong.length} / ${cases.sensitive.length + cases.notSensitive.length} shared cases agree`)
process.exit(wrong.length ? 1 : 0)
