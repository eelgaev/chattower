import { clean, hidden, secret } from './disk'
import type { Found, Job } from './search.worker'
import type { Workspace } from './workspace'

// What models can do in the folder. The server asks, and this page does it. Nothing is written to the disk here:
// changes wait until the user has looked at them. The answers are for the model, so they are in English.

/** The answer to a call; `bad` if it didn't work. */
export type Said = { text: string; bad?: boolean }
type Args = Record<string, unknown>
const bad = (text: string): Said => ({ text, bad: true })
const PATH = 'This path is not in the folder. Give one from a search or a list, like src/main.js.'
const PRIVATE = 'This file can hold passwords or keys, so the app does not show it to models. The user can add it to a message.'
const MISSING = 'There is no such file. Give the path from a search or from list_folder.'

export async function run(space: Workspace, name: string, args: Args, room: number): Promise<Said> {
  try {
    switch (name) {
      case 'list_folder': return await list(space, args, room)
      case 'search_folder': return await search(space, args, room)
      case 'read_folder_file': return await read(space, args, room)
      case 'edit_folder_file': case 'write_folder_file': case 'delete_folder_file': return await change(space, name, args)
      default: return bad('There is no tool with this name.')
    }
  } catch (e) { return bad(`The folder could not be read: ${e instanceof Error ? e.message : e}`) }
}

/** What models want to add or delete is there or gone for them. */
async function paths(space: Workspace) {
  const { files, cut } = await space.index()
  const all = new Set(files)
  for (const [path, d] of space.docs) {
    if (d.wanted === null) all.delete(path)
    else if (d.wanted !== undefined) all.add(path)
  }
  return { files: [...all].sort(), cut }
}
const fitting = (lines: string[], room: number) => {
  let out = ''
  for (const [i, l] of lines.entries()) {
    if (new Blob([out, l]).size > room - 100) return `${out}… and ${lines.length - i} more. Ask for less, like one folder.\n`
    out += l + '\n'
  }
  return out
}

async function list(space: Workspace, { path, name }: Args, room: number): Promise<Said> {
  const at = clean(path ?? '')
  if (at === undefined) return bad(PATH)
  const { files, cut } = await paths(space)
  const below = files.filter((f) => !at || f.startsWith(at + '/') || f === at)
  const more = cut ? 'The folder has too many files, so some are missing here.\n' : ''
  if (typeof name === 'string' && name.trim()) {
    const found = below.filter((f) => f.toLowerCase().includes(name.trim().toLowerCase()))
    return { text: (found.length ? fitting(found, room) : 'No file has this in its path.\n') + more }
  }
  // Folders with how many files they have, then the files.
  const [dirs, here] = [new Map<string, number>(), [] as string[]]
  for (const f of below) {
    const rest = at ? f.slice(at.length + 1) : f
    const i = rest.indexOf('/')
    if (i < 0) here.push(rest || f)
    else dirs.set(rest.slice(0, i), (dirs.get(rest.slice(0, i)) ?? 0) + 1)
  }
  const lines = [...[...dirs].map(([d, n]) => `${d}/ (${n} ${n === 1 ? 'file' : 'files'})`), ...here]
  return lines.length ? { text: fitting(lines, room) + more } : bad('There is nothing here. Files that git ignores are left out.')
}

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
/** Files that are no text, so there is no need to open them. */
const BINARY = /\.(png|jpe?g|gif|webp|ico|bmp|avif|heic|pdf|zip|gz|xz|zst|bz2|7z|rar|jar|war|mp[34]|m4[av]|mov|webm|wav|ogg|flac|woff2?|ttf|otf|eot|exe|dll|so|dylib|a|o|class|pyc|wasm|bin|iso|img|sqlite3?|db)$/i

async function search(space: Workspace, { query, path }: Args, room: number): Promise<Said> {
  if (typeof query !== 'string' || !query.trim()) return bad('The query is missing.')
  const at = clean(path ?? '')
  if (at === undefined) return bad(PATH)
  let pattern = query
  try { new RegExp(query, 'iu') } catch { pattern = escape(query) }
  const { files, cut } = await paths(space)
  const below = files.filter((f) => (!at || f.startsWith(at + '/') || f === at) && !secret(f) && !BINARY.test(f))
  const worker = new Worker(new URL('./search.worker.ts', import.meta.url), { type: 'module' })
  const end = Date.now() + 40_000
  const look = (job: Job) => new Promise<Found | undefined>((ok) => {
    const timer = setTimeout(() => ok(undefined), Math.max(0, Math.min(8000, end - Date.now())))
    worker.onmessage = (e: MessageEvent<Found>) => { clearTimeout(timer); ok(e.data) }
    worker.onerror = () => { clearTimeout(timer); ok(undefined) }
    worker.postMessage(job)
  })
  const out: string[] = []
  let left = 200
  let late = false
  try {
    for (let i = 0; i < below.length && left > 0; i += 40) {
      const texts = await Promise.all(below.slice(i, i + 40).map(async (path) => ({ path, text: await space.text(path).catch(() => null) })))
      const found = await look({ pattern, most: left, files: texts.filter((t): t is { path: string; text: string } => typeof t.text === 'string') })
      if (!found) { late = true; break }
      for (const f of found) { left -= f.lines.length; out.push(`${f.path}\n${f.lines.map(([n, l]) => `${n}: ${l}`).join('\n')}\n`) }
    }
  } finally { worker.terminate() }
  const more = (late ? 'It took too long, so this is not all. Search for something simpler, or in one folder.\n' : '') + (left <= 0 ? 'There is more. Search for something rarer, or in one folder.\n' : '') + (cut ? 'The folder has too many files, so some were left out.\n' : '')
  return { text: (out.length ? fitting(out, room - more.length) : late ? '' : 'Nothing was found. Try another word, or look at the files.\n') + more }
}

async function read(space: Workspace, { file, from_line }: Args, room: number): Promise<Said> {
  const path = clean(file)
  if (!path) return bad(PATH)
  if (secret(path)) return bad(PRIVATE)
  const text = await space.text(path)
  if (text === null) return bad(MISSING)
  if (text === undefined) return bad('This is no text, or it is larger than 2 MB.')
  const lines = text.split('\n')
  if (lines.at(-1) === '') lines.pop()
  const from = Math.max(1, Math.floor(Number(from_line) || 1))
  if (from > Math.max(1, lines.length)) return bad(`The file has only ${lines.length} lines.`)
  let [size, to] = [200 + 2 * path.length, from - 1]
  while (to < lines.length) {
    size += new Blob([lines[to]!]).size + 1
    if (size > room && to >= from) break
    to++
  }
  return { text: `${path}, lines ${from} to ${to} of ${lines.length}${to < lines.length ? `. Go on with from_line ${to + 1}` : ''}:\n${lines.slice(from - 1, to).join('\n').replaceAll('\r', '')}\n` }
}

/** Where a text is in a file. Models write line ends as \n, whatever the file has. */
export function replace(text: string, before: string, after: string, all: boolean): string | Said {
  if (text.includes('\r\n')) { before = before.replace(/\r?\n/g, '\r\n'); after = after.replace(/\r?\n/g, '\r\n') }
  const parts = text.split(before)
  if (parts.length < 2) return bad('old_text is not in the file. Read the file again, and copy the lines exactly, with all spaces.')
  if (parts.length > 2 && !all) return bad(`old_text is in the file ${parts.length - 1} times. Give more lines around it so that it is there only once, or set all.`)
  return parts.join(after)
}

async function change(space: Workspace, name: string, { file, old_text, new_text, content, all }: Args): Promise<Said> {
  const path = clean(file)
  if (!path || hidden(path)) return bad(PATH)
  if (secret(path)) return bad(PRIVATE)
  const text = await space.text(path)
  if (text === undefined) return bad('This is no text, or it is larger than 2 MB.')
  if (name === 'write_folder_file') {
    if (typeof content !== 'string') return bad('The content is missing.')
    // A file keeps the line ends that it has.
    await space.propose(path, text?.includes('\r\n') ? content.replace(/\r?\n/g, '\r\n') : content)
    return { text: text === null ? `${path} is a new file now. The user sees it and decides if it stays.` : `${path} is replaced. The user sees the differences and decides if they stay.` }
  }
  if (text === null) return bad(MISSING)
  if (name === 'delete_folder_file') {
    await space.propose(path, null)
    return { text: `${path} will be deleted if the user agrees.` }
  }
  if (typeof old_text !== 'string' || !old_text || typeof new_text !== 'string') return bad('old_text and new_text are both needed. To add lines, give a line next to them in both.')
  const next = replace(text, old_text, new_text, all === true)
  if (typeof next !== 'string') return next
  if (next === text) return bad('old_text and new_text are the same.')
  await space.propose(path, next)
  return { text: `Changed in ${path}. The user sees the differences and decides if they stay.` }
}

/** What a code block in a reply wants to change, for models that have no tools: `path` comes after its language. */
export async function apply(space: Workspace, path: string, code: string): Promise<Said> {
  const at = clean(path)
  if (!at || secret(at)) return bad(PATH)
  const changes = [...code.matchAll(/^<{5,} ?SEARCH\r?\n([\s\S]*?)^={5,}\r?\n([\s\S]*?)^>{5,} ?REPLACE/gm)]
  if (!changes.length) return change(space, 'write_folder_file', { file: at, content: code.endsWith('\n') ? code : code + '\n' })
  let text = await space.text(at)
  for (const [, before, after] of changes) {
    if (!before!.trim() && !text) { text = after!; continue }
    if (typeof text !== 'string') return bad(MISSING)
    const next = replace(text, before!, after!, false)
    if (typeof next !== 'string') return next
    text = next
  }
  await space.propose(at, text!)
  return { text: at }
}
