import { expect, it } from 'vitest'
import { changeMenu, fileMenu, grouped, tabMenu } from './menus'
import type { MenuEntry } from './ui'

const act = () => {}
const labels = (items: MenuEntry[]) => items.map(item => item === 'separator' ? '-' : item.label)

it('leaves out what does not apply, and never leaves a stray line', () => {
  expect(labels(grouped([false], [{ label: 'a' }], [null, undefined], [{ label: 'b' }], []))).toEqual(['a', '-', 'b'])
  expect(labels(fileMenu({ newFile: act, refresh: act }, { canPaste: false, permanent: false }))).toEqual(['New file…', '-', 'Refresh'])
})

it('offers history and changes in every file’s menu', () => {
  const both = { history: act, changes: act }
  for (const menu of [fileMenu(both, { canPaste: false, permanent: false }), tabMenu({ ...both, close: act, closeOthers: act, closeSaved: act }, true)]) {
    expect(labels(menu)).toContain('History of this file…')
    expect(labels(menu)).toContain('Changes since last commit')
  }
})

it('says what a delete does, and greys Paste until there is something to paste', () => {
  const at = (permanent: boolean, canPaste: boolean) => fileMenu({ trash: act, paste: act }, { permanent, canPaste })
  expect(labels(at(true, true))).toContain('Delete')
  expect(labels(at(false, true))).toContain('Move to trash')
  expect(at(false, false).find(item => item !== 'separator' && item.label === 'Paste')).toMatchObject({ disabled: true })
})

it('fits a change to its state', () => {
  const at = (staged: boolean, untracked: boolean) => labels(changeMenu({ stage: act, discard: !staged && act, ignore: untracked && act }, { staged, untracked, busy: false }))
  expect(at(true, false)).toEqual(['Unstage'])
  expect(at(false, false)).toEqual(['Stage', 'Discard changes…'])
  expect(at(false, true)).toEqual(['Stage', 'Add to .gitignore', 'Move to trash…'])
})
