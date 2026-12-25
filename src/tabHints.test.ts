import { expect, test } from 'vitest'
import { tabHints } from './tabHints'

const hints = (...paths: string[]) => Object.fromEntries(tabHints(paths))

test('only files with the same name get their folder', () => {
  expect(hints('README.md', 'docs/README.md', 'src/app.py')).toEqual({ 'docs/README.md': 'docs' })
  expect(hints('src/__init__.py', 'tests/__init__.py')).toEqual({ 'src/__init__.py': 'src', 'tests/__init__.py': 'tests' })
})
test('the folder goes as far up as it takes to tell them apart', () => {
  expect(hints('a/models/x.py', 'b/models/x.py', 'b/x.py')).toEqual({ 'a/models/x.py': 'a/models', 'b/models/x.py': 'b/models', 'b/x.py': 'b' })
  expect(hints('models/x.py', 'b/models/x.py')).toEqual({ 'models/x.py': 'models', 'b/models/x.py': 'b/models' })
})
test('a file and its comparison are one file', () => { expect(hints('src/a.py', 'src/a.py')).toEqual({}) })
