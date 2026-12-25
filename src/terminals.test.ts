import { expect, test } from 'vitest'
import { promptIn } from './terminals'

test('tells a prompt from a program’s output', () => {
  for (const line of ['ana@build:~/app$', 'ana@build:~/app$ npm ru', 'root@3f2a:/work# ', 'PS C:\\Users\\ana>', '~/app % ', '❯ ', '> ']) expect(promptIn(line), line).toBe(true)
  for (const line of ['', 'Downloading 45%', 'Local: http://localhost:5173/', 'Password:', '  12% done']) expect(promptIn(line), line).toBe(false)
})
