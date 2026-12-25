import { useEffect, useLayoutEffect, useRef, useState, type MouseEvent } from 'react'
import { Copy, FilePlus2, Quote, RotateCcw } from 'lucide-react'
import { type AgentHost, type AiSettings, type Approval, type ChatMessage, type ClaudeHistory, type Mode, type OllamaMessage, Redactor, askClaude, askCompatible, askOllama, compatible, currentModel, explain, githubFallbackModels, isCompatible, keys, onKeyChange } from './ai'
import { LiveMarkdown } from './liveMarkdown'
import { clipboard, mod } from './bridge'
import { grouped } from './menus'
import type { MenuEntry } from './ui'
import type { Notify } from './notices'

type ToolCall = { id: string; name: string; summary: string; state: 'running' | 'done' | 'declined' | 'failed'; detail?: string }
type Pending = { id: string; request: Approval; answer: (ok: boolean) => void }
interface Turn { id: string; role: 'user' | 'assistant'; text: string; thinking?: string; tools: ToolCall[]; error?: string; note?: string; done?: boolean; approvals?: Pending[] }

/** A small line diff for the approval card: removed and added lines with a little context. */
function diffLines(before: string, after: string) {
  const a = before.split('\n'), b = after.split('\n')
  let start = 0
  while (start < a.length && start < b.length && a[start] === b[start]) start++
  let endA = a.length - 1, endB = b.length - 1
  while (endA >= start && endB >= start && a[endA] === b[endB]) { endA--; endB-- }
  const out: { kind: ' ' | '-' | '+'; text: string; number: number }[] = []
  for (let i = Math.max(0, start - 2); i < start; i++) out.push({ kind: ' ', text: a[i], number: i + 1 })
  for (let i = start; i <= endA; i++) out.push({ kind: '-', text: a[i], number: i + 1 })
  for (let i = start; i <= endB; i++) out.push({ kind: '+', text: b[i], number: i + 1 })
  for (let i = endA + 1; i < Math.min(a.length, endA + 3); i++) out.push({ kind: ' ', text: a[i], number: i + 1 })
  return { lines: out.slice(0, 80), more: Math.max(0, out.length - 80), added: Math.max(0, endB - start + 1), removed: Math.max(0, endA - start + 1) }
}

function ApprovalCard({ pending, provider, onAnswer }: { pending: Pending; provider: string; onAnswer: (ok: boolean) => void }) {
  const { request } = pending
  if (request.kind === 'read') return <div className="chat-approval">
    <span className="chat-approval-title">Let the assistant read {request.path}?</span>
    <p className="chat-approval-warning">This file may hold secrets. Its contents go to {provider}, for this one request. They’re removed from this chat afterwards, but anything the assistant writes about them stays.</p>
    <div className="chat-approval-actions"><button className="text-btn primary" onClick={() => onAnswer(true)}>Allow once</button><button className="text-btn" onClick={() => onAnswer(false)} autoFocus>Don’t allow</button></div>
  </div>
  if (request.kind === 'command') return <div className="chat-approval">
    <span className="chat-approval-title">Run this command?</span>
    <pre className="chat-command">{request.command}</pre>
    {request.mentionsSensitive && <p className="chat-approval-warning">This command names a file that may hold secrets. Its output goes to {provider}.</p>}
    <div className="chat-approval-actions"><button className="text-btn primary" onClick={() => onAnswer(true)} autoFocus>Run</button><button className="text-btn" onClick={() => onAnswer(false)}>Skip</button></div>
  </div>
  if (request.status && request.status !== 'ready') return <div className="chat-approval">
    <span className="chat-approval-title">Change {request.path}</span>
    <p className="chat-approval-warning">{request.status === 'ambiguous' ? 'The text the assistant wants to replace appears more than once in this file' : 'The text the assistant wants to replace isn’t in this file'}, so there’s nothing to apply. The assistant is only told the change wasn’t applied.</p>
    <div className="chat-approval-actions"><button className="text-btn" onClick={() => onAnswer(false)} autoFocus>Dismiss</button></div>
  </div>
  const diff = diffLines(request.before, request.after)
  return <div className="chat-approval">
    <span className="chat-approval-title">{request.before ? 'Change' : 'Create'} {request.path} <small>+{diff.added} −{diff.removed}</small></span>
    {request.sensitive && <p className="chat-approval-warning">This file may hold secrets. The assistant only learns whether the change was saved.</p>}
    <pre className="chat-diff">{diff.lines.map((line, index) => <span key={index} className={line.kind === '+' ? 'add' : line.kind === '-' ? 'del' : ''}>{line.kind} {line.text}{'\n'}</span>)}{diff.more ? `… ${diff.more} more lines\n` : ''}</pre>
    <div className="chat-approval-actions"><button className="text-btn primary" onClick={() => onAnswer(true)} autoFocus>Apply</button><button className="text-btn" onClick={() => onAnswer(false)}>Reject</button></div>
  </div>
}

/** What a screen reader hears when the assistant needs an answer. */
function question(request: Approval) {
  if (request.kind === 'read') return `Let the assistant read ${request.path}?`
  if (request.kind === 'command') return `Run this command? ${request.command}`
  return `${request.before ? 'Change' : 'Create'} ${request.path}?`
}

/** The most of a finished reply that is read out by itself; the rest is in the chat. */
const READ_OUT = 1500

/** A reply's text as Markdown, drawn block by block while it is written. */
function ReplyText({ text, done }: { text: string; done: boolean }) {
  const box = useRef<HTMLDivElement>(null)
  const live = useRef<LiveMarkdown | null>(null)
  useLayoutEffect(() => {
    live.current ??= new LiveMarkdown(box.current!)
    live.current.update(text, done)
  }, [text, done])
  return <div ref={box} className="chat-text doc-markdown" onClick={event => {
    const block = (event.target as Element).closest('pre')
    if (block && (event.target as Element).closest('.chat-copy')) void navigator.clipboard.writeText(block.textContent ?? '')
  }} />
}

function Reply({ turn, provider, onAnswer, onMenu }: { turn: Turn; provider: string; onAnswer: (pending: Pending, ok: boolean) => void; onMenu: (event: MouseEvent<HTMLElement>) => void }) {
  const [showThinking, setShowThinking] = useState(false)
  return <div className="chat-turn assistant" onContextMenu={onMenu}>
    {turn.thinking && <button className="chat-thinking" onClick={() => setShowThinking(value => !value)} aria-expanded={showThinking}>{showThinking ? 'Hide thinking' : 'Thought about it'}</button>}
    {showThinking && turn.thinking && <p className="chat-thinking-text">{turn.thinking}</p>}
    {turn.tools.map(tool => <div key={tool.id} className={'chat-tool state-' + tool.state} title={tool.detail}>
      <i aria-hidden="true" />{tool.summary}{tool.state === 'declined' && ' · ' + (tool.detail ?? 'declined')}{tool.state === 'failed' && ' · ' + (tool.detail ?? 'failed')}
    </div>)}
    {turn.approvals?.map(pending => <ApprovalCard key={pending.id} pending={pending} provider={provider} onAnswer={ok => onAnswer(pending, ok)} />)}
    {turn.text && <ReplyText text={turn.text} done={Boolean(turn.done)} />}
    {turn.note && <p className="chat-error" role="alert">{turn.note}</p>}
    {turn.error && <p className="chat-error" role="alert">{turn.error}</p>}
  </div>
}

/** Terminal text as a code block, whatever backticks it holds itself. */
function fenced(text: string) {
  const fence = '`'.repeat(Math.max(3, ...[...text.matchAll(/`+/g)].map(run => run[0].length + 1)))
  return fence + '\n' + text.replace(/\s+$/, '') + '\n' + fence + '\n\n'
}

interface Props {
  settings: AiSettings
  host: Omit<AgentHost, 'approve'>
  /** Forgets every pending approved operation in Rust (agent_ops_clear). */
  clearOps: () => void
  projectKey: string
  onSettings: () => void
  onClose: () => void
  focusKey: number
  /** Text to quote in the message box (from the terminal), taken once. */
  quote: string | null
  onQuoted: () => void
  onMenu: (event: MouseEvent, items: MenuEntry[], onLeave: () => void) => void
  onNewFile: (text: string) => void
  notify: Notify
}

/** The Chat island: ask about the project, or let the agent make changes you approve one by one. */
export function Chat({ settings, host, clearOps, projectKey, onSettings, onClose, focusKey, quote, onQuoted, onMenu, onNewFile, notify }: Props) {
  const [turns, setTurns] = useState<Turn[]>([])
  const [mode, setMode] = useState<Mode>(() => (localStorage.getItem('still.chat.mode') as Mode) || 'agent')
  const [input, setInput] = useState('')
  const [busy, setBusy] = useState(false)
  const [hasKey, setHasKey] = useState<boolean | null>(null)
  const [attach, setAttach] = useState(true)
  const claude = useRef<ClaudeHistory>([])
  const ollama = useRef<OllamaMessage[]>([])
  const github = useRef<ChatMessage[]>([])
  const abort = useRef<AbortController | null>(null)
  // Approved secrets for this chat, kept out of every later request (see Redactor in ai.ts).
  const redactor = useRef(new Redactor())
  const list = useRef<HTMLDivElement>(null)
  const box = useRef<HTMLTextAreaElement>(null)
  const stopButton = useRef<HTMLButtonElement>(null)
  // When the piece of a reply being drawn was handed over (0: none), and how long the last one took.
  const drawing = useRef(0)
  const drawCost = useRef(0)

  /** What a screen reader is told: a question to answer, or a reply once it is finished (never word by word). */
  const [spoken, setSpoken] = useState('')

  const keyed = settings.provider !== 'ollama'
  // Asked again whenever a key is saved or removed (in Settings, over the chat).
  useEffect(() => {
    const provider = settings.provider
    if (provider === 'ollama') { setHasKey(true); return }
    let latest = 0
    const check = () => {
      const asked = ++latest
      const answer = (saved: boolean) => { if (asked === latest) setHasKey(saved) }
      void keys.status(provider).then(answer, () => answer(false))
    }
    check()
    const stop = onKeyChange(changed => { if (changed === provider) check() })
    return () => { latest++; stop() }
  }, [settings.provider, focusKey])
  // The model for an OpenAI-compatible provider: its saved choice, or its first suggestion.
  const compatModel = isCompatible(settings.provider) ? (settings.provider === 'github' ? settings.githubModel : currentModel(settings.provider, settings.compatModels?.[settings.provider]) || compatible[settings.provider].models[0]) : ''
  useEffect(() => { try { localStorage.setItem('still.chat.mode', mode) } catch { /* ignore */ } }, [mode])
  useEffect(() => { box.current?.focus() }, [focusKey])
  /** Starts over: no history, no remembered secrets, no pending approved operations. */
  const reset = () => { abort.current?.abort(); setTurns([]); setSpoken(''); claude.current = []; ollama.current = []; github.current = []; redactor.current.clear(); redactor.current = new Redactor(); clearOps() }
  useEffect(() => { reset() }, [projectKey])
  // Opening or closing the chat (or reloading the page) never leaves an approved operation behind.
  useEffect(() => { clearOps(); return () => { abort.current?.abort(); redactor.current.clear(); clearOps() } }, [])
  useEffect(() => { github.current = [] }, [settings.provider])
  useEffect(() => {
    const node = list.current
    if (node && node.scrollHeight - node.scrollTop - node.clientHeight < 160) node.scrollTop = node.scrollHeight
    // Measuring the list has laid it out, so this is what showing the last piece of a reply cost.
    if (drawing.current) { drawCost.current = performance.now() - drawing.current; drawing.current = 0 }
  }, [turns])

  /** Adds text to the message box, below what is already there, with the caret after it. */
  function addToInput(text: string) {
    setInput(previous => (previous.trim() ? previous.trimEnd() + '\n\n' : '') + text)
    requestAnimationFrame(() => { const node = box.current; if (node) { node.focus(); node.setSelectionRange(node.value.length, node.value.length); node.scrollTop = node.scrollHeight } })
  }
  useEffect(() => { if (quote !== null) { onQuoted(); addToInput(fenced(quote)) } }, [quote])

  function messageMenu(event: MouseEvent<HTMLElement>, turn: Turn) {
    // Boxes to type in and approval buttons keep their own behaviour.
    if (!turn.text || (event.target as Element).closest('.chat-approval')) return
    event.preventDefault()
    const node = event.currentTarget, mine = turn.role === 'user'
    const shown = mine ? turn.text : (node.querySelector<HTMLElement>('.chat-text')?.innerText ?? turn.text).trim()
    // What is selected in this message is what gets quoted; otherwise all of it.
    const selection = getSelection()
    const part = selection && !selection.isCollapsed && node.contains(selection.anchorNode) && node.contains(selection.focusNode) ? selection.toString().trim() : ''
    const asked = mine ? turn : turns.slice(0, turns.indexOf(turn)).filter(item => item.role === 'user').at(-1)
    const copy = (text: string) => { void clipboard.write(text).catch(notify.fail) }
    onMenu(event, grouped([
      { label: 'Copy message', icon: Copy, action: () => copy(shown) },
      !mine && { label: 'Copy as Markdown', action: () => copy(turn.text) },
      { label: 'Quote in reply', icon: Quote, action: () => addToInput((part || (mine ? turn.text : shown)).split('\n').map(line => ('> ' + line).trimEnd()).join('\n') + '\n\n') },
    ], [
      asked && { label: 'Ask again', icon: RotateCcw, disabled: busy, action: () => { void send(asked.text) } },
      !mine && { label: 'Open as a new file', icon: FilePlus2, disabled: busy && turn === turns.at(-1), action: () => onNewFile(turn.text.trimEnd() + '\n') },
    ]), () => { if (!part) box.current?.focus() })
  }

  const update = (id: string, change: (turn: Turn) => Turn) => setTurns(previous => previous.map(turn => turn.id === id ? change(turn) : turn))

  async function send(text = input) {
    const prompt = text.trim()
    if (!prompt || busy) return
    if (keyed && !hasKey) { onSettings(); return }
    // Asking an earlier question again leaves what is half typed alone.
    if (text === input) setInput('')
    const replyId = crypto.randomUUID()
    setTurns(previous => [...previous, { id: crypto.randomUUID(), role: 'user', text: prompt, tools: [] }, { id: replyId, role: 'assistant', text: '', tools: [] }])
    setBusy(true)
    setSpoken('')
    const controller = new AbortController()
    abort.current = controller
    const agentHost: AgentHost = {
      ...host,
      activeFile: attach ? host.activeFile : undefined,
      run: command => host.run(command, controller.signal),
      approve: request => {
        // Nothing more happens after Stop, whatever the model still wanted in the same step.
        if (controller.signal.aborted) return Promise.resolve(false)
        // Auto-apply covers ordinary edits only: never reads, and never files that may hold secrets.
        if (request.kind === 'edit' && settings.autoApproveEdits && !request.sensitive && !request.status) return Promise.resolve(true)
        return new Promise<boolean>(resolve => {
          const pending: Pending = { id: crypto.randomUUID(), request, answer: resolve }
          update(replyId, turn => ({ ...turn, approvals: [...(turn.approvals ?? []), pending] }))
          setSpoken(question(request))
          controller.signal.addEventListener('abort', () => resolve(false), { once: true })
        })
      },
    }
    // Text arrives many times a second, so it is shown in pieces: the longer a piece takes to draw, the
    // longer the wait for the next, which leaves most of the time to the rest of the app.
    let unshown = '', unshownThinking = '', said = '', ending = ''
    let timer: ReturnType<typeof setTimeout> | undefined
    const show = () => {
      clearTimeout(timer)
      timer = undefined
      if (!unshown && !unshownThinking) return
      const more = unshown, thought = unshownThinking
      unshown = unshownThinking = ''
      drawing.current = performance.now()
      update(replyId, turn => ({ ...turn, text: turn.text + more, thinking: thought ? (turn.thinking ?? '') + thought : turn.thinking }))
    }
    const later = () => { timer ??= setTimeout(show, Math.min(1000, Math.max(50, drawCost.current * 6))) }
    const events = {
      text: (delta: string) => { unshown += delta; said += delta; later() },
      thinking: (delta: string) => { unshownThinking += delta; later() },
      note: (note: string) => { ending = note; update(replyId, turn => ({ ...turn, note })) },
      tool: (call: ToolCall) => update(replyId, turn => ({ ...turn, tools: turn.tools.some(item => item.id === call.id) ? turn.tools.map(item => item.id === call.id ? call : item) : [...turn.tools, call] })),
    }
    try {
      if (settings.provider === 'anthropic') {
        if (!await keys.status()) throw new Error('Add your Anthropic API key in Settings → AI.')
        claude.current = await askClaude({ settings, mode, history: claude.current, prompt, host: agentHost, events, signal: controller.signal, redactor: redactor.current })
      } else if (isCompatible(settings.provider)) {
        const provider = settings.provider
        if (!await keys.status(provider)) throw new Error('Add a ' + compatible[provider].keyName + ' in Settings → AI.')
        const noTools = compatible[provider].noTools
        const tools = !(provider === 'github' && githubFallbackModels.some(model => model.id === compatModel && !model.tools)) && !(noTools && noTools.test(compatModel))
        github.current = await askCompatible({ provider, model: compatModel, settings, mode, history: github.current, prompt, host: agentHost, events, signal: controller.signal, tools, redactor: redactor.current })
      } else {
        ollama.current = await askOllama({ settings, mode, history: ollama.current, prompt, host: agentHost, events, signal: controller.signal, redactor: redactor.current })
      }
    } catch (error) {
      ending = controller.signal.aborted ? 'Stopped.' : explain(error)
      update(replyId, turn => ({ ...turn, error: ending }))
    } finally {
      show()
      // The Stop button goes away with the reply; whoever is on it goes on in the message box.
      if (stopButton.current && document.activeElement === stopButton.current) box.current?.focus()
      // Notes and errors are read out by themselves (role="alert").
      setSpoken(ending ? '' : said.length > READ_OUT ? said.slice(0, READ_OUT) + '… The rest is in the chat.' : said)
      // No approved operation outlives its reply.
      clearOps()
      setBusy(false)
      abort.current = null
      update(replyId, turn => ({ ...turn, done: true, approvals: [], tools: turn.tools.map(tool => tool.state === 'running' ? { ...tool, state: 'failed', detail: 'stopped' } : tool) }))
    }
  }

  function answer(pending: Pending, ok: boolean) {
    pending.answer(ok)
    // The card goes away with its buttons.
    box.current?.focus()
    setTurns(previous => previous.map(turn => turn.approvals?.includes(pending) ? { ...turn, approvals: turn.approvals.filter(item => item !== pending) } : turn))
  }

  const modelName = settings.provider === 'anthropic' ? settings.model.replace('claude-', '').replace(/-(\d)-(\d)$/, ' $1.$2').replace(/^./, c => c.toUpperCase())
    : isCompatible(settings.provider) ? (compatModel.split('/').at(-1) || compatible[settings.provider].label) : settings.ollamaModel || 'Ollama'
  const file = host.activeFile
  const providerLabel = settings.provider === 'anthropic' ? 'Anthropic' : isCompatible(settings.provider) ? compatible[settings.provider].label : 'Ollama (on this computer)'

  return <div className="chat">
    {/* The model and New chat on one line; Ask or Agent beneath it. (The bar's X closes the assistant.) */}
    <div className="chat-head">
      <div className="chat-head-row">
        <button className="chat-model" onClick={onSettings} title="Change the model in Settings → AI">{modelName}</button>
        <button className="chat-new" onClick={() => { reset(); box.current?.focus() }} disabled={busy || !turns.length}>New chat</button>
      </div>
      <nav className="under-tabs small chat-modes" aria-label="Chat mode">
        <button className={mode === 'ask' ? 'is-active' : ''} aria-pressed={mode === 'ask'} onClick={() => setMode('ask')} title="Answers questions; reads files but never changes them">Ask</button>
        <button className={mode === 'agent' ? 'is-active' : ''} aria-pressed={mode === 'agent'} onClick={() => setMode('agent')} title="Can edit files and run commands, each with your approval">Agent</button>
        <span className="chat-mode-note">{mode === 'ask' ? 'Reads, never changes' : 'Edits and runs, with your OK'}</span>
      </nav>
    </div>
    <div className="chat-list" ref={list}>
      {!turns.length && <div className="chat-empty">
        {keyed && hasKey === false ? <>
          <p>{settings.provider === 'github' ? 'Connect GitHub Models with a GitHub token to chat with GPT, Llama, DeepSeek and more about this project.' : isCompatible(settings.provider) ? 'Connect ' + compatible[settings.provider].label + ' with your API key to chat about this project and let the agent make changes.' : 'Connect Claude with your Anthropic API key to chat about this project and let the agent make changes.'}</p>
          <button className="text-btn primary" onClick={onSettings}>{settings.provider === 'github' ? 'Add GitHub token' : 'Add API key'}</button>
        </> : <>
          <p>{mode === 'agent' ? 'Ask for a change. The agent reads the code, then shows each edit and command for you to approve.' : 'Ask about this project. Answers can read your files but never change them.'}</p>
          <div className="chat-suggestions">
            {(mode === 'agent' ? ['Add a test for the open file', 'Explain and fix the last error', 'Add docstrings to this file'] : ['What does this project do?', 'Explain the open file', 'Where is the entry point?']).map(text =>
              <button key={text} onClick={() => { void send(text) }}>{text}</button>)}
          </div>
        </>}
      </div>}
      {turns.map(turn => turn.role === 'user'
        ? <div key={turn.id} className="chat-turn user" onContextMenu={event => messageMenu(event, turn)}>{turn.text}</div>
        : <Reply key={turn.id} turn={turn} provider={providerLabel} onAnswer={answer} onMenu={event => messageMenu(event, turn)} />)}
      {busy && <span className="chat-working" aria-label="Working"><i /><i /><i /></span>}
    </div>
    <div className="spoken" role="status">{spoken}</div>
    <form className="chat-input" onSubmit={event => { event.preventDefault(); void send() }}>
      {file && <button type="button" className={'chat-chip' + (attach ? ' on' : '')} onClick={() => setAttach(value => !value)} aria-pressed={attach} title={file.everSensitive ? 'This file may hold secrets, so only its name is included.' : attach ? 'The open file is included. Click to leave it out.' : 'Click to include the open file'}>
        {file.path.split('/').at(-1)}{file.everSensitive ? ' · withheld' : file.selection ? ' · selection' : ''}
      </button>}
      <textarea ref={box} id="chat-input" value={input} rows={Math.min(8, Math.max(2, input.split('\n').length))} placeholder={mode === 'agent' ? 'Ask for a change…' : 'Ask about the code…'}
        onChange={event => setInput(event.target.value)}
        onKeyDown={event => { if (event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); void send() } }} />
      <div className="chat-input-row">
        <span className="help">Enter sends · Shift+Enter new line · {mod}+Shift+A</span>
        {busy ? <button ref={stopButton} type="button" className="text-btn" onClick={() => { abort.current?.abort(); clearOps(); box.current?.focus() }}>Stop</button>
          : <button type="submit" className="text-btn primary" disabled={!input.trim()}>Send</button>}
      </div>
    </form>
  </div>
}
