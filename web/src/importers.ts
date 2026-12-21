// Reads chats that other apps exported, so that people can bring them along:
// ChatGPT (the ZIP file of a data export, or its conversations.json), LibreChat (its JSON export)
// and ChatTower itself (its JSON export). The Markdown export of ChatTower isn't read, because
// the text of a message can have the same headings that separate the messages.

import { ApiError } from './api'

export type ImportedMessage = { role: 'user' | 'assistant'; text: string; model?: string; /** In milliseconds. */ created?: number; thinking?: string }
/** One chat. The title is empty when the export has none; times are in milliseconds. */
export type Imported = { title: string; created?: number; messages: ImportedMessage[] }

// Errors are codes of the texts in i18n.ts.
const UNKNOWN = 'import_unknown'
const DAMAGED = 'import_damaged'

/** Reads all chats in a file. Chats without messages are left out. */
export async function readExport(file: Blob): Promise<Imported[]> {
  const head = new Uint8Array(await file.slice(0, 4).arrayBuffer())
  const chats: Imported[] = []
  // ChatGPT has the same chat in several files of some exports.
  const seen = new Set<string>()
  if (isZip(head)) {
    const files = (await entries(file)).filter((e) => /(^|\/)conversations(-\d+)?\.json$/i.test(e.name) && !e.name.startsWith('__MACOSX/'))
    if (!files.length) throw new ApiError(UNKNOWN)
    files.sort((a, b) => a.name.localeCompare(b.name, 'en', { numeric: true }))
    // One at a time, so that only one of them is in memory.
    for (const e of files) chats.push(...convert(parse(await read(file, e)), seen))
  } else {
    chats.push(...convert(parse(await file.text()), seen))
  }
  if (!chats.length) throw new ApiError('import_empty')
  return chats
}

function parse(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    throw new ApiError(UNKNOWN)
  }
}

/** Turns one parsed file into chats, whichever app made it. */
function convert(data: unknown, seen: Set<string>): Imported[] {
  const chats: Imported[] = []
  for (const item of Array.isArray(data) ? data : [data]) {
    const c = obj(item)
    if (!c) throw new ApiError(UNKNOWN)
    let chat: Imported
    if (obj(c.mapping)) {
      const id = str(c.id) ?? str(c.conversation_id)
      if (id && seen.has(id)) continue
      if (id) seen.add(id)
      chat = chatGpt(c)
    } else if (Array.isArray(c.messages) && c.messages.length && c.messages.every((m) => Array.isArray(obj(m)?.blocks))) {
      chat = chatTower(c)
    } else if ('conversationId' in c || Array.isArray(c.messagesTree) || arr(c.messages).some((m) => str(obj(m)?.messageId))) {
      chat = libreChat(c)
    } else {
      throw new ApiError(UNKNOWN)
    }
    if (chat.messages.length) chats.push(chat)
  }
  return chats
}

// ChatGPT

/** Content that people didn't see as part of the chat, or that isn't worth keeping. */
const HIDDEN = new Set(['execution_output', 'tether_browsing_display', 'tether_quote', 'user_editable_context', 'model_editable_context', 'reasoning_recap', 'system_error'])

function chatGpt(c: Obj): Imported {
  const nodes = new Map(Object.entries(obj(c.mapping) ?? {}).map(([id, n]) => [id, obj(n) ?? {}]))
  const messages: ImportedMessage[] = []
  // What the model thought before it wrote.
  let thinking = ''
  for (const id of branch(nodes, str(c.current_node))) {
    const m = obj(nodes.get(id)?.message)
    const role = str(obj(m?.author)?.role)
    const meta = obj(m?.metadata) ?? {}
    if (!m || (role !== 'user' && role !== 'assistant') || meta.is_visually_hidden_from_conversation) continue
    const content = obj(m.content) ?? {}
    const type = str(content.content_type)
    if (role === 'assistant' && type === 'thoughts') {
      thinking = join(thinking, arr(content.thoughts).map((t) => str(obj(t)?.content) || str(obj(t)?.summary) || '').join('\n\n'))
      continue
    }
    // Calls of tools, except the code that the model ran.
    const to = str(m.recipient)
    if (to && to !== 'all' && !(type === 'code' && to === 'python')) continue
    const text = join(uncite(gptText(content)), attachments(meta))
    if (!text) continue
    const last = messages.at(-1)
    const model = role === 'assistant' ? str(meta.model_slug) : undefined
    if (role === 'assistant' && last?.role === 'assistant') {
      last.text = join(last.text, text)
      last.thinking = join(last.thinking ?? '', thinking) || undefined
      last.model ??= model
    } else {
      messages.push({ role, text, model, created: seconds(m.create_time), thinking: (role === 'assistant' && thinking) || undefined })
    }
    thinking = ''
  }
  return { title: str(c.title)?.trim() ?? '', created: seconds(c.create_time), messages }
}

/** The ids of the messages that the user last saw, from the first. */
function branch(nodes: Map<string, Obj>, current?: string): string[] {
  const path: string[] = []
  const seen = new Set<string>()
  for (let id = current; id && nodes.has(id) && !seen.has(id); id = str(nodes.get(id)?.parent)) {
    seen.add(id)
    path.push(id)
  }
  if (path.length) return path.reverse()
  // Without a current message, follow the last answer from the first message.
  let id = [...nodes.keys()].find((k) => !nodes.has(str(nodes.get(k)?.parent) ?? ''))
  while (id && !seen.has(id)) {
    seen.add(id)
    path.push(id)
    id = arr(nodes.get(id)?.children).map(str).filter((k) => k && nodes.has(k)).at(-1)
  }
  return path
}

function gptText(content: Obj): string {
  const type = str(content.content_type)
  if (type && HIDDEN.has(type)) return ''
  if (type === 'code') return fence(str(content.text) ?? '', str(content.language))
  const parts = arr(content.parts)
  if (type !== 'multimodal_text') return parts.filter((p) => typeof p === 'string').join('\n\n').trim()
  return parts.map((p) => {
    if (typeof p === 'string') return p
    const part = obj(p) ?? {}
    const kind = str(part.content_type) ?? ''
    if (kind === 'audio_transcription') return str(part.text) ?? ''
    // The words of what was said are in a transcription.
    if (kind.startsWith('audio') || kind.includes('audio_video')) return ''
    return kind.startsWith('image') ? '[image]' : '[file]'
  }).filter((s) => s.trim()).join('\n\n').trim()
}

/** Files other than pictures, which are in the text already. */
function attachments(meta: Obj): string {
  return arr(meta.attachments).flatMap((a) => {
    const name = str(obj(a)?.name)
    return name && !str(obj(a)?.mime_type)?.startsWith('image/') ? [`[file: ${name}]`] : []
  }).join('\n')
}

/** Takes out the marks of ChatGPT that point to its sources, which mean nothing here. */
function uncite(text: string): string {
  return text.replace(/[^\S\n]*\ue200(?:cite|filecite)\ue202[^\ue201]*\ue201/g, '').replace(/[^\S\n]*【[^】]*†[^】]*】/g, '').trim()
}

function fence(code: string, language?: string): string {
  if (!code.trim()) return ''
  const ticks = '`'.repeat(Math.max(3, ...[...code.matchAll(/`+/g)].map((m) => m[0].length + 1)))
  return `${ticks}${language && language !== 'unknown' ? language : ''}\n${code.replace(/\n$/, '')}\n${ticks}`
}

// LibreChat

/** A message with its answers. */
type Node = { message: Obj; children: Node[] }

function libreChat(c: Obj): Imported {
  const roots = Array.isArray(c.messagesTree) ? tree(c.messagesTree) : flat(arr(c.messages))
  const model = str(obj(c.options)?.model) ?? str(c.model)
  const messages: ImportedMessage[] = []
  // The newest answer each time, which is what LibreChat shows.
  for (let at = newest(roots); at; at = newest(at.children)) {
    const m = at.message
    if (m.error) continue
    let text = arr(m.content).flatMap((p) => (obj(p)?.type === 'text' ? [partText(obj(p)?.text)] : [])).join('\n\n').trim() || (str(m.text) ?? '').trim()
    let thinking = arr(m.content).flatMap((p) => (obj(p)?.type === 'think' ? [partText(obj(p)?.think)] : [])).join('\n\n').trim()
    // Older versions put the thinking into the text.
    const thought = /^:::thinking\s*\n([\s\S]*?)\n:::[^\S\n]*(\n|$)/.exec(text)
    if (thought) {
      thinking = join(thinking, thought[1] ?? '')
      text = text.slice(thought[0].length).trim()
    }
    const files = arr(m.files).flatMap((f) => {
      const file = obj(f) ?? {}
      return str(file.type)?.startsWith('image/') ? ['[image]'] : str(file.filename) ? [`[file: ${str(file.filename)}]`] : []
    })
    text = join(text, files.join('\n'))
    if (!text) continue
    const user = m.isCreatedByUser === true
    messages.push({ role: user ? 'user' : 'assistant', text, model: user ? undefined : (str(m.model) ?? model), created: date(m.createdAt), thinking: (!user && thinking) || undefined })
  }
  return { title: str(c.title)?.trim() ?? '', created: messages[0]?.created, messages }
}

function tree(list: unknown): Node[] {
  return arr(list).flatMap((m) => {
    const message = obj(m)
    return message ? [{ message, children: tree(message.children) }] : []
  })
}

/** Puts every message under the one it answers. */
function flat(list: unknown[]): Node[] {
  const nodes = list.flatMap((m) => (obj(m) ? [{ message: obj(m) as Obj, children: [] as Node[] }] : []))
  const byId = new Map(nodes.map((n) => [str(n.message.messageId) ?? '', n]))
  const roots: Node[] = []
  for (const n of nodes) {
    const parent = byId.get(str(n.message.parentMessageId) ?? '')
    if (parent && parent !== n && !reaches(parent, n, byId)) parent.children.push(n)
    else roots.push(n)
  }
  return roots
}

/** Whether `from` is `to` or comes after it, so that a broken export can't make a loop. */
function reaches(from: Node, to: Node, byId: Map<string, Node>): boolean {
  const seen = new Set<Node>()
  for (let n: Node | undefined = from; n && !seen.has(n); n = byId.get(str(n.message.parentMessageId) ?? '')) {
    if (n === to) return true
    seen.add(n)
  }
  return false
}

function newest(nodes: Node[]): Node | undefined {
  let best: Node | undefined
  for (const n of nodes) if (!best || (date(n.message.createdAt) ?? 0) >= (date(best.message.createdAt) ?? 0)) best = n
  return best
}

/** Text is a string, or `{ value }` in some versions. */
function partText(v: unknown): string {
  return typeof v === 'string' ? v : str(obj(v)?.value) ?? ''
}

// ChatTower

function chatTower(c: Obj): Imported {
  const messages = arr(c.messages).flatMap((item): ImportedMessage[] => {
    const m = obj(item) ?? {}
    const blocks = arr(m.blocks).flatMap((b) => (obj(b) ? [obj(b) as Obj] : []))
    // An answer that was stopped has a draft and no text after it.
    const last = (kind: string) => blocks.findLastIndex((b) => b.kind === kind)
    const draft = last('draft') > last('text')
    const parts = blocks.flatMap((b) => {
      const body = str(b.body) ?? ''
      if (b.kind === 'text' || (draft && b.kind === 'draft')) return [body.trim()]
      if (b.kind === 'file') return [`[file: ${body}]`]
      const made = str(obj(obj(b.meta)?.made)?.name)
      return b.kind === 'result' && made ? [`[file: ${made}]`] : []
    })
    const text = parts.filter(Boolean).join('\n\n')
    const thinking = blocks.filter((b) => b.kind === 'think').map((b) => str(b.body)?.trim() ?? '').filter(Boolean).join('\n\n')
    const role = m.role === 'user' ? 'user' : 'assistant'
    return text ? [{ role, text, model: (role === 'assistant' && str(m.model)) || undefined, thinking: (role === 'assistant' && thinking) || undefined }] : []
  })
  return { title: str(c.title)?.trim() ?? '', messages }
}

// ZIP files, read a part at a time, because a data export can be large.

/** Where an entry is and how it is stored. Sizes are in bytes. */
type Entry = { name: string; flags: number; method: number; packed: number; offset: number }

const isZip = (b: Uint8Array) => b[0] === 0x50 && b[1] === 0x4b && ((b[2] === 3 && b[3] === 4) || (b[2] === 5 && b[3] === 6))

async function view(file: Blob, start: number, end: number): Promise<DataView> {
  if (start < 0 || end > file.size) throw new ApiError(DAMAGED)
  return new DataView(await file.slice(start, end).arrayBuffer())
}

const u64 = (v: DataView, at: number) => Number(v.getBigUint64(at, true))

/** The list of entries, which is at the end of the file. */
async function entries(file: Blob): Promise<Entry[]> {
  // Its end is 22 bytes, with a comment of up to 64 KiB after it.
  const from = Math.max(0, file.size - 22 - 0xffff)
  const tail = await view(file, from, file.size)
  let end = tail.byteLength - 22
  while (end >= 0 && !(tail.getUint32(end, true) === 0x06054b50 && end + 22 + tail.getUint16(end + 20, true) <= tail.byteLength)) end--
  if (end < 0) throw new ApiError(DAMAGED)
  let size = tail.getUint32(end + 12, true)
  let start = tail.getUint32(end + 16, true)
  // ZIP64, for large files: the real numbers are elsewhere.
  if (tail.getUint16(end + 10, true) === 0xffff || size === 0xffffffff || start === 0xffffffff) {
    const locator = await view(file, from + end - 20, from + end)
    if (locator.getUint32(0, true) !== 0x07064b50) throw new ApiError(DAMAGED)
    const at = u64(locator, 8)
    const record = await view(file, at, at + 56)
    if (record.getUint32(0, true) !== 0x06064b50) throw new ApiError(DAMAGED)
    size = u64(record, 40)
    start = u64(record, 48)
  }
  const dir = await view(file, start, start + size)
  const names = new TextDecoder()
  const list: Entry[] = []
  for (let p = 0; p + 46 <= dir.byteLength; ) {
    if (dir.getUint32(p, true) !== 0x02014b50) throw new ApiError(DAMAGED)
    const nameLength = dir.getUint16(p + 28, true)
    const extraLength = dir.getUint16(p + 30, true)
    const entry: Entry = {
      name: names.decode(new Uint8Array(dir.buffer, dir.byteOffset + p + 46, nameLength)),
      flags: dir.getUint16(p + 8, true),
      method: dir.getUint16(p + 10, true),
      packed: dir.getUint32(p + 20, true),
      offset: dir.getUint32(p + 42, true),
    }
    zip64(dir, p + 46 + nameLength, extraLength, entry, dir.getUint32(p + 24, true) === 0xffffffff)
    list.push(entry)
    p += 46 + nameLength + extraLength + dir.getUint16(p + 32, true)
  }
  return list
}

/** Large sizes and offsets are in an extra field, in this order, when they don't fit in 4 bytes. */
function zip64(dir: DataView, start: number, length: number, entry: Entry, bigSize: boolean) {
  for (let p = start; p + 4 <= start + length; p += 4 + dir.getUint16(p + 2, true)) {
    if (dir.getUint16(p, true) !== 1) continue
    let at = p + 4
    if (bigSize) at += 8
    if (entry.packed === 0xffffffff) { entry.packed = u64(dir, at); at += 8 }
    if (entry.offset === 0xffffffff) entry.offset = u64(dir, at)
    return
  }
}

/** The text in an entry. */
async function read(file: Blob, e: Entry): Promise<string> {
  if (e.flags & 1) throw new ApiError('import_password')
  if (e.method !== 0 && e.method !== 8) throw new ApiError('import_packed')
  const local = await view(file, e.offset, e.offset + 30)
  if (local.getUint32(0, true) !== 0x04034b50) throw new ApiError(DAMAGED)
  const start = e.offset + 30 + local.getUint16(26, true) + local.getUint16(28, true)
  if (start + e.packed > file.size) throw new ApiError(DAMAGED)
  const data = file.slice(start, start + e.packed)
  if (e.method === 0) return data.text()
  try {
    return await new Response(data.stream().pipeThrough(new DecompressionStream('deflate-raw'))).text()
  } catch {
    throw new ApiError(DAMAGED)
  }
}

// Reading JSON of unknown shape.

type Obj = Record<string, unknown>

const obj = (v: unknown): Obj | undefined => (v && typeof v === 'object' && !Array.isArray(v) ? (v as Obj) : undefined)
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : [])
const str = (v: unknown): string | undefined => (typeof v === 'string' ? v : undefined)
const join = (a: string, b: string) => [a.trim(), b.trim()].filter(Boolean).join('\n\n')

/** Unix seconds, which may have a fraction. */
const seconds = (v: unknown) => (typeof v === 'number' && v > 0 ? Math.round(v * 1000) : undefined)

function date(v: unknown): number | undefined {
  const t = typeof v === 'string' || typeof v === 'number' ? new Date(v).getTime() : NaN
  return Number.isFinite(t) ? t : undefined
}
