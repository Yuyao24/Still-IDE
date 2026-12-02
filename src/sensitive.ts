// Display hints for files that may hold secrets (.env, private keys, credential files).
//
// NOT A SECURITY CHECK. The decision is made in Rust by `path_check` (src-tauri/src/sensitive.rs), on
// the path the file system will really open, after the project-boundary checks; for remote projects
// the server's resolved path is used. Use this only for labels and notes, and treat a failed or
// missing `path_check` answer as sensitive. It reads the same pattern file as Rust, and
// scripts/check-sensitive.mjs checks that both give the same answers.
import patterns from './sensitive.json'

interface Prefix { prefix: string; except?: string[]; exceptSuffix?: string }

/** The ways Windows would open a name: any case, trailing dots and spaces dropped, a ":stream" ignored. */
function variants(segment: string): string[] {
  const lower = segment.toLowerCase()
  const out = [lower]
  const stream = lower.split(':')[0] ?? ''
  for (const candidate of [lower.replace(/[. ]+$/, ''), stream.replace(/[. ]+$/, '')]) {
    if (candidate && !out.includes(candidate)) out.push(candidate)
  }
  return out
}

function nameMatches(name: string): boolean {
  return patterns.names.includes(name)
    || (patterns.prefixes as Prefix[]).some(rule => name.startsWith(rule.prefix) && !(rule.except ?? []).includes(name) && !(rule.exceptSuffix && name.endsWith(rule.exceptSuffix)))
    || patterns.extensions.some(extension => name.endsWith(extension))
}

/** Whether a project-relative path looks like it may hold secrets (display only; see above). */
export function sensitiveHint(path: string): boolean {
  const segments = path.split(/[\\/]/).filter(Boolean)
  const last = segments.at(-1)
  if (!last) return false
  return segments.some(segment => variants(segment).some(name => patterns.folders.includes(name)))
    || variants(last).some(nameMatches)
}
