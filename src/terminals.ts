import type { Terminal as Xterm } from '@xterm/xterm'

/** The open terminals' screens by session, for asking what is on them. */
export const terminals = new Map<string, Xterm>()

/** For a terminal whose programs Still can't see (on a server, in a container): whether something seems to
 *  run in it. A program that fills the screen does; otherwise the line of the cursor has no prompt. */
export function looksBusy(id: string) {
  const buffer = terminals.get(id)?.buffer.active
  if (!buffer) return false
  if (buffer.type === 'alternate') return true
  const line = buffer.getLine(buffer.baseY + buffer.cursorY)?.translateToString(true) ?? ''
  // Nothing on the screen at all: it is still connecting.
  if (!line.trim() && buffer.baseY + buffer.cursorY === 0) return false
  return !promptIn(line)
}
/** Whether a line starts with a shell's prompt, with or without something typed after it. */
export const promptIn = (line: string) => /(^|[^\d\s]\s?|\s)[$#%>❯➜λ](\s|$)/.test(line)
