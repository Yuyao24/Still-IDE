import { describe, expect, it } from 'vitest'
import { LiveMarkdown } from './liveMarkdown'
import { renderMarkdown } from './Preview'

const samples: Record<string, string> = {
  prose: '# Title\n\nFirst *para*\nstill first.\n\nSecond one\n===\n\nThird\n\n---\n\nEnd.',
  lists: 'Steps:\n\n1. one\n2. two\n\n3. three\n\n   more of three\n\n- [ ] todo\n- [x] done\n  - nested\n\nAfter\n\n- a\n\n\n- b\n\n    indented',
  code: 'Look:\n\n```python\ndef f():\n\n    return "x"\n```\n\n    indented code\n\nand `inline`\n\n~~~\n# not a title\n\n~~~\n\ndone',
  table: '| a | b |\n|---|---|\n| 1 | 2 |\n\n> quote\n> more\nlazy\n\n> second\n\ntext',
  links: 'See [the docs][docs] and [this].\n\nMore\n\n[docs]: https://example.com\n[this]: https://example.org\n\nEnd',
  html: 'Before\n\n<details>\n<summary>S</summary>\n\nInside **bold**\n\n</details>\n\nAfter <b>x</b>',
  windows: 'One\r\n\r\n- a\r\n- b\r\n\r\nTwo\r\n',
  openEnded: 'Text\n\n```js\nconst a = 1\n\nconst b',
  tabs: '-\tone\n\n\ttwo\n\n\tcode\n\nlast\n',
}
/** The same structure, ignoring line breaks between blocks. */
const shape = (html: string) => { const box = document.createElement('div'); box.innerHTML = html; for (const node of [...box.childNodes]) if (node.nodeType === 3 && !node.textContent!.trim()) node.remove(); return box.innerHTML }

describe('LiveMarkdown', () => {
  for (const [name, text] of Object.entries(samples)) for (const size of [1, 7, 1000]) {
    it(`${name}, ${size} characters at a time, ends as the whole text drawn at once`, () => {
      const node = document.createElement('div'), live = new LiveMarkdown(node)
      for (let end = size; end < text.length; end += size) live.update(text.slice(0, end), false)
      live.update(text, false)
      live.update(text, true)
      expect(shape(node.innerHTML)).toBe(shape(renderMarkdown(text.replace(/\r\n/g, '\n'))))
    })
  }

  it('leaves finished blocks in place', () => {
    const node = document.createElement('div'), live = new LiveMarkdown(node)
    live.update('First\n\nSecond\n', false)
    const first = node.querySelector('p')
    live.update('First\n\nSecond\nand\n\nthird', false)
    live.update('First\n\nSecond\nand\n\nthird.', true)
    expect(node.querySelector('p')).toBe(first)
    expect(node.textContent!.replace(/\s+/g, ' ').trim()).toBe('First Second and third.')
  })

  it('starts over when the text is replaced', () => {
    const node = document.createElement('div'), live = new LiveMarkdown(node)
    live.update('First\n\nSecond', false)
    live.update('Other\n\ntext', true)
    expect([...node.querySelectorAll('p')].map(item => item.textContent)).toEqual(['Other', 'text'])
  })

  it('removes unsafe HTML while the text is still arriving', () => {
    const node = document.createElement('div'), live = new LiveMarkdown(node)
    live.update('Hi\n\n<img src=x onerror="alert(1)">\n\n<script>alert(1)</script>\n\nx', false)
    expect(node.querySelector('script, [onerror]')).toBeNull()
  })
})
