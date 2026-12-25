import { marked } from 'marked'
import { renderMarkdown } from './Preview'

/** Shows Markdown that is still being written, without redrawing what is already there.
 *
 *  A block (paragraph, list, code block…) can only change while it is the last one, so finished blocks
 *  are drawn once and stay, and each update draws only the text after them. Two things reach across
 *  blocks: link addresses given further down, and HTML that opens in one block and closes in another.
 *  A text with either is drawn whole once it is complete, so the result is always what
 *  `renderMarkdown` gives. */
export class LiveMarkdown {
  private source = ''
  private complete = false
  /** How much of the source is in finished blocks, and how many nodes they are. */
  private settled = 0
  private settledNodes = 0
  private reachesAcross = false

  constructor(private readonly node: HTMLElement) {}

  update(text: string, complete: boolean) {
    const source = text.replace(/\r\n?/g, '\n')
    if (source === this.source && complete === this.complete) return
    if (!source.startsWith(this.source.slice(0, this.settled))) {
      this.node.replaceChildren()
      this.settled = this.settledNodes = 0
      this.reachesAcross = false
    }
    const changed = source !== this.source
    this.source = source
    this.complete = complete
    if (changed) this.drawRest()
    if (complete && this.reachesAcross) this.node.innerHTML = renderMarkdown(source)
  }

  private drawRest() {
    const rest = this.source.slice(this.settled)
    const tokens = marked.lexer(rest, { gfm: true, breaks: false })
    if (Object.keys(tokens.links).length || tokens.some(token => token.type === 'html')) this.reachesAcross = true
    // A line that is still being written can turn into something else ("3" into the list item "3."), so
    // it doesn't end the block before it yet.
    const lines = marked.lexer(rest.slice(0, rest.lastIndexOf('\n') + 1), { gfm: true, breaks: false })
    let last = lines.length - 1
    while (last > 0 && lines[last].type === 'space') last--
    const finished = lines.slice(0, Math.max(0, last)).map(token => token.raw).join('')
    while (this.node.childNodes.length > this.settledNodes) this.node.lastChild!.remove()
    if (finished && rest.startsWith(finished)) {
      this.append(finished)
      this.settled += finished.length
      this.settledNodes = this.node.childNodes.length
      this.append(rest.slice(finished.length))
    } else this.append(rest)
  }

  private append(markdown: string) {
    const template = document.createElement('template')
    template.innerHTML = renderMarkdown(markdown)
    this.node.append(template.content)
  }
}
