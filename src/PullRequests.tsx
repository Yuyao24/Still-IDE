// Pull requests on GitHub for this repository: read the description, the changed files and the
// conversation, check one out locally to try it, and reply. Uses the GitHub account git is signed in
// to (Settings → Git and GitHub), read by Rust just before each request. Signing in is needed for private repositories and for commenting; public ones can be
// read without it.
import { useEffect, useMemo, useRef, useState } from 'react'
import { ExternalLink, GitPullRequest, RefreshCw } from 'lucide-react'
import { invoke } from '@tauri-apps/api/core'
import { api, desktop } from './bridge'
import { providerFetch, readErrorBody, safeDetail } from './ai'
import { renderMarkdown } from './Preview'
import { Arriving, Hairline } from './Skeleton'
import { Icon, relativeTime, SpinButton } from './ui'
import type { Notify } from './notices'

interface Pull { number: number; title: string; user: { login: string }; head: { ref: string }; base: { ref: string }; created_at: string; updated_at: string; draft: boolean; body: string | null; html_url: string; comments?: number }
interface PullFile { filename: string; status: string; additions: number; deletions: number; patch?: string }
interface Comment { id: number; user: { login: string }; body: string; created_at: string }

export function repoFrom(url: string): { owner: string; repo: string } | null {
  const found = /github\.com[:/]([^/\s]+)\/([^/\s]+?)(?:\.git)?\/?$/.exec(url.trim())
  return found ? { owner: found[1], repo: found[2] } : null
}

/** The GitHub API paths this view uses (Rust allows exactly these; Step 9). */
export const prPaths = {
  list: (repo: { owner: string; repo: string }) => `/repos/${repo.owner}/${repo.repo}/pulls?state=open&per_page=50`,
  files: (repo: { owner: string; repo: string }, number: number) => `/repos/${repo.owner}/${repo.repo}/pulls/${number}/files?per_page=100`,
  comments: (repo: { owner: string; repo: string }, number: number) => `/repos/${repo.owner}/${repo.repo}/issues/${number}/comments?per_page=100`,
  reply: (repo: { owner: string; repo: string }, number: number) => `/repos/${repo.owner}/${repo.repo}/issues/${number}/comments`,
}

/** Whether git has a GitHub account signed in (yes or no; the token never leaves Rust). */
async function signedIn(): Promise<boolean> {
  if (!desktop) return false
  return invoke<boolean>('github_account_signed_in').catch(() => false)
}

/** What to say when GitHub refuses a pull-request call. */
export function prError(status: number, raw: string, account: boolean): string {
  // GitHub's own text, made safe to show (no credential, address or opaque id).
  const message = safeDetail(raw)
  if (status === 404) return account ? 'GitHub could not find this repository (check your signed-in account can see it).' : 'GitHub could not find this repository. If it is private, sign in to GitHub in Settings → Git and GitHub.'
  if (status === 401 || status === 403) return (account ? 'GitHub refused your signed-in account: ' : 'GitHub needs you to sign in for this (Settings → Git and GitHub): ') + message
  return 'GitHub: ' + (message || status)
}

/** A GitHub API call for pull requests. On desktop it goes through Rust, which allows only the calls this
 *  view makes and adds the signed-in account's token itself (Step 9). */
async function github<T>(path: string, init: { method?: string; body?: unknown } = {}): Promise<T> {
  const response = await providerFetch('github-api')('https://api.github.com' + path, {
    method: init.method ?? 'GET',
    headers: { Accept: 'application/vnd.github+json', 'X-GitHub-Api-Version': '2022-11-28', ...(init.body ? { 'Content-Type': 'application/json' } : {}) },
    body: init.body ? JSON.stringify(init.body) : undefined,
  })
  if (!response.ok) {
    // Read at most MAX_ERROR_BODY bytes; an oversized answer is reported as such, never cut and shown.
    const body = await readErrorBody(response)
    let message = 'text' in body ? body.text : 'tooLarge' in body ? 'its error response was too large to show' : ''
    if ('text' in body) try { message = JSON.parse(body.text).message ?? body.text } catch { /* plain text */ }
    throw new Error(prError(response.status, message, await signedIn()))
  }
  return response.json() as Promise<T>
}

function PatchView({ patch }: { patch: string }) {
  return <pre className="pr-patch">{patch.split('\n').map((line, index) => <span key={index} className={line.startsWith('@@') ? 'is-hunk' : line.startsWith('+') ? 'is-add' : line.startsWith('-') ? 'is-del' : ''}>{line + '\n'}</span>)}</pre>
}

// The hairlines where rows and files will be. How many are coming isn't known yet, so these are a guess.
const ROWS = [[82, 58], [68, 72], [88, 50], [60, 66], [76, 54], [70, 62]]
const listSkeleton = ROWS.map(([title, detail], index) => <div key={index} className="history-row"><b><Hairline width={title + '%'} turn={index * 2} /></b><span><Hairline width={detail + '%'} turn={index * 2 + 1} /></span></div>)
const FILES = [{ name: 24, lines: [44, 70, 52, 62, 36] }, { name: 30, lines: [50, 66, 40] }, { name: 22, lines: [58, 48] }]
const filesSkeleton = FILES.map(({ name, lines }, index) => <div key={index} className="pr-file">
  <div className="pr-file-head"><Hairline width={name + '%'} turn={index * 4} /><Hairline width="84px" turn={index * 4 + 1} /></div>
  <div className="pr-patch">{lines.map((width, line) => <Hairline key={line} width={width + '%'} turn={index * 4 + line + 2} />)}</div>
</div>)

export function PullRequests({ rootPath, notify, onCheckout, onLink }: { rootPath: string; notify: Notify; onCheckout: (number: number) => Promise<void>; onLink: (url: string) => void }) {
  const [repo, setRepo] = useState<{ owner: string; repo: string } | null | undefined>(undefined)
  const [pulls, setPulls] = useState<Pull[] | null>(null)
  const [error, setError] = useState('')
  const [picked, setPicked] = useState<Pull | null>(null)
  const [files, setFiles] = useState<PullFile[] | null>(null)
  const [comments, setComments] = useState<Comment[] | null>(null)
  // Each pull request keeps its own unsent comment; switching to another one never carries it over.
  const [drafts, setDrafts] = useState<Record<number, string>>({})
  const reply = picked ? drafts[picked.number] ?? '' : ''
  const setReply = (text: string, number = picked?.number) => { if (number !== undefined) setDrafts(previous => ({ ...previous, [number]: text })) }
  const [busy, setBusy] = useState(false)

  async function load() {
    setError('')
    try {
      const found = repoFrom(await api.remoteUrl(rootPath))
      setRepo(found)
      if (found) setPulls(await github<Pull[]>(prPaths.list(found)))
      return true
    } catch (problem) { setError(String((problem as Error).message ?? problem)); setPulls(null); return false }
  }
  useEffect(() => { void load() }, [])
  const shown = useRef<number | null>(null)
  shown.current = picked?.number ?? null
  useEffect(() => {
    if (!picked || !repo) return
    setFiles(null); setComments(null)
    let live = true
    void github<PullFile[]>(prPaths.files(repo, picked.number)).then(list => { if (live) setFiles(list) }).catch(problem => { if (live) { setFiles([]); notify.fail(problem) } })
    void github<Comment[]>(prPaths.comments(repo, picked.number)).then(list => { if (live) setComments(list) }).catch(() => { if (live) setComments([]) })
    return () => { live = false }
  }, [picked?.number])
  const body = useMemo(() => picked?.body ? renderMarkdown(picked.body) : '', [picked?.body])

  async function checkout() {
    if (!picked) return
    setBusy(true)
    try { await onCheckout(picked.number) } finally { setBusy(false) }
  }
  async function send() {
    if (!picked || !repo || !reply.trim()) return
    const number = picked.number
    setBusy(true)
    try {
      const comment = await github<Comment>(prPaths.reply(repo, number), { method: 'POST', body: { body: reply.trim() } })
      // Only add it to the list on screen if that's still this pull request's conversation.
      if (shown.current === number) setComments(previous => [...(previous ?? []), comment])
      setReply('', number)
    } catch (problem) { notify.fail(problem) } finally { setBusy(false) }
  }

  return <>
    <div className="full-side island side pr-side">
      <div className="pr-side-head"><span>{repo ? repo.owner + '/' + repo.repo : 'Pull requests'}</span><SpinButton glyph={RefreshCw} label="Refresh" onClick={load} /></div>
      <div className="history-list">
        <Arriving waiting={!pulls && repo !== null && !error} skeleton={listSkeleton}>
          {repo === null && <p className="full-empty">This project's origin isn't on GitHub.</p>}
          {error && <p className="full-empty">{error}</p>}
          {pulls?.length === 0 && !error && repo && <p className="full-empty">No open pull requests.</p>}
          {pulls?.map(pull => <button key={pull.number} className={'history-row' + (picked?.number === pull.number ? ' is-active' : '')} onClick={() => setPicked(pull)}>
            <b><span className="pr-number">#{pull.number}</span> {pull.title}{pull.draft ? ' · draft' : ''}</b>
            <span>{pull.user.login} · {pull.head.ref} → {pull.base.ref} · {relativeTime(Date.parse(pull.updated_at))}</span>
          </button>)}
        </Arriving>
      </div>
    </div>
    <div className="full-main pr-main">
      {!picked ? <p className="full-empty"><Icon glyph={GitPullRequest} size={14} /> Choose a pull request to read it.</p> : <div className="pr-detail">
        <div className="pr-head">
          <h2>{picked.title} <span className="pr-number">#{picked.number}</span></h2>
          <p className="muted">{picked.user.login} wants to merge <code>{picked.head.ref}</code> into <code>{picked.base.ref}</code> · opened {relativeTime(Date.parse(picked.created_at))}</p>
          <div className="pr-actions">
            <button className="text-btn primary" disabled={busy} onClick={() => { void checkout() }}>Check out locally</button>
            <button className="text-btn" onClick={() => onLink(picked.html_url)}><Icon glyph={ExternalLink} size={12} />Open on GitHub</button>
          </div>
        </div>
        {body ? <article className="doc-markdown pr-body" dangerouslySetInnerHTML={{ __html: body }} /> : <p className="muted pr-body">No description.</p>}
        <h3 className="pr-section">Files changed {files ? `· ${files.length}` : ''}</h3>
        <Arriving key={picked.number} waiting={!files} skeleton={filesSkeleton}>{files?.map(file => <details key={file.filename} className="pr-file" open={files.length <= 6}>
          <summary><span className="pr-file-name">{file.filename}</span><span className="pr-stat"><b className="is-add">+{file.additions}</b> <b className="is-del">−{file.deletions}</b> · {file.status}</span></summary>
          {file.patch ? <PatchView patch={file.patch} /> : <p className="muted">No text diff (binary or too large).</p>}
        </details>)}</Arriving>
        <h3 className="pr-section">Conversation {comments ? `· ${comments.length}` : ''}</h3>
        {comments?.map(comment => <div key={comment.id} className="pr-comment"><p className="muted">{comment.user.login} · {relativeTime(Date.parse(comment.created_at))}</p><div className="doc-markdown" dangerouslySetInnerHTML={{ __html: renderMarkdown(comment.body) }} /></div>)}
        <div className="pr-reply">
          <textarea className="field" rows={3} placeholder="Leave a comment" value={reply} onChange={event => setReply(event.target.value)} />
          <button className="text-btn primary" disabled={busy || !reply.trim()} onClick={() => { void send() }}>Comment</button>
        </div>
      </div>}
    </div>
  </>
}
