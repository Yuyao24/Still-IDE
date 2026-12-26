// Checks scripts/publish-latest.mjs against a made-up release: wherever publishing stops, latest.json
// must name files that are all there, with the signature of exactly that file. Run: npm run test:publish
import { readFileSync } from 'node:fs'
import { newer, outdated, publish, publishedName } from './publish-latest.mjs'

const results = []
function check(name, ok, detail = '') { results.push(Boolean(ok)); console.log((ok ? 'PASS ' : 'FAIL ') + name + (ok ? '' : ' — ' + String(detail).slice(0, 400))) }

const BASE = 'https://example.test/latest'
const built = (version, signed = true) => {
  const names = [`Still_${version}_x64-setup.exe`, `Still_${version}_aarch64.dmg`, `Still_${version}_amd64.deb`, `Still_${version}_amd64.AppImage`]
  if (signed) names.push(`Still_${version}_x64-setup.exe.sig`, 'Still.app.tar.gz', 'Still.app.tar.gz.sig', `Still_${version}_amd64.AppImage.sig`)
  return Object.fromEntries([...names.map(name => publishedName(name, version)), 'uninstall.ps1', 'uninstall.sh'].map(name => {
    const text = name.endsWith('.sig') ? `signature of ${name.slice(0, -4)} ${version}\n` : `${name} ${version}`
    return [name, { path: name, text: () => text, size: text.length }]
  }))
}
/** A release in memory. `failAt`: the change (upload of one file, removal, ...) that fails. */
function made(files, failAt = Infinity) {
  let changes = 0
  const held = new Map()
  const change = () => { if (++changes === failAt) throw new Error('GitHub is down') }
  let source = files
  return {
    held, count: () => changes, use(next, at) { source = next; failAt = at; changes = 0 },
    assets: async () => [...held].map(([name, text]) => ({ name, size: text.length })),
    manifest: async () => held.has('latest.json') ? JSON.parse(held.get('latest.json')) : null,
    upload: async paths => { for (const path of paths) { change(); held.set(path, source[path].text()) } },
    writeManifest: async manifest => { change(); held.set('latest.json', JSON.stringify(manifest)) },
    remove: async name => { change(); held.delete(name) },
    describe: async () => { change() },
  }
}
/** What's wrong with what installed copies would be told, or ''. */
function broken(release) {
  if (!release.held.has('latest.json')) return 'no latest.json'
  const { version, platforms } = JSON.parse(release.held.get('latest.json'))
  if (Object.keys(platforms).length !== 3) return 'a system is missing'
  for (const { url, signature } of Object.values(platforms)) {
    const name = decodeURIComponent(url.slice(BASE.length + 1))
    if (!release.held.has(name)) return name + ' is gone'
    if (release.held.get(name) !== `${name} ${version}` || signature !== `signature of ${name} ${version}`) return name + ' has another version’s signature'
  }
  return ''
}
const quiet = () => {}
const run = (release, files, version, signed = true) => publish({ release, files, version, signed, base: BASE, log: quiet })
const failure = promise => promise.then(() => null, error => error.message)

const first = built('0.9.39')
{
  // Run #127 published its files as 0.9.127-test while latest.json said 0.9.127.
  const test = Object.fromEntries(Object.entries(built('0.9.47-test')).map(([name, file]) => {
    const path = name.replace('Still_0.9.47-test_aarch64.app', 'Still_0.9.47_aarch64.app')
    return [path, { ...file, path }]
  }))
  const release = made(first); await run(release, first, '0.9.39')
  const before = JSON.stringify([...release.held])
  release.use(test, Infinity)
  const said = await failure(run(release, test, '0.9.47'))
  check('files of a test build are never published', /isn't version/.test(said) && JSON.stringify([...release.held]) === before, said)
  const workflow = readFileSync(new URL('../.github/workflows/build.yml', import.meta.url), 'utf8')
  check('a build of main gets a version without -test', /VERSION: 0\.9\.\$\{\{ github\.run_number \}\}\$\{\{ github\.ref != 'refs\/heads\/main' && github\.ref_type != 'tag' && '-test' \|\| '' \}\}/.test(workflow))
}
{
  const release = made(first)
  check('the first build is published', await run(release, first, '0.9.39') && !broken(release), broken(release))
  const second = built('0.9.47')
  release.use(second, Infinity)
  await run(release, second, '0.9.47')
  check('the next one replaces it, and the one before stays', !broken(release) && release.held.has('Still_0.9.39_x64-setup.exe') && release.held.has('Still_0.9.39_aarch64.app.tar.gz'), broken(release) || [...release.held.keys()])
  const third = built('0.9.50')
  release.use(third, Infinity)
  await run(release, third, '0.9.50')
  check('two versions back is removed, nothing else', !broken(release) && ![...release.held.keys()].some(name => name.includes('0.9.39')) && release.held.has('Still_0.9.47_amd64.deb') && release.held.has('uninstall.ps1'), [...release.held.keys()])
  release.use(second, Infinity)
  check('an older build never replaces a newer one', await run(release, second, '0.9.47') === false && JSON.parse(release.held.get('latest.json')).version === '0.9.50')
}
{
  // Stopped at every single step, then repeated.
  const second = built('0.9.47')
  const whole = made(first); await run(whole, first, '0.9.39'); whole.use(second, Infinity); await run(whole, second, '0.9.47')
  const steps = whole.count(), problems = []
  for (let step = 1; step <= steps; step++) {
    const release = made(first); await run(release, first, '0.9.39')
    release.use(second, step)
    const said = await failure(run(release, second, '0.9.47'))
    if (!said) problems.push(`step ${step} didn't fail`)
    if (broken(release)) problems.push(`step ${step}: ${broken(release)}`)
    release.use(second, Infinity)
    await run(release, second, '0.9.47')
    if (broken(release) || JSON.parse(release.held.get('latest.json')).version !== '0.9.47') problems.push(`step ${step}, repeated: ${broken(release)}`)
  }
  check(`updates work wherever publishing stops (${steps} places), and repeating it finishes`, !problems.length, problems.join('; '))
}
for (const missing of ['Still_0.9.47_x64-setup.exe', 'Still_0.9.47_aarch64.app.tar.gz', 'Still_0.9.47_amd64.AppImage.sig', 'Still_0.9.47_amd64.deb']) {
  const release = made(first); await run(release, first, '0.9.39')
  const files = built('0.9.47'); delete files[missing]
  release.use(files, Infinity)
  const said = await failure(run(release, files, '0.9.47'))
  check(`without ${missing} nothing changes`, /Nothing was published/.test(said) && release.count() === 0, said)
}
{
  const release = made(first); await run(release, first, '0.9.39')
  const files = built('0.9.47'); files['Still_0.9.47_amd64.AppImage'].size += 1
  release.use(files, Infinity)
  const said = await failure(run(release, files, '0.9.47'))
  check('a file GitHub has only part of is noticed', /whole of/.test(said) && JSON.parse(release.held.get('latest.json')).version === '0.9.39', said)
}
{
  const release = made(first); await run(release, first, '0.9.39')
  for (const version of ['0.9.47', '0.9.50']) { const files = built(version, false); release.use(files, Infinity); await run(release, files, version, false) }
  check('builds without a signing key leave updates as they were', !broken(release) && JSON.parse(release.held.get('latest.json')).version === '0.9.39' && release.held.has('Still_0.9.50_amd64.deb'), broken(release))
}
{
  // What the release held when this script was new.
  const live = { platforms: { 'darwin-aarch64': { url: BASE + '/Still.app.tar.gz' } } }
  const assets = ['Still.app.tar.gz', 'Still.app.tar.gz.sig', 'Still_0.9.39_x64-setup.exe', 'Still_0.9.20_x64-setup.exe', 'latest.json', 'uninstall.sh', 'notes.txt']
  check('the Mac file without a version stays while latest.json names it', outdated(assets, '0.9.47', live).join() === 'Still_0.9.20_x64-setup.exe')
  check('and goes afterwards', outdated(assets, '0.9.47', null).join() === 'Still.app.tar.gz,Still.app.tar.gz.sig,Still_0.9.20_x64-setup.exe')
  check('versions compare as numbers', newer('0.9.100', '0.9.99') && !newer('0.9.9', '0.9.10') && !newer('0.9.9', '0.9.9'))
}

const failed = results.filter(ok => !ok).length
console.log(`${results.length - failed} of ${results.length} checks passed.`)
if (failed) process.exit(1)
