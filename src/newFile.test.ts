import { describe, expect, it } from 'vitest'
import type { Entry } from './bridge'
import { checkPath, copyName, fileTypes, ignoreLine, nameRange, newFileText, projectPath, startFor, typedPath, typeOf, withEnding } from './newFile'

const type = (name: string) => fileTypes.find(item => item.name === name)!

describe('the type and the ending follow each other', () => {
  it('takes an ending typed over the name instead of doubling it', () => {
    // Key by key, as the window does it, with the ending still behind the caret.
    const type = (keys: string, start: string) => {
      let value = start
      const [from, to] = nameRange(start)
      let caret = from
      for (const [index, key] of [...keys].entries()) {
        const next = value.slice(0, caret) + key + value.slice(index ? caret : to)
        value = typedPath(next, value)
        caret++
      }
      return value
    }
    expect(type('test.py', 'src/untitled.py')).toBe('src/test.py')
    expect(type('test', 'src/untitled.py')).toBe('src/test.py')
    expect(type('index.html', 'src/untitled.py')).toBe('src/index.html')
    expect(type('data.json', 'untitled.py')).toBe('data.json')
    expect(type('app.test.ts', 'untitled.ts')).toBe('app.test.ts')
    expect(type('v1.2', 'untitled.md')).toBe('v1.2.md')
  })

  it('reads the type from the ending', () => {
    expect(typeOf('src/App.TS').name).toBe('TypeScript')
    expect(typeOf('src.py/notes').name).toBe('Other')
    expect(typeOf('data.csv').name).toBe('Other')
  })
  it('changes only the ending', () => {
    expect(withEnding('Orbit Lab/src.d/untitled.py', type('Java'))).toBe('Orbit Lab/src.d/untitled.java')
    expect(withEnding('Orbit Lab/Makefile', type('Python'))).toBe('Orbit Lab/Makefile.py')
    expect(withEnding('Orbit Lab/.env', type('Python'))).toBe('Orbit Lab/.env.py')
    expect(withEnding('Orbit Lab/untitled.py', type('Other'))).toBe('Orbit Lab/untitled')
    expect(withEnding('Orbit Lab/data.csv', type('Other'))).toBe('Orbit Lab/data.csv')
  })
  it('selects the name alone', () => {
    const at = (path: string) => path.slice(...nameRange(path))
    expect(at('Orbit Lab/src/untitled.py')).toBe('untitled')
    expect(at('Orbit.Lab/untitled')).toBe('untitled')
    expect(at('Lab/.env')).toBe('.env')
  })
})

describe('what a file starts with', () => {
  it('follows the name until something is picked', () => {
    expect(startFor('tests/test_orbit.py')).toBe('test')
    expect(startFor('a.py')).toBe('empty')
    expect(startFor('OrbitTest.java')).toBe('test')
    expect(newFileText('a.py')).toBe('')
    expect(newFileText('a.py', 'main')).toContain('__main__')
    expect(newFileText('test_a.py', 'empty')).toBe('')
  })
  it('writes Java kinds with their package', () => {
    expect(newFileText('src/main/java/lab/Planet.java', 'record')).toBe('package lab;\n\npublic record Planet() {\n\n}\n')
    expect(newFileText('Planet.java', 'interface')).toBe('public interface Planet {\n\n}\n')
    expect(newFileText('Planet.java', 'enum')).toBe('public enum Planet {\n\n}\n')
  })
  it('finds where a Java package starts', () => {
    expect(newFileText('src/com/lab/Planet.java')).toContain('package com.lab;')
    expect(newFileText('app/src/test/java/lab/PlanetTest.java')).toContain('package lab;')
    expect(newFileText('java/lab/Planet.java')).toContain('package lab;')
    expect(newFileText('src/Planet.java')).not.toContain('package')
  })
  it('makes a notebook that is one', () => {
    const book = JSON.parse(newFileText('a.ipynb'))
    expect(book.nbformat).toBe(4)
    expect(book.cells).toHaveLength(1)
  })
})

describe('the typed path', () => {
  it('takes the project’s name as a label only', () => {
    expect(projectPath('Orbit Lab/src/a.py', 'Orbit Lab')).toEqual({ path: 'src/a.py' })
    expect(projectPath(' src\\a.py ', 'Orbit Lab')).toEqual({ path: 'src/a.py' })
  })
  it('refuses what is not a file inside the project', () => {
    for (const typed of ['', 'Lab', 'Lab/', 'Lab/src/', 'Lab/.py', 'Lab/../a.py', 'Lab/./a.py', '/etc/a.py', 'Lab//a.py', 'Lab/..']) expect(projectPath(typed, 'Lab'), typed).toHaveProperty('problem')
  })
  it('refuses names Windows can’t have, on Windows only', () => {
    for (const typed of ['C:\\x.py', 'Lab/a:b.py', 'Lab/con.py', 'Lab/a./b.py', 'Lab/what?.md']) expect(projectPath(typed, 'Lab', true), typed).toHaveProperty('problem')
    expect(projectPath('Lab/console.py', 'Lab', true)).toEqual({ path: 'console.py' })
    expect(projectPath('Lab/a:b.py', 'Lab')).toEqual({ path: 'a:b.py' })
  })
  const tree: Record<string, Entry[]> = {
    '': [{ path: 'src', name: 'src', directory: true }, { path: 'README.md', name: 'README.md', directory: false }],
    src: [{ path: 'src/app.py', name: 'app.py', directory: false }],
  }
  const check = (path: string, caseless = false) => checkPath(path, 'Lab', async folder => tree[folder] ?? [], caseless)
  it('says what is there and what will be made', async () => {
    expect(await check('src/new.py')).toEqual({ folders: [] })
    expect(await check('src/models/planets/a.py')).toEqual({ folders: ['models', 'planets'] })
    expect((await check('src/app.py')).problem).toBe('There is already an app.py in src. Pick another name.')
    expect((await check('README.md')).problem).toContain('in Lab.')
    expect((await check('README.md/a.py')).problem).toContain('is a file')
    expect((await check('SRC/App.py', true)).problem).toContain('app.py')
    expect((await check('src/App.py')).problem).toBeUndefined()
  })
})

it('names copies without taking a name that is there', () => {
  expect(copyName('app.py', false, [])).toBe('app.py')
  expect(copyName('app.py', false, ['App.py'])).toBe('app copy.py')
  expect(copyName('app.py', false, ['app.py', 'app copy.py'])).toBe('app copy 2.py')
  expect(copyName('v1.2', true, ['v1.2'])).toBe('v1.2 copy')
  expect(copyName('.env', false, ['.env'])).toBe('.env copy')
})

it('writes a .gitignore line that means this path only', () => {
  expect(ignoreLine('a.txt')).toBe('/a.txt')
  expect(ignoreLine('src/[x]*?.txt')).toBe('/src/\\[x]\\*\\?.txt')
  expect(ignoreLine('a ')).toBe('/a\\ ')
})
