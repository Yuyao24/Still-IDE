// What Settings says when looking for an update fails: the reason it failed, in plain words.

/** `online`: whether the computer has a connection at all, as far as the system knows. */
export function updateProblem(error: unknown, online = navigator.onLine): string {
  const text = (error instanceof Error ? error.message : String(error)).trim()
  if (!online) return 'You’re offline. Connect to the internet and check again.'
  // The updater's own wording (tauri-plugin-updater, reqwest).
  if (/error sending request|timed? ?out|dns|connect(ion)? /i.test(text)) return 'Couldn’t reach GitHub. Check your connection, or try again in a few minutes.'
  if (/valid release JSON/i.test(text)) return 'GitHub has no update information right now. A new build may be on its way: try again in a few minutes.'
  if (/platforms? .*(not|were) found/i.test(text)) return 'The newest build has no version for this computer yet.'
  return text ? 'Couldn’t check for updates: ' + text : 'Couldn’t check for updates.'
}
