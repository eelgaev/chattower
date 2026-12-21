import { FileUpIcon } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { ApiError, call } from './api'
import { Button } from './components/ui/button'
import { Progress } from './components/ui/progress'
import { Spinner } from './components/ui/spinner'
import { ErrorText, textOfError } from './ErrorText'
import { readExport, type Imported, type ImportedMessage } from './importers'
import { t } from './i18n'

/** Bytes of JSON in one request. The server takes up to 64 KB, and has to keep a request in memory twice. */
const MOST = 56_000
/** Characters in one piece of a message. JSON may need six bytes for one. */
const CHARS = 8000

/** What the server takes: a new message, or without `role`, more of the one before. Times are in seconds. */
type Piece = { role?: 'user' | 'assistant'; model?: string; created?: number; think?: string; text?: string }

/** Cuts a text into pieces, but never in the middle of a character. */
function cut(s: string): string[] {
  const out: string[] = []
  for (let i = 0; i < s.length; ) {
    let j = Math.min(i + CHARS, s.length)
    const c = s.charCodeAt(j - 1)
    if (j < s.length && c >= 0xd800 && c < 0xdc00) j--
    out.push(s.slice(i, j))
    i = j
  }
  return out
}

function pieces(m: ImportedMessage): Piece[] {
  const head: Piece = { role: m.role, model: m.model, created: m.created && Math.floor(m.created / 1000) }
  const think = m.thinking ?? ''
  if (think.length + m.text.length <= CHARS) return [{ ...head, think: think || undefined, text: m.text }]
  const all: Piece[] = [...cut(think).map((s) => ({ think: s })), ...cut(m.text).map((s) => ({ text: s }))]
  all[0] = { ...head, ...all[0] }
  return all
}

const bytes = new TextEncoder()

/** Sends one chat, a part at a time, and returns its id. What was sent of a chat that fails is deleted again. */
async function send(chat: Imported, signal: AbortSignal): Promise<number> {
  let id: number | undefined
  let batch: Piece[] = []
  let size = 0
  const flush = async (done: boolean) => {
    const body = { title: id === undefined ? chat.title.slice(0, 100) : undefined, messages: batch, done }
    id = (await call<{ id: number }>('POST', id === undefined ? 'import' : `import/${id}`, body, signal)).id
    batch = []
    size = 0
  }
  try {
    for (const m of chat.messages) {
      for (const p of pieces(m)) {
        const n = bytes.encode(JSON.stringify(p)).length + 1
        if (batch.length && size + n > MOST) await flush(false)
        batch.push(p)
        size += n
      }
    }
    await flush(true)
    return id!
  } catch (e) {
    if (id !== undefined) await call('DELETE', `chats/${id}`).catch(() => {})
    throw e
  }
}

/** Errors after which no other chat would work either. */
const fatal = (e: unknown) => !(e instanceof ApiError) || e.code === 'offline' || e.code === 'signed_out'

type Failed = { title: string; error: unknown }
type Run = { done: number; failed: Failed[]; running: boolean; stopped?: boolean; error?: unknown }

/** Brings chats along from ChatGPT, LibreChat or another ChatTower. */
export function ImportChats({ onChats }: { /** Some chats were added. */ onChats: () => void }) {
  const chooser = useRef<HTMLInputElement>(null)
  const [reading, setReading] = useState(false)
  const [found, setFound] = useState<Imported[]>()
  const [error, setError] = useState<unknown>()
  const [run, setRun] = useState<Run>()
  const stop = useRef<AbortController>(undefined)
  useEffect(() => () => stop.current?.abort(), [])

  const read = async (file: File) => {
    setFound(undefined)
    setRun(undefined)
    setError(undefined)
    setReading(true)
    try { setFound(await readExport(file)) } catch (e) { setError(e) }
    setReading(false)
  }
  const start = async () => {
    if (!found) return
    const abort = new AbortController()
    stop.current = abort
    const now: Run = { done: 0, failed: [], running: true }
    setRun({ ...now })
    for (const chat of found) {
      if (abort.signal.aborted) break
      try {
        await send(chat, abort.signal)
        now.done++
      } catch (e) {
        if (abort.signal.aborted) break
        if (fatal(e)) { now.error = e; break }
        now.failed.push({ title: chat.title || t.untitled, error: e })
      }
      setRun({ ...now })
    }
    setRun({ ...now, running: false, stopped: abort.signal.aborted })
    setFound(undefined)
    if (now.done) onChats()
  }

  const total = found?.length ?? 0
  return (
    <div className="flex flex-col gap-4">
      <input ref={chooser} type="file" accept=".json,.zip,application/json,application/zip" hidden onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ''; if (f) void read(f) }} />
      {!run?.running && (
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" disabled={reading} onClick={() => chooser.current?.click()}>{reading ? <Spinner data-icon="inline-start" /> : <FileUpIcon data-icon="inline-start" />}{t.importChoose}</Button>
          {found && <Button onClick={() => void start()}>{t.importStart(total)}</Button>}
        </div>
      )}
      {reading && <p role="status" className="text-sm text-muted-foreground">{t.importReading}</p>}
      {found && <p role="status" className="text-sm">{t.importFound(total)}</p>}
      {run?.running && (
        <div className="flex flex-col gap-3">
          <Progress value={run.done + run.failed.length} max={total || undefined} aria-label={t.importProgress} />
          <div className="flex flex-wrap items-center gap-2">
            <p role="status" className="flex-1 text-sm tabular-nums">{t.importRunning(run.done, total)}</p>
            <Button variant="outline" size="sm" onClick={() => stop.current?.abort()}>{t.stop}</Button>
          </div>
        </div>
      )}
      {run && !run.running && <p role="status" className="text-sm">{run.stopped ? t.importStopped(run.done) : t.importDone(run.done)}</p>}
      {run && run.failed.length > 0 && (
        <div className="flex flex-col gap-1 text-sm">
          <p className="font-medium">{t.importFailed(run.failed.length)}</p>
          <ul className="flex max-h-48 flex-col gap-1 overflow-y-auto text-muted-foreground">
            {run.failed.slice(0, 100).map((f, i) => <li key={i}><bdi className="text-foreground">{f.title}</bdi>: {textOfError(f.error)}</li>)}
          </ul>
        </div>
      )}
      <ErrorText error={error ?? run?.error} />
    </div>
  )
}
