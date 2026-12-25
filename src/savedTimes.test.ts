import { expect, test } from 'vitest'
import { ago, savedAt, savedOn } from './savedTimes'

const at = (day: number, hour: number, minute = 0) => new Date(2026, 11, day, hour, minute).getTime()
const now = at(25, 20) // a Friday

test('says when a file was deleted', () => {
  expect(ago(now - 20_000, now)).toBe('just now')
  expect(ago(at(25, 19, 59), now)).toBe('1 minute ago')
  expect(ago(at(25, 18), now)).toBe('2 hours ago')
  expect(ago(at(24, 7), now)).toBe('yesterday')
  // A few minutes before midnight isn't "yesterday" just after it.
  expect(ago(at(24, 23, 50), at(25, 0, 10))).toBe('20 minutes ago')
  expect(ago(at(21, 9), now)).toBe('on ' + new Date(at(21, 9)).toLocaleDateString(undefined, { weekday: 'long' }))
  // A week back has today's weekday, so it's a date.
  expect(ago(at(18, 9), now)).toContain('18')
})

test('says when a version was saved', () => {
  const clock = (time: number) => new Date(time).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
  expect(savedAt(at(25, 18, 2), now)).toBe(clock(at(25, 18, 2)))
  expect(savedAt(at(24, 20, 15), now)).toBe('Yesterday, ' + clock(at(24, 20, 15)))
  expect(savedOn(at(25, 18, 2), now)).toBe('today at ' + clock(at(25, 18, 2)))
  expect(savedOn(at(21, 18, 2), now)).toMatch(/^on \S+ at /)
})
