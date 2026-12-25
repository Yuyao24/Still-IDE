// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest'
import { sanitize } from './lsp'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: () => false }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }))

describe('what a language server sends to show (F-008)', () => {
  it('keeps text, code and links', () => {
    const html = '<p>Adds <code class="language-py">a</code> and <a href="https://docs.python.org/3/">b</a></p><pre><code>x = 1</code></pre>'
    expect(sanitize(html)).toBe(html)
  })
  it('takes out scripts, however the link is written', () => {
    for (const html of ['<a href="java\tscript:alert(1)">x</a>', '<a href="&#106;avascript:alert(1)">x</a>', '<svg><a xlink:href="javascript:alert(1)"><text>x</text></a></svg>', '<p onclick="alert(1)">x</p>', '<a href="data:text/html,<script>alert(1)</script>">x</a>', '<math><a href="javascript:alert(1)">x</a></math>'])
      expect(sanitize(html)).not.toMatch(/script|alert|onclick|data:/i)
  })
  it('takes out what loads, sends or restyles', () => {
    expect(sanitize('<img src="https://example.com/seen.png"><style>*{display:none}</style><form action="https://example.com"><input></form><p style="position:fixed">x</p>')).toBe('<p>x</p>')
  })
})
