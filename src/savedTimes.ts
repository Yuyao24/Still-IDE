// When a version was saved or a file was deleted, in words, for Deleted files.

const clock = (time: number) => new Date(time).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })

/** "today", "yesterday", or a weekday ("Monday"); a date once a weekday could mean two days. */
function day(time: number, now: number) {
  const midnight = (value: number) => new Date(value).setHours(0, 0, 0, 0)
  const days = Math.round((midnight(now) - midnight(time)) / 86_400_000)
  if (days <= 0) return 'today'
  if (days === 1) return 'yesterday'
  return new Date(time).toLocaleDateString(undefined, days < 7 ? { weekday: 'long' } : { month: 'short', day: 'numeric' })
}

/** "2 hours ago", "yesterday", "on Monday". */
export function ago(time: number, now = Date.now()) {
  const minutes = Math.floor((now - time) / 60_000)
  const when = day(time, now)
  if (when === 'yesterday' && minutes >= 720) return when
  if (when !== 'today' && when !== 'yesterday') return 'on ' + when
  if (minutes < 1) return 'just now'
  const [count, unit] = minutes < 60 ? [minutes, 'minute'] : [Math.floor(minutes / 60), 'hour']
  return `${count} ${unit}${count === 1 ? '' : 's'} ago`
}

/** "18:02" for today, else "Yesterday, 20:15". */
export function savedAt(time: number, now = Date.now()) {
  const when = day(time, now)
  return when === 'today' ? clock(time) : when[0].toUpperCase() + when.slice(1) + ', ' + clock(time)
}

/** "today at 18:02", "on Monday at 20:15". */
export function savedOn(time: number, now = Date.now()) {
  const when = day(time, now)
  return (when === 'today' || when === 'yesterday' ? when : 'on ' + when) + ' at ' + clock(time)
}
