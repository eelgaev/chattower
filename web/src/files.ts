import { ApiError, call, sent, type Block } from './api'
import { measure, wav } from './sound'

/** What a chat remembers about a file. The file itself is never saved on the server. */
export type Meta = { id: number; name: string; mime: string; size: number; /** Bytes of its text, and how many that is inside of JSON. */ text?: { size: number; json: number }; /** Sides of a picture or video. */ width?: number; height?: number; /** How long a recording or video is. */ seconds?: number }
export const metaOf = (b: Block) => b.meta as unknown as Meta

/** The files themselves, for as long as this page is open. */
const held = new Map<number, { file: Blob; text?: Blob; url?: string }>()
export const isHere = (m: Meta) => held.has(m.id)
/** An address that only works in this page. */
export function urlOf(m: Meta): string | undefined {
  const h = held.get(m.id)
  return h && (h.url ??= URL.createObjectURL(h.file))
}
/** All files that are here. The oldest of very many are left out. */
export const here = () => [...held.keys()].slice(-400)

/** What tools have read in a folder on this computer, which is never saved on the server either. */
const read = new Map<number, string>()
/** What such a tool said, if it still is in this page. `meta` is that of its result. */
export const readHere = (meta: Block['meta']) => read.get(Number((meta.held as { id: number } | undefined)?.id))
/** Keeps it here, and tells the server only how long it is. */
export async function tell(name: string, text: string, bad: boolean, room: number, signal: AbortSignal) {
  const bytes = new TextEncoder().encode(text.toWellFormed() || '(nothing)')
  // Cut at the beginning of a letter.
  let end = Math.min(room, bytes.length)
  while (end < bytes.length && (bytes[end]! & 0xc0) === 0x80) end--
  const words = new TextDecoder('utf-8', { ignoreBOM: true }).decode(bytes.subarray(0, end))
  const id = newId()
  const blob = new Blob([words])
  held.set(id, { file: blob, text: blob })
  read.set(id, words)
  await call('POST', 'folder/' + name, { id, size: blob.size, json: new Blob([JSON.stringify(words)]).size - 2, bad }, signal)
}

/** A part of a file that the user wants to ask about. */
export const quote = (name: string, text: string) => hold(name, new Blob([text], { type: 'text/plain' }), text.toWellFormed())

/** Sends files on to the model that asked for them. Each entry says which one, and whether only its text. */
export async function give(need: { name: string; files: [number, boolean][] }, signal: AbortSignal) {
  const parts = need.files.map(([id, text]) => { const h = held.get(id)!; return text ? h.text! : h.file })
  await handOver(need.name, new Blob(parts), signal)
}

/** Sends the bytes that the server waits for under this name. */
export async function handOver(name: string, body: Blob, signal: AbortSignal) {
  await fetch('/api/files/' + name, { method: 'POST', headers: { 'content-type': 'application/octet-stream' }, body, signal })
}

/** Longest side of a picture. Larger ones cost more and show the models nothing new. */
const SIDE = 2048
const LARGEST = 20 << 20
/** Recordings and videos may be larger. */
const LARGEST_MEDIA = 60 << 20
/** Longest recording that has to be turned into WAV, which then has 58 MB. */
const LONGEST = 1800
/** Videos that the servers can read, and what browsers and systems call them. */
const VIDEOS: [RegExp, string][] = [[/^video\/(mp4|x-m4v)$|\.(mp4|m4v)$/i, 'video/mp4'], [/^video\/webm$|\.webm$/i, 'video/webm'], [/^video\/quicktime$|\.mov$/i, 'video/quicktime']]

/** Gets a file ready for models. Pictures become PNG or JPEG without hidden data such as the place. */
export async function prepare(file: File): Promise<Meta> {
  if (!file.size) throw new ApiError('file_empty')
  if (file.type.startsWith('image/') && file.type !== 'image/svg+xml') {
    const { blob, width, height } = await picture(file)
    return { ...hold(file.name, blob), width, height }
  }
  if (file.type.startsWith('audio/') || /\.(mp3|wav|m4a|aac|ogg|oga|opus|flac)$/i.test(file.name)) return sound(file)
  const video = VIDEOS.find(([is]) => is.test(file.type || file.name))
  if (video) {
    const blob = new Blob([file], { type: video[1] })
    return { ...hold(file.name, blob), ...(await measure(blob, 'video')) }
  }
  if (file.type.startsWith('video/')) throw new ApiError('file_video')
  if (file.size > LARGEST) throw new ApiError('file_too_large')
  if (file.type === 'application/pdf' || /\.pdf$/i.test(file.name)) {
    // Most local models can't read PDFs, so they get the text in it.
    const text = await (await import('./pdf')).textOf(file).catch(() => '')
    return hold(file.name, new Blob([file], { type: 'application/pdf' }), text.trim() ? text : undefined)
  }
  const text = await textIn(file)
  return hold(file.name, new Blob([text], { type: 'text/plain' }), text)
}

/** Models see only the last five digits, so they have to be different in one page. */
function newId(): number {
  for (;;) {
    const id = Math.floor(Math.random() * 2 ** 35) * 100_000 + 10_000 + Math.floor(Math.random() * 90_000)
    if (![...held.keys()].some((k) => k % 100_000 === id % 100_000)) return id
  }
}

/** Collects a picture or video that a model makes. It comes as base64, in pieces of any length. */
export class Pieces {
  private bytes: Uint8Array<ArrayBuffer>[] = []
  private rest = ''
  add(piece: string | null) {
    if (piece === null) { this.bytes = []; this.rest = ''; return }
    const text = this.rest + piece
    const whole = text.length - (text.length % 4)
    this.rest = text.slice(whole)
    if (whole) this.bytes.push(Uint8Array.from(atob(text.slice(0, whole)), (c) => c.charCodeAt(0)))
  }
  /** Keeps it in this page, and gets ready for the next one. */
  keep(meta: Meta) {
    held.set(meta.id, { file: new Blob(this.bytes, { type: meta.mime }) })
    this.add(null)
  }
}

/** Every server takes MP3 and WAV, and models listen to 16,000 samples a second at most. */
async function sound(file: File): Promise<Meta> {
  if (/^audio\/(mpeg|mp3)$/.test(file.type) || /\.mp3$/i.test(file.name)) {
    const blob = new Blob([file], { type: 'audio/mpeg' })
    return { ...hold(file.name, blob), ...(await measure(blob, 'audio')) }
  }
  // Getting it ready takes many times its size in memory.
  if (file.size > 500 << 20) throw new ApiError('file_too_large')
  const { blob, seconds } = await wav(file, LONGEST).catch(() => { throw new ApiError('file_sound') })
  if (seconds > LONGEST) throw new ApiError('file_long')
  return { ...hold(file.name, blob), seconds: Math.ceil(seconds) }
}

function hold(name: string, file: Blob, words?: string): Meta {
  if (file.size > (/^(audio|video)\//.test(file.type) ? LARGEST_MEDIA : LARGEST)) throw new ApiError('file_too_large')
  const id = newId()
  const text = words === undefined ? undefined : new Blob([words])
  held.set(id, { file, text })
  return { id, name, mime: file.type, size: file.size, text: text && { size: text.size, json: new Blob([JSON.stringify(words)]).size - 2 } }
}

async function picture(file: File): Promise<{ blob: Blob; width: number; height: number }> {
  const image = await createImageBitmap(file).catch(() => { throw new ApiError('file_kind') })
  const scale = Math.min(1, SIDE / Math.max(image.width, image.height))
  const canvas = document.createElement('canvas')
  canvas.width = Math.max(1, Math.round(image.width * scale))
  canvas.height = Math.max(1, Math.round(image.height * scale))
  const c = canvas.getContext('2d')!
  const draw = () => c.drawImage(image, 0, 0, canvas.width, canvas.height)
  const { width, height } = canvas
  const save = (type: string) => new Promise<{ blob: Blob; width: number; height: number }>((ok, no) => canvas.toBlob((blob) => (blob ? ok({ blob, width, height }) : no(new ApiError('file_kind'))), type, 0.9))
  draw()
  // PNG keeps the small letters of screenshots sharp, but makes photos huge.
  if (file.type !== 'image/jpeg') {
    const png = await save('image/png')
    if (png.blob.size <= 2 << 20) return png
    // JPEG has no transparency and would turn it black.
    c.fillStyle = '#fff'
    c.fillRect(0, 0, canvas.width, canvas.height)
    draw()
  }
  return save('image/jpeg')
}

/** Puts a file into a project or a knowledge base, like `bases/3`, where it stays. Models read its text, so after a PDF comes the text in it. */
export async function store(place: string, file: File, largest: number) {
  if (!file.size) throw new ApiError('file_empty')
  if (file.size > largest) throw new ApiError('file_too_large')
  let [body, text] = [file as Blob, 0]
  if (file.type === 'application/pdf' || /\.pdf$/i.test(file.name)) {
    const words = new Blob([(await (await import('./pdf')).textOf(file).catch(() => '')).replaceAll('\0', '')])
    if (!words.size) throw new ApiError('pdf_empty')
    ;[body, text] = [new Blob([file, words]), words.size]
  } else {
    body = new Blob([await textIn(file).catch(() => { throw new ApiError('project_kind') })])
  }
  const headers = { 'content-type': 'application/octet-stream', 'x-file-name': encodeURIComponent(file.name.toWellFormed()) }
  await sent('POST', `${place}/files` + (text ? `?text=${text}` : ''), { headers, body })
}

/** Some Windows programs still write text as UTF-16. */
async function textIn(file: File): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer())
  const [a, b] = bytes
  const kind = a === 0xff && b === 0xfe ? 'utf-16le' : a === 0xfe && b === 0xff ? 'utf-16be' : 'utf-8'
  try {
    const text = new TextDecoder(kind, { fatal: true }).decode(bytes)
    if (text && !text.includes('\0')) return text
  } catch {} // not a text
  throw new ApiError('file_kind')
}

export function sizeText(n: number) {
  const [v, unit] = n < 1 << 20 ? [n / 1024, 'KB'] : [n / (1 << 20), 'MB']
  return `${v < 10 ? Math.max(v, 0.1).toFixed(1) : Math.round(v)} ${unit}`
}
