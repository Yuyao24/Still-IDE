// Publishes the installers of all three systems to the "Latest build" release, and points latest.json,
// the file installed copies of Still check for updates, at them. The order is what keeps updates
// working when something fails half-way:
//   1. nothing starts until every system's files are here (the workflow runs this after all builds);
//   2. the new files go up beside the old ones, under names that hold the version;
//   3. latest.json changes only once GitHub lists every new file whole;
//   4. only then do old files go. The version before stays, for updates already under way and to go
//      back to by hand.
// Run by .github/workflows/build.yml: node scripts/publish-latest.mjs FOLDER VERSION
// Checked by: npm run test:publish
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { basename, join } from 'node:path'
import { pathToFileURL } from 'node:url'

/** The updater's name for each system, and how its update file ends. */
const PLATFORMS = { 'windows-x86_64': '-setup.exe', 'darwin-aarch64': '.app.tar.gz', 'linux-x86_64': '.AppImage' }
/** What people download, besides those. */
const INSTALLERS = ['.dmg', '.deb']
const BUILD_FILE = /^Still.*\.(exe|dmg|deb|AppImage|app\.tar\.gz)(\.sig)?$/

export const versionOf = name => /_(\d+\.\d+\.\d+)[_.-]/.exec(name)?.[1] ?? null
export function newer(a, b) {
  const [x, y] = [a, b].map(version => version.split('.').map(Number))
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return x[i] > y[i]
  return false
}

/** Tauri calls the Mac's update file Still.app.tar.gz in every version. Its signature covers the contents, not the name. */
export const publishedName = (name, version) => name.replace(/^Still\.app\.tar\.gz/, `Still_${version}_aarch64.app.tar.gz`)

/** Checks that every system's files are there. Returns the update file of each, or null for a build without signatures. */
export function updateFiles(names, version, signed) {
  const only = ending => {
    const found = names.filter(name => name.endsWith(ending))
    if (found.length !== 1) throw new Error(`Expected one ${ending} file, found ${found.length}. Nothing was published.`)
    // A test build (0.9.127-test) counts as older than 0.9.127, so Still would offer it as an update for ever.
    if (versionOf(found[0]) !== version || found[0].includes(`_${version}-`)) throw new Error(`${found[0]} isn't version ${version}. Nothing was published.`)
    return found[0]
  }
  INSTALLERS.forEach(only)
  // Without a signing key there is no .app.tar.gz, and nothing for the updater.
  if (!signed) { only('-setup.exe'); only('.AppImage'); return null }
  return Object.fromEntries(Object.entries(PLATFORMS).map(([platform, ending]) => {
    const file = only(ending)
    if (!names.includes(file + '.sig')) throw new Error(`${file} has no signature. Nothing was published.`)
    return [platform, file]
  }))
}

/** The files to take down: Still's own builds, except the new ones, the version before, `was` (the one published until now), and whatever latest.json names. */
export function outdated(assets, version, manifest, was = null) {
  const linked = Object.values(manifest?.platforms ?? {}).map(({ url }) => decodeURIComponent(url.split('/').at(-1)))
  const before = assets.map(versionOf).filter(found => found && newer(version, found)).reduce((best, found) => !best || newer(found, best) ? found : best, null)
  return assets.filter(name => BUILD_FILE.test(name) && ![version, before, was].includes(versionOf(name) ?? '') && !linked.includes(name.replace(/\.sig$/, '')))
}

/**
 * `release` is the "Latest build" release: assets() lists { name, size }, manifest() reads latest.json
 * (null when there is none), upload(paths), writeManifest(object), remove(name), describe(text).
 * `files` maps each published name to { path, size, text() }.
 */
export async function publish({ release, files, version, signed, base, log = console.log }) {
  const names = Object.keys(files)
  const updates = updateFiles(names, version, signed)
  const live = await release.manifest()
  if (live && newer(live.version, version)) {
    log(`::warning::${live.version} is already published, so ${version} wasn't. Run a new build instead of repeating an old one.`)
    return false
  }
  let current = live
  // Repeated after latest.json already named this version: those files are in use, so they stay as they are.
  if (live?.version !== version) {
    await release.upload(names.map(name => files[name].path))
    const listed = new Map((await release.assets()).map(asset => [asset.name, asset.size]))
    for (const name of names) if (listed.get(name) !== files[name].size) throw new Error(`GitHub doesn't have the whole of ${name}. latest.json still names the version before.`)
    if (updates) {
      current = {
        version, notes: 'Built from the newest commit on main.', pub_date: new Date().toISOString(),
        platforms: Object.fromEntries(Object.entries(updates).map(([platform, file]) => [platform, { signature: files[file + '.sig'].text().trim(), url: base + '/' + encodeURIComponent(file) }])),
      }
      await release.writeManifest(current)
      const written = await release.manifest()
      if (JSON.stringify(written) !== JSON.stringify(current)) throw new Error('latest.json on GitHub isn’t the one just written. No old file was removed.')
    }
  }
  const old = outdated((await release.assets()).map(asset => asset.name), version, current, live?.version)
  for (const name of old) await release.remove(name)
  await release.describe(`Still ${version}, built automatically from the newest commit on main. Download the file for your system with ${version} in its name: Windows ..._x64-setup.exe, macOS .dmg, Linux .deb or .AppImage. The files of the version before stay for updates already under way.`)
  log(`Published ${version}. Removed: ${old.join(', ') || 'nothing'}.`)
  return true
}

/** The release on GitHub, through the gh command. */
function github(repository) {
  const gh = (...args) => execFileSync('gh', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 64 * 1024 * 1024 })
  const again = async work => {
    for (let attempt = 1; ; attempt++) {
      try { return work() } catch (error) {
        console.log(`Attempt ${attempt} failed: ${String(error.stderr || error.message).trim()}`)
        if (attempt === 4) throw error
        await new Promise(resolve => setTimeout(resolve, attempt * 5000))
      }
    }
  }
  const find = () => JSON.parse(gh('api', `repos/${repository}/releases/tags/latest`))
  const assets = () => again(() => JSON.parse(gh('api', `repos/${repository}/releases/${find().id}/assets?per_page=100`)).filter(asset => asset.state === 'uploaded'))
  const temporary = mkdtempSync(join(tmpdir(), 'still-publish-'))
  return {
    async prepare(version) {
      await again(() => {
        try { find() } catch (error) {
          if (!/HTTP 404/.test(String(error.stderr))) throw error
          gh('release', 'create', 'latest', '--repo', repository, '--prerelease', '--title', 'Latest build', '--notes', `Still ${version}`)
        }
      })
    },
    assets,
    async manifest() {
      const asset = (await assets()).find(({ name }) => name === 'latest.json')
      // By id, not by address: an address can still answer with the file before it.
      return asset ? again(() => JSON.parse(gh('api', '-H', 'Accept: application/octet-stream', `repos/${repository}/releases/assets/${asset.id}`))) : null
    },
    upload: paths => again(() => gh('release', 'upload', 'latest', ...paths, '--repo', repository, '--clobber')),
    async writeManifest(manifest) {
      const file = join(temporary, 'latest.json')
      writeFileSync(file, JSON.stringify(manifest, null, 2))
      await again(() => gh('release', 'upload', 'latest', file, '--repo', repository, '--clobber'))
    },
    remove: name => again(() => gh('release', 'delete-asset', 'latest', name, '--repo', repository, '-y')),
    describe: text => again(() => gh('release', 'edit', 'latest', '--repo', repository, '--notes', text)),
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [folder, version] = process.argv.slice(2)
  const repository = process.env.GITHUB_REPOSITORY
  const renamed = mkdtempSync(join(tmpdir(), 'still-files-'))
  const files = {}
  for (const entry of readdirSync(folder, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue
    const source = join(entry.parentPath, entry.name)
    const name = publishedName(basename(entry.name), version)
    if (files[name]) throw new Error(`Two files are called ${name}.`)
    const path = join(renamed, name)
    copyFileSync(source, path)
    files[name] = { path, size: statSync(path).size, text: () => readFileSync(path, 'utf8') }
  }
  const release = github(repository)
  // Before anything goes up: a missing file or signature stops here.
  const signed = process.env.SIGNED === 'true'
  updateFiles(Object.keys(files), version, signed)
  await release.prepare(version)
  const done = await publish({ release, files, version, signed, base: `https://github.com/${repository}/releases/download/latest` })
  if (process.env.GITHUB_OUTPUT) writeFileSync(process.env.GITHUB_OUTPUT, `published=${done}\n`, { flag: 'a' })
}
