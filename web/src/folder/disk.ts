import ignore, { type Ignore } from 'ignore'

// A folder on the user's computer. The browser reads and writes it; the server never gets the folder, only what a model reads in it.

export type Entry = { name: string; path: string; dir: boolean }
export type Disk = {
  name: string
  /** Otherwise the browser only lends us a copy, and changed files are downloaded. */
  writable: boolean
  list: (dir: string) => Promise<Entry[]>
  file: (path: string) => Promise<File>
  write: (path: string, text: string) => Promise<void>
  remove: (path: string) => Promise<void>
}

// Not yet in TypeScript's own types.
type Mode = { mode: 'read' | 'readwrite' }
type Handle = FileSystemDirectoryHandle & { queryPermission?: (m: Mode) => Promise<PermissionState>; requestPermission?: (m: Mode) => Promise<PermissionState>; entries: () => AsyncIterable<[string, FileSystemHandle]> }
declare global { interface Window { showDirectoryPicker?: (o: Mode & { id?: string }) => Promise<Handle> } }

/** Only Chrome and its relatives can write, and only on https or localhost. */
export const canWrite = () => !!window.showDirectoryPicker

const byName = (a: Entry, b: Entry) => Number(b.dir) - Number(a.dir) || a.name.localeCompare(b.name, undefined, { numeric: true })
const inside = (dir: string, name: string) => (dir ? `${dir}/${name}` : name)
const split = (path: string) => { const at = path.lastIndexOf('/'); return [path.slice(0, Math.max(at, 0)), path.slice(at + 1)] as const }
export const baseName = (path: string) => split(path)[1]
export const dirName = (path: string) => split(path)[0]

function real(root: Handle): Disk {
  const dir = async (path: string, create = false) => {
    let at: FileSystemDirectoryHandle = root
    for (const name of path.split('/').filter(Boolean)) at = await at.getDirectoryHandle(name, { create })
    return at
  }
  return {
    name: root.name,
    writable: true,
    async list(path) {
      const all: Entry[] = []
      for await (const [name, h] of (await dir(path) as Handle).entries()) all.push({ name, path: inside(path, name), dir: h.kind === 'directory' })
      return all.sort(byName)
    },
    async file(path) { const [d, name] = split(path); return (await (await dir(d)).getFileHandle(name)).getFile() },
    async write(path, text) {
      const [d, name] = split(path)
      // The browser writes to a copy first, which takes the place of the file when it is complete.
      const to = await (await (await dir(d, true)).getFileHandle(name, { create: true })).createWritable()
      await to.write(text)
      await to.close()
    },
    async remove(path) { const [d, name] = split(path); await (await dir(d)).removeEntry(name) },
  }
}

/** What an ordinary file chooser returns for a folder. */
export function lent(files: Iterable<File>): Disk {
  const all = new Map<string, File>()
  let name = ''
  for (const f of files) {
    const [top, ...rest] = f.webkitRelativePath.split('/')
    name ||= top ?? ''
    all.set(rest.join('/'), f)
  }
  return {
    name,
    writable: false,
    async list(dir) {
      const found = new Map<string, Entry>()
      const start = dir ? dir + '/' : ''
      for (const path of all.keys()) {
        if (!path.startsWith(start)) continue
        const [name, more] = path.slice(start.length).split('/', 2)
        found.set(name!, { name: name!, path: inside(dir, name!), dir: more !== undefined })
      }
      return [...found.values()].sort(byName)
    },
    async file(path) { const f = all.get(path); if (!f) throw new DOMException(path, 'NotFoundError'); return f },
    async write(path, text) {
      const f = new File([text], baseName(path), { type: 'text/plain' })
      all.set(path, f)
      const a = document.createElement('a')
      a.href = URL.createObjectURL(f)
      a.download = f.name
      a.click()
      setTimeout(() => URL.revokeObjectURL(a.href), 60_000)
    },
    async remove(path) { all.delete(path) },
  }
}

// What this browser remembers about the folder of a project: where it is, and changes that nobody has decided about.

const idb = new Promise<IDBDatabase>((ok, no) => {
  const r = indexedDB.open('folders', 1)
  r.onupgradeneeded = () => { r.result.createObjectStore('folders'); r.result.createObjectStore('drafts') }
  r.onsuccess = () => ok(r.result)
  r.onerror = () => no(r.error)
})
idb.catch(() => {}) // private windows may have none
type Shelf = 'folders' | 'drafts'
const turn = async <T>(shelf: Shelf, mode: IDBTransactionMode, f: (s: IDBObjectStore) => IDBRequest<T>) => {
  const r = f((await idb).transaction(shelf, mode).objectStore(shelf))
  return new Promise<T>((ok, no) => { r.onsuccess = () => ok(r.result); r.onerror = () => no(r.error) })
}
export const keep = (shelf: Shelf, key: string, value: unknown) => turn(shelf, 'readwrite', (s) => s.put(value, key)).then(() => {}, () => {})
export const forget = (shelf: Shelf, key: string) => turn(shelf, 'readwrite', (s) => s.delete(key)).then(() => {}, () => {})
export const recall = <T>(shelf: Shelf, key: string) => turn<T | undefined>(shelf, 'readonly', (s) => s.get(key)).catch(() => undefined)

const ALL: Mode = { mode: 'readwrite' }
/** Lets the user choose a folder. `undefined` if they didn't. */
export async function pick(key: string): Promise<Disk | undefined> {
  const root = await window.showDirectoryPicker!({ ...ALL, id: 'project' }).catch((e: unknown) => { if (e instanceof DOMException && e.name === 'AbortError') return undefined; throw e })
  if (!root) return
  await keep('folders', key, root)
  return real(root)
}
/** The folder that was chosen before. After some time browsers want to hear again that it's fine, which takes a click. */
export async function again(key: string): Promise<{ name: string; open: (asked: boolean) => Promise<Disk | undefined> } | undefined> {
  const root = await recall<Handle>('folders', key)
  if (!root?.queryPermission) return
  return { name: root.name, open: async (asked) => ((await (asked ? root.requestPermission! : root.queryPermission!).call(root, ALL)) === 'granted' ? real(root) : undefined) }
}

/** Git's own folder is never shown or touched: what is written there can run as a program. */
export const hidden = (path: string) => path.split('/').some((p) => /^\.git$/i.test(p))
/** Models don't get these, whatever they ask for. The user can still add one to a message. */
export function secret(path: string): boolean {
  const name = baseName(path).toLowerCase()
  if (/^\.env(\.|$)/.test(name)) return !/\.(example|sample|template|dist)$/.test(name)
  return /\.(pem|key|p12|pfx|jks|keystore|kdbx|ppk)$/.test(name) || /^id_(rsa|dsa|ecdsa|ed25519)$/.test(name) || /^(\.npmrc|\.netrc|_netrc|\.pypirc|\.git-credentials|\.htpasswd|credentials|credentials\.json|secrets\.(json|ya?ml|toml))$/.test(name)
    || path.split('/').some((p) => /^\.(ssh|gnupg|aws|kube)$/i.test(p))
}
/** Cleans a path from a model. `undefined` if it leads out of the folder, or where nobody should write, or if it would look like another one. */
export function clean(path: unknown): string | undefined {
  if (typeof path !== 'string') return
  const parts = path.trim().replaceAll('\\', '/').split('/').filter((p) => p && p !== '.')
  if (/^([a-z]:)?[\\/]/i.test(path.trim()) || parts.includes('..') || /[\0-\x1f\u200e\u200f\u202a-\u202e\u2066-\u2069]/.test(path)) return
  const all = parts.join('/')
  return hidden(all) ? undefined : all
}

/** Too many to be something that people write. */
const HEAVY = ['node_modules', '.venv', '__pycache__', '.cache', '.DS_Store', 'Thumbs.db']
/** Files that are looked through at most. */
const MOST = 20_000

/** Which files a folder has, without those that git ignores. */
export async function walk(disk: Disk): Promise<{ files: string[]; cut: boolean }> {
  const files: string[] = []
  const rules = new Map<string, Ignore>()
  const ignored = (path: string, dir: boolean) => {
    for (const [at, r] of rules) if ((!at || path.startsWith(at + '/')) && r.ignores((at ? path.slice(at.length + 1) : path) + (dir ? '/' : ''))) return true
    return false
  }
  let level = ['']
  while (level.length) {
    const next: string[] = []
    // Some at the same time, because each one waits for the disk.
    for (let i = 0; i < level.length; i += 16) {
      const lists = await Promise.all(level.slice(i, i + 16).map(async (dir) => {
        const all = await disk.list(dir).catch(() => [])
        if (all.some((e) => e.name === '.gitignore' && !e.dir)) {
          const text = await disk.file(inside(dir, '.gitignore')).then((f) => f.text(), () => '')
          rules.set(dir, ignore().add(text))
        }
        return all
      }))
      for (const e of lists.flat()) {
        if (hidden(e.path) || HEAVY.includes(e.name) || ignored(e.path, e.dir)) continue
        if (e.dir) next.push(e.path)
        else if (files.push(e.path) >= MOST) return { files, cut: true }
      }
    }
    level = next
  }
  return { files: files.sort(), cut: false }
}

/** Largest file that is shown and searched. */
export const LARGEST = 2 << 20
/** The text of a file, exactly as it is. `undefined` if it is none, or too long. */
export async function textOf(f: File): Promise<string | undefined> {
  if (f.size > LARGEST) return
  try {
    const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(await f.arrayBuffer())
    return text.includes('\0') ? undefined : text
  } catch { return undefined }
}
