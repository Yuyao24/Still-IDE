// Checks what Settings says about commit signing (src/signingStatus.ts) for every outcome Rust can
// report (src-tauri/src/git.rs: upload_signing_key, signing_key_listed). The point: Still never says
// the key is on GitHub, or ready, unless GitHub's own list confirms it; never asks for a key GitHub
// says is "already in use" to be added again; never suggests making a new key; and never puts key
// material in a message. Run: npm run test:signing
import { build } from 'esbuild'
import { fileURLToPath } from 'node:url'

const root = fileURLToPath(new URL('..', import.meta.url))
const bundled = await build({ entryPoints: [root + 'src/signingStatus.ts'], bundle: true, write: false, format: 'esm', platform: 'node', logLevel: 'silent' })
const { describeSigning } = await import('data:text/javascript;base64,' + Buffer.from(bundled.outputFiles[0].text).toString('base64'))

const results = []
function check(name, ok, detail = '') { results.push(Boolean(ok)); console.log((ok ? 'PASS ' : 'FAIL ') + name + (ok ? '' : ' — ' + String(detail).slice(0, 400))) }

const KEY = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIStillTestKeyMaterial Still commit signing'
const state = (github, verified, extra = {}) => ({ enabled: true, publicKey: KEY, github, verified, protection: 'protected', ...extra })
const text = view => [view.headline.text, ...view.notes.map(note => note.text), ...view.steps.map(step => step.label)].join(' | ')
const step = (view, label) => view.steps.find(item => item.label === label)?.state

// ---- The scenarios asked for ----------------------------------------------------------------------

{
  const view = describeSigning(state('added', 'registered'), 'octo')
  check('successful registration: accepted, confirmed, ready', view.ready && /accepted the signing key/.test(text(view)) && /Confirmed: GitHub lists this key as a signing key on the GitHub account octo/.test(text(view)) && step(view, 'Added to GitHub') === 'done' && step(view, 'Confirmed on GitHub') === 'done' && !view.offerAdd && !view.offerRetry, text(view))
}
{
  const view = describeSigning(state('already-in-use', 'registered'), 'octo')
  check('already registered: explained, confirmed, ready, not asked to add again', view.ready && /already in use/.test(text(view)) && /no need to add it again/.test(text(view)) && !view.offerAdd && !view.offerRetry, text(view))
  const missing = describeSigning(state('already-in-use', 'missing'), 'octo')
  check('"already in use" but not on this account as a signing key: not ready, no "add it again", key list offered, no new key', !missing.ready && !missing.offerAdd && missing.offerKeyList && /authentication key, or on a different GitHub account/.test(text(missing)) && /Still won’t make a new key/.test(text(missing)), text(missing))
}
{
  const view = describeSigning(state('no-permission', 'missing'), 'octo')
  check('token lacks permission: names the exact permission and the browser sign-in, offers Try again and adding by hand', !view.ready && /SSH signing keys: Read and write/.test(text(view)) && /Sign in through the browser/.test(text(view)) && view.offerRetry && view.offerAdd && step(view, 'Added to GitHub') === 'failed', text(view))
}
{
  const failed = describeSigning(state('auth-failed', 'no-account'), null)
  check('sign-in rejected: says to sign in again, not ready, Try again offered', !failed.ready && /didn’t accept Still’s saved sign-in/.test(text(failed)) && /Sign in again/.test(text(failed)) && failed.offerRetry, text(failed))
  const cancelled = describeSigning(state('no-token', 'missing'), 'octo')
  check('browser sign-in cancelled or not signed in: explained, not ready, can start again', !cancelled.ready && /isn’t signed in to GitHub/.test(text(cancelled)) && /cancelled or refused, just start it again/.test(text(cancelled)) && cancelled.offerRetry && cancelled.offerAdd, text(cancelled))
}
{
  const view = describeSigning(state('network', 'network'), 'octo')
  check('network failure: says GitHub couldn’t be reached, not ready, Try again offered, nothing claimed', !view.ready && /Couldn’t reach GitHub to add the key/.test(text(view)) && /couldn’t be reached/.test(text(view)) && view.offerRetry && step(view, 'Added to GitHub') === 'failed' && step(view, 'Confirmed on GitHub') === 'unknown', text(view))
}
{
  for (const verified of ['rate-limited', 'network', 'failed: GitHub answered 502', 'no-account']) {
    const view = describeSigning(state('added', verified), 'octo')
    check(`registration accepted but verification unavailable (${verified}): "accepted", not ready, no "add again"`, !view.ready && /accepted/.test(text(view)) && !view.offerAdd && !view.offerRetry && step(view, 'Added to GitHub') === 'done' && step(view, 'Confirmed on GitHub') === 'unknown' && !/Confirmed:/.test(text(view)), text(view))
  }
}
{
  // Settings opened later (no attempt in this session), then Check again finds it.
  const before = describeSigning(state('', ''), 'octo')
  const after = describeSigning(state('', 'registered'), 'octo')
  check('successful status refresh: unknown before, ready after', !before.ready && /Not checked on GitHub yet/.test(text(before)) && after.ready && /Confirmed/.test(text(after)) && !after.offerAdd, text(before) + ' || ' + text(after))
}
{
  // The sequence reported on Windows: the token couldn't add the key, the key was added by hand,
  // GitHub then said "already in use". Check again must now say it is confirmed and stop asking.
  const first = describeSigning(state('no-permission', 'missing'), 'octo')
  const refreshed = describeSigning(state('', 'registered'), 'octo')
  check('reported Windows sequence: asked to add first; after Check again, ready with no Copy/Open', first.offerAdd && !first.ready && refreshed.ready && !refreshed.offerAdd && !refreshed.offerRetry, text(first) + ' || ' + text(refreshed))
}
{
  check('signing off: nothing shown beyond the switch', describeSigning({ ...state('', ''), enabled: false }, 'octo') === null && describeSigning(null, 'octo') === null)
  const noKey = describeSigning(state('', '', { publicKey: '' }), 'octo')
  check('no readable public key: incomplete, no Copy or Try again', !noKey.ready && /couldn’t read the public signing key/.test(text(noKey)) && !noKey.offerAdd && !noKey.offerRetry, text(noKey))
}

{
  // An earlier failed attempt, then the key confirmed (added by hand): no stale error next to "ready".
  const view = describeSigning(state('no-permission', 'registered'), 'octo')
  check('confirmed after an earlier failed attempt: ready, earlier error replaced by a short note', view.ready && /couldn’t add the key itself earlier, but it is on your account now/.test(text(view)) && !/didn’t let Still add the key/.test(text(view)) && !view.offerAdd, text(view))
  // Not signed in and nothing tried yet: can't check, so adding by hand is still offered.
  const cant = describeSigning(state('', 'no-account'), null)
  check('can’t check (account unknown): adding by hand and the key list are offered, not ready', !cant.ready && cant.offerAdd && cant.offerKeyList && /doesn’t know your GitHub user name/.test(text(cant)), text(cant))
}

// ---- Invariants over every combination -------------------------------------------------------------

const uploads = ['', 'added', 'already-in-use', 'auth-failed', 'no-permission', 'no-token', 'network', 'failed: GitHub answered 500', 'failed: GitHub answered 422']
const checks = ['', 'registered', 'missing', 'unknown-account', 'rate-limited', 'no-account', 'network', 'failed: GitHub answered 403', "failed: GitHub's answer couldn't be read"]
const problems = []
for (const github of uploads) for (const verified of checks) for (const login of ['octo', null]) {
  const view = describeSigning(state(github, verified), login)
  const all = text(view)
  const where = `${github || '∅'} / ${verified || '∅'} / ${login ?? 'no login'}`
  if (view.ready !== (verified === 'registered')) problems.push(where + ': ready must mean exactly "GitHub lists it"')
  if (/Signing is ready/.test(view.headline.text) !== (verified === 'registered')) problems.push(where + ': "ready" headline')
  if (/Confirmed:/.test(all) && verified !== 'registered') problems.push(where + ': "Confirmed" without GitHub listing it')
  if (/accepted/i.test(all) && github !== 'added') problems.push(where + ': "accepted" without a 2xx from GitHub')
  if (github === 'already-in-use' && view.offerAdd) problems.push(where + ': asks to add a key GitHub says is in use')
  if (verified === 'registered' && (view.offerAdd || view.offerRetry)) problems.push(where + ': asks to add a confirmed key')
  if (/generate|make a new key|replace(ment)? key/i.test(all.replace('Still won’t make a new key', ''))) problems.push(where + ': suggests a new key')
  if (all.includes('AAAAC3NzaC1lZDI1NTE5') || /PRIVATE KEY/.test(all)) problems.push(where + ': key material in a message')
  if (view.headline.tone === 'ok' && verified !== 'registered') problems.push(where + ': success tone while not confirmed')
}
check(`invariants hold for all ${uploads.length * checks.length * 2} combinations of upload result, GitHub check and account`, problems.length === 0, problems.slice(0, 5).join('; '))

const passed = results.filter(Boolean).length
console.log(passed + ' / ' + results.length + ' signing-status checks passed')
if (passed !== results.length) process.exit(1)
