import { expect, test } from 'vitest'
import { fitDrawer, fittingTabs } from './fit'

const tabs = [50, 40, 60, 40, 40, 45, 55] // 330, and 132 between them

test('what does not fit goes into More', () => {
  expect(fitDrawer(462, tabs, [], 0)).toEqual({ tabs: 7, sessions: true })
  expect(fitDrawer(461, tabs, [], 0).tabs).toBe(5)
  expect(fitDrawer(290, tabs, [], 0).tabs).toBe(3)
  expect(fitDrawer(90, tabs, [], 0).tabs).toBe(0)
})
test('the open tab always shows', () => {
  expect(fittingTabs([0, 1, 2, 3, 4], 3, 1)).toEqual([0, 1, 2])
  expect(fittingTabs([0, 1, 2, 3, 4], 3, 4)).toEqual([0, 1, 4])
  expect(fittingTabs([0, 1, 2], 1, 2)).toEqual([2])
})
test('terminals fold up before the panel tabs, and both when there is no room for either', () => {
  expect(fitDrawer(700, tabs, [90, 90], 0)).toEqual({ tabs: 7, sessions: true })
  expect(fitDrawer(620, tabs, [90, 90], 0)).toEqual({ tabs: 7, sessions: false })
  expect(fitDrawer(400, tabs, [90, 90], 0)).toEqual({ tabs: 0, sessions: true })
  expect(fitDrawer(250, tabs, [90, 90], 0)).toEqual({ tabs: 0, sessions: false })
})
