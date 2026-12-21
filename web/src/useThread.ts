import { useCallback, useEffect, useRef, useState, type Dispatch, type RefObject, type SetStateAction } from 'react'
import { ApiError, call, followReply, streamReply, type Answer, type Block, type Choice, type Message, type ReplyEvent } from './api'
import { give, here, Pieces, tell, type Meta } from './files'
import type { Workspace } from './folder/workspace'
import { resultOf } from './Steps'

export type Phase = 'idle' | 'working' | 'waiting' | 'loading'
export type Note = 'shortened' | 'cut' | 'tools_cut' | 'no_tools' | 'no_files' | 'no_effort' | 'unread' | 'gone' | 'unwritten'
/** Who writes a reply. */
export type Writer = { server_id: number | null; model: string | null }

/** Adds what arrived to the reply at the end of the list. */
function extend(list: Message[], events: ReplyEvent[], by: Writer): Message[] {
  let last = list.at(-1)
  const before = last?.role === 'assistant' ? list.slice(0, -1) : list
  last = last?.role === 'assistant' ? { ...last, blocks: [...last.blocks] } : { role: 'assistant', ...by, blocks: [] }
  for (const e of events) {
    if (e.id) last.id = e.id
    if (e.speed) last.speed = e.speed
    if (e.context) last.context = e.context
    if (e.writer) last.writer = e.writer
    const b = last.blocks.at(-1)
    const asked = e.ask ?? e.asked
    if (asked) {
      const i = last.blocks.findIndex((x, i) => x.kind === 'call' && x.meta.id === asked.id && !resultOf(last!.blocks, i))
      if (i >= 0) last.blocks[i] = { ...last.blocks[i]!, meta: asked }
      continue
    }
    if (e.call) last.blocks.push({ kind: 'call', meta: e.call, body: '' })
    if (e.result) last.blocks.push({ kind: 'result', meta: { ...e.result, running: true }, body: '' })
    if (e.progress && b) last.blocks[last.blocks.length - 1] = { ...b, meta: { ...b.meta, progress: e.progress } }
    if (e.ended && b) last.blocks[last.blocks.length - 1] = { ...b, meta: e.ended }
    const [kind, body] = e.text !== undefined ? ['text', e.text] : e.draft !== undefined ? ['draft', e.draft] : e.think !== undefined ? ['think', e.think] : e.args !== undefined ? ['call', e.args] : ['result', e.output]
    if (body === undefined) continue
    if (b?.kind === kind) last.blocks[last.blocks.length - 1] = { ...b, body: b.body + body }
    else last.blocks.push({ kind: kind!, meta: (kind === 'text' && last.writer) || {}, body })
  }
  return last.blocks.length ? [...before, last] : list
}

/** Does a call in the folder. The server only passes it on. */
async function act(space: Workspace, { name, room }: NonNullable<ReplyEvent['do']>, c: { name: string; args: string } | undefined, signal: AbortSignal) {
  const { run } = await import('./folder/tools')
  let args: unknown
  try { args = JSON.parse(c?.args || '{}') } catch { /* The server has checked it. */ }
  const said = await run(space, c?.name ?? '', (args ?? {}) as Record<string, unknown>, room)
  await tell(name, said.text, !!said.bad, room, signal)
}

/** A draft that nobody rewrote is all there is to read. */
export function settled(blocks: Block[]): Block[] {
  const last = (kind: string) => blocks.findLastIndex((b) => b.kind === kind)
  return last('draft') > last('text') ? blocks.map((b) => (b.kind === 'draft' ? { ...b, kind: 'text' } : b)) : blocks
}

export type Thread = {
  /** The chat, once there is one. */
  id: RefObject<number | null>
  messages: Message[]; setMessages: Dispatch<SetStateAction<Message[]>>
  phase: Phase; setPhase: (p: Phase) => void
  note?: Note
  error: unknown; setError: (e: unknown) => void
  /** Ends what was going on with an error. */
  fail: (e: unknown) => void
  /** The last reply is finished, and nothing in it waits for the user. */
  complete: boolean
  load: () => Promise<Message[]>
  /** Adds a message. `replaces` is the number of an older one in the list that it takes the place of. */
  post: (text: string, files: Meta[], replaces?: number, /** The server has already removed the older one. */ removed?: boolean) => Promise<number | undefined>
  /** Gets the reply to the newest message, or the rest of one that waited for an answer. */
  answer: (allowed?: Answer) => Promise<void>
  /** Deletes message `i` of the list and everything after it. */
  cut: (i: number) => Promise<void>
  redo: (i: number) => Promise<void>
  stop: () => void
  /** Sends a message into the reply that runs. `false` if none runs any more. */
  steer: (text: string, files: Meta[]) => Promise<boolean>
}

/** How often a lost connection to a reply that runs is tried again. */
const TRIES = 5

/** One chat: what was written, and the reply that is being written. */
export function useThread(start: number | null, choice: Choice, onChanged: () => void, /** After a complete reply; stops with the signal. */ onDone?: (stop: AbortSignal) => Promise<void>, /** The folder that is open next to it. */ space?: Workspace): Thread {
  const [messages, setMessages] = useState<Message[]>([])
  const [phase, setPhase] = useState<Phase>('idle')
  const [note, setNote] = useState<Note>()
  const [error, setError] = useState<unknown>()
  const [complete, setComplete] = useState(true)
  const id = useRef(start)
  const abort = useRef<AbortController>(undefined)
  const after = useRef(onDone)
  after.current = onDone

  const load = useCallback(async () => {
    const list = await call<Message[]>('GET', `chats/${id.current}/messages`)
    setMessages(list)
    setNote(undefined)
    setError(undefined)
    return list
  }, [])
  useEffect(() => {
    // A reply may still run, started here earlier or on another device.
    if (id.current !== null) load().then(() => answerRef.current(undefined, true), setError)
    return () => abort.current?.abort()
  }, [load])

  /** Starts the reply, or with `follow`, follows the one that runs already. */
  const answer = async (allowed?: Answer, follow?: boolean) => {
    const stop = new AbortController()
    abort.current = stop
    if (!follow) {
      setError(undefined)
      setNote(undefined)
      setPhase('working')
    }
    let by: Writer = { server_id: choice.server_id, model: null }
    let found: ReplyEvent[] = []
    let timer: ReturnType<typeof setTimeout> | undefined
    let done = false
    let asking = false
    let unwritten = false
    const pieces = new Pieces()
    // Calls run in their order. Those before an answer of the user have come earlier.
    const calls: { id: unknown; name: string; args: string; ran?: boolean }[] = []
    const before = allowed && messages.at(-1)?.role === 'assistant' ? messages.at(-1)!.blocks : []
    before.forEach((b, i) => { if (b.kind === 'call') calls.push({ id: b.meta.id, name: String(b.meta.name), args: b.body, ran: !!resultOf(before, i) }) })
    let running: (typeof calls)[number] | undefined
    // Words arrive faster than anyone reads, so they are drawn together, 20 times a second.
    const draw = () => {
      clearTimeout(timer)
      timer = undefined
      const events = found
      found = []
      if (events.length) setMessages((m) => extend(m, events, by))
    }
    const on = (e: ReplyEvent) => {
      if (e.messages) {
        // What the server has so far takes the place of what is here.
        draw()
        const q = e.question!
        calls.length = 0
        for (const m of e.messages) m.blocks.forEach((b, i) => { if (b.kind === 'call') calls.push({ id: b.meta.id, name: String(b.meta.name), args: b.body, ran: !!resultOf(m.blocks, i) }) })
        setMessages((m) => [...m.filter((x) => x.id !== undefined && x.id <= q), ...e.messages!])
        setError(undefined)
        setPhase('working')
      }
      if (e.steered) {
        draw()
        const s = e.steered
        setMessages((m) => [...m, { id: s.id, role: 'user', server_id: null, model: null, blocks: [...s.files.map((meta) => ({ kind: 'file', meta, body: String(meta.name) })), ...(s.text.trim() ? [{ kind: 'text', meta: {}, body: s.text }] : [])] }])
        if (s.late) asking = true
      }
      // If this fails, the reply ends with an error that says more.
      if (e.need) void give(e.need, stop.signal).catch(() => {})
      if (e.call) calls.push({ id: e.call.id, name: String(e.call.name), args: '' })
      if (e.args) { const c = calls.at(-1); if (c) c.args += e.args }
      if (e.result) { running = calls.find((c) => c.id === e.result!.id && !c.ran); if (running) running.ran = true }
      if (e.do && space) void act(space, e.do, running, stop.signal).catch(() => {}) // The server tells the model that nothing came.
      if (e.waiting !== undefined) setPhase(e.waiting ? 'waiting' : 'working')
      if (e.loading) setPhase('loading')
      if (e.model) { by = { server_id: e.server_id ?? null, model: e.model }; if (e.shortened) setNote('shortened'); else if (e.tools_cut) setNote('tools_cut') }
      if (e.no_tools) setNote('no_tools')
      if (e.no_files) setNote('no_files')
      if (e.no_effort) setNote('no_effort')
      if (e.unread) setNote('unread')
      if (e.gone) setNote('gone')
      if (e.cut) setNote('cut')
      if (e.piece !== undefined) pieces.add(e.piece)
      if (e.ended?.made) pieces.keep(e.ended.made as Meta)
      if (e.ask) asking = true
      if (e.asked) asking = false
      if (e.draft) unwritten = true
      if (e.text) unwritten = false
      if (e.text || e.draft || e.writer || e.think || e.id || e.speed || e.context || e.call || e.args || e.result || e.output || e.progress || e.ended || e.ask || e.asked) {
        found.push(e)
        timer ??= setTimeout(draw, 50)
      }
      if (e.running === false) none = true
      if (e.stopped) stopped = true
    }
    const folder = space?.disk.name.toWellFormed().slice(0, 100)
    let stopped = false, none = false, again = false, lost = false
    // The reply runs on the server also without this page, so a lost connection is only picked up again.
    for (let tries = 0; ; tries++) {
      try {
        if (follow || tries > 0) await followReply(id.current!, here(), stop.signal, on, folder)
        else await streamReply(id.current!, here(), stop.signal, on, allowed, folder)
        done = !stopped
        break
      } catch (e) {
        if (stop.signal.aborted) break
        if (e instanceof ApiError && e.code === 'offline' && tries < TRIES) { lost = true; await new Promise((ok) => setTimeout(ok, 1000 * (tries + 1))); continue }
        setError(e)
        if (unwritten) setNote('unwritten')
        break
      }
    }
    draw()
    // Nothing ran when the chat was opened.
    if (none && follow && !lost) return
    // It ended while the connection was lost, so the end is only in the database.
    if (none && lost) await load().catch(setError)
    setComplete(done && !asking)
    setPhase('idle')
    onChanged()
    if (done && !asking && !stop.signal.aborted) await after.current?.(stop.signal)
    // Messages that came after its end get their own reply.
    if (again && done && !stop.signal.aborted) await answer()
  }

  const answerRef = useRef(answer)
  answerRef.current = answer

  const fail = (e: unknown) => { setComplete(false); setPhase('idle'); setError(e) }
  const post = async (text: string, files: Meta[], replaces?: number, removed?: boolean) => {
    abort.current?.abort()
    setPhase('working')
    setError(undefined)
    try {
      if (replaces !== undefined) {
        if (!removed) await call('POST', `chats/${id.current}/cut`, { message: messages[replaces]!.id })
        setMessages((m) => m.slice(0, replaces))
      }
      const { id: made } = await call<{ id: number }>('POST', `chats/${id.current}/messages`, { text, files })
      setMessages((m) => [...m, { id: made, role: 'user', server_id: null, model: null, blocks: [...files.map((meta) => ({ kind: 'file', meta, body: meta.name })), ...(text.trim() ? [{ kind: 'text', meta: {}, body: text }] : [])] }])
      return made
    } catch (e) {
      fail(e)
    }
  }
  const cut = async (i: number) => {
    // A reply that was stopped doesn't know its id, so ask the server.
    const message = messages[i]?.id ?? (await load())[i]?.id
    if (message !== undefined) await call('POST', `chats/${id.current}/cut`, { message })
    setMessages((m) => m.slice(0, i))
    setNote(undefined)
    setError(undefined)
  }
  const redo = async (i: number) => {
    try { await cut(i) } catch (e) { return setError(e) }
    await answer()
  }
  /** The server ends the reply and says so; without a connection, this page stops waiting. */
  const stop = () => {
    const a = abort.current
    if (id.current !== null) void call('POST', `chats/${id.current}/stop`).catch(() => a?.abort())
    setTimeout(() => a?.abort(), 5000)
  }
  const steer = async (text: string, files: Meta[]) => {
    try {
      await call('POST', `chats/${id.current}/steer`, { text, files, has: files.map((f) => f.id) })
      return true
    } catch (e) {
      if (e instanceof ApiError && e.code === 'not_running') return false
      throw e
    }
  }
  return { id, messages, setMessages, phase, setPhase, note, error, setError, fail, complete, load, post, answer, cut, redo, stop, steer }
}
