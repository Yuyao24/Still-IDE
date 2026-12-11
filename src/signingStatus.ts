// What Settings says about commit signing, worked out from what Rust reports (see `Signing` in
// src-tauri/src/git.rs). Kept free of UI code so every combination can be checked
// (scripts/check-signing.mjs).
//
// Three separate facts, never inferred from one another:
// - the key exists on this computer (Still made it, or git already had one);
// - this attempt to add it to GitHub (`github`), which on its own proves nothing about the account;
// - GitHub's own list of the account's signing keys (`verified`), the only thing that makes it "ready".

export type Signing = {
  enabled: boolean
  /** The public key only ("ssh-ed25519 AAAA… comment"); Rust never sends the private key. */
  publicKey: string
  /** This attempt to add the key: '', added, already-in-use, auth-failed, no-permission, no-token, network, failed: … */
  github: string
  /** GitHub's list: '', registered, missing, unknown-account, rate-limited, no-account, network, failed: … */
  verified: string
  /** Still's key file: 'protected', 'needed: <reason>' or '' (Step 8). */
  protection: string
}

export type Tone = 'ok' | 'info' | 'warn' | 'error'
export type Note = { tone: Tone; text: string }
export type StepState = 'done' | 'failed' | 'not-yet' | 'unknown'
export type Step = { label: string; state: StepState }

export type SigningView = {
  /** True only when GitHub's list includes this key. */
  ready: boolean
  headline: Note
  steps: Step[]
  notes: Note[]
  /** Show the public key with Copy and "Open GitHub" so the person can add it themselves. */
  offerAdd: boolean
  /** Show "Try again" (adds the same key again; never makes a new one). */
  offerRetry: boolean
  /** Show a link to the account's key list on GitHub (to see where a key "already in use" is). */
  offerKeyList: boolean
}

/** Upload outcomes that mean "not added by this attempt" (the key may still be there). */
const notAdded = (github: string) => ['auth-failed', 'no-permission', 'no-token', 'network'].includes(github) || github.startsWith('failed')

const detail = (code: string) => code.startsWith('failed: ') ? code.slice('failed: '.length) : code

function registrationNote(github: string, confirmed: boolean): Note | null {
  // An earlier attempt that failed no longer matters once GitHub lists the key.
  if (confirmed && notAdded(github)) return { tone: 'info', text: 'Still couldn’t add the key itself earlier, but it is on your account now.' }
  switch (github) {
    case '': return null
    case 'added': return { tone: 'ok', text: 'GitHub accepted the signing key.' }
    case 'already-in-use': return { tone: 'info', text: 'GitHub says this key is already in use. That usually means it is already on your account, so there is no need to add it again.' }
    case 'no-permission': return { tone: 'error', text: 'GitHub didn’t let Still add the key: the saved GitHub sign-in isn’t allowed to add signing keys. A fine-grained personal access token needs the account permission “SSH signing keys: Read and write”. The simplest fix: under GitHub account above, choose “Sign in through the browser” (it asks for that permission), then choose Try again here. Or add the key yourself below.' }
    case 'auth-failed': return { tone: 'error', text: 'GitHub didn’t accept Still’s saved sign-in. It may have expired or been revoked. Sign in again under GitHub account above, then choose Try again.' }
    case 'no-token': return { tone: 'info', text: 'Still isn’t signed in to GitHub, so it didn’t add the key. Sign in under GitHub account above (if a browser sign-in was cancelled or refused, just start it again), then choose Try again. Or add the key yourself below.' }
    case 'network': return { tone: 'error', text: 'Couldn’t reach GitHub to add the key. Check your internet connection, then choose Try again.' }
    default: return { tone: 'error', text: 'GitHub didn’t add the key (' + detail(github) + '). Choose Try again, or add the key yourself below.' }
  }
}

function verificationNote(signing: Signing, login: string | null): Note | null {
  const who = login ? 'the GitHub account ' + login : 'your GitHub account'
  const { github, verified } = signing
  switch (verified) {
    case '': return github ? null : { tone: 'info', text: 'Not checked on GitHub yet. Choose Check again to see whether this key is on your account.' }
    case 'registered': return { tone: 'ok', text: 'Confirmed: GitHub lists this key as a signing key on ' + who + '.' }
    case 'missing':
      if (github === 'already-in-use') return { tone: 'warn', text: 'But GitHub doesn’t list it as a signing key on ' + who + '. It may be saved as an authentication key, or on a different GitHub account. Open your keys on GitHub to see where it is; if it is only an authentication key, add it again with key type “Signing Key”. Still won’t make a new key.' }
      if (github === 'added') return { tone: 'warn', text: 'GitHub accepted the key but doesn’t list it yet. Wait a moment, then choose Check again.' }
      return { tone: 'warn', text: 'GitHub doesn’t list this key as a signing key on ' + who + ' yet.' }
    case 'no-account': return { tone: 'info', text: 'Still can’t check GitHub because it doesn’t know your GitHub user name. Sign in under GitHub account above, or look at your keys on GitHub yourself.' }
    case 'unknown-account': return { tone: 'warn', text: 'GitHub doesn’t know the account ' + (login ?? 'Still has on record') + '. Sign in again under GitHub account above.' }
    case 'rate-limited': return { tone: 'info', text: (github === 'added' ? 'GitHub accepted the key, but Still couldn’t confirm it yet: ' : 'Still couldn’t check GitHub: ') + 'GitHub is limiting how often it can be asked. Choose Check again in a few minutes.' }
    case 'network': return { tone: 'info', text: (github === 'added' ? 'GitHub accepted the key, but Still couldn’t confirm it: ' : 'Still couldn’t check GitHub: ') + 'GitHub couldn’t be reached. Choose Check again when you’re online.' }
    default: return { tone: 'info', text: (github === 'added' ? 'GitHub accepted the key, but Still couldn’t confirm it (' : 'Still couldn’t check GitHub (') + detail(verified) + '). Choose Check again.' }
  }
}

/** What to show for signing, or null when signing is off (only the switch is shown then). */
export function describeSigning(signing: Signing | null, login: string | null): SigningView | null {
  if (!signing?.enabled) return null
  const { github, verified } = signing
  // A public key line (Rust sends nothing else in this field).
  const hasKey = /^(ssh-|ecdsa-sha2-|sk-ssh-|sk-ecdsa-)\S+ AAAA\S+/.test(signing.publicKey)
  const confirmed = verified === 'registered'
  const ready = hasKey && confirmed
  const steps: Step[] = [
    { label: 'Signing key on this computer', state: hasKey ? 'done' : 'failed' },
    { label: 'Added to GitHub', state: confirmed || github === 'added' ? 'done' : notAdded(github) ? 'failed' : github === 'already-in-use' ? 'unknown' : 'not-yet' },
    { label: 'Confirmed on GitHub', state: confirmed ? 'done' : verified === 'missing' ? 'failed' : verified ? 'unknown' : 'not-yet' },
  ]
  const headline: Note = ready
    ? { tone: 'ok', text: 'Signing is ready. New commits are signed, and GitHub shows them as Verified when the commit email belongs to your account.' }
    : hasKey
      ? { tone: 'warn', text: 'Signing setup isn’t finished. New commits are signed on this computer, but GitHub hasn’t confirmed the key, so it may show them as Unverified.' }
      : { tone: 'error', text: 'Signing setup isn’t finished: Still couldn’t read the public signing key.' }
  const notes = [registrationNote(github, confirmed), verificationNote(signing, login)].filter((note): note is Note => note !== null)
  // Never ask for the key to be added again when GitHub says it is already in use, or once it is confirmed.
  // When Still can't check (it doesn't know the account), adding by hand is offered "if it isn't
  // already there", with the key list one click away.
  const cantCheck = verified === 'no-account' && (github === '' || github === 'no-token')
  const offerAdd = hasKey && !confirmed && github !== 'already-in-use' && github !== 'added' && (notAdded(github) || verified === 'missing' || cantCheck)
  const offerRetry = hasKey && !confirmed && (notAdded(github) || (github === '' && verified === 'missing'))
  const offerKeyList = !confirmed && (github === 'already-in-use' || verified === 'unknown-account' || verified === 'no-account')
  return { ready, headline, steps, notes, offerAdd, offerRetry, offerKeyList }
}
