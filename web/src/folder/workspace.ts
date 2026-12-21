import { createContext, useSyncExternalStore } from 'react'
import { ApiError } from '../api'
import type { Meta } from '../files'
import { again, baseName, forget, keep, pick, recall, textOf, walk, type Disk } from './disk'

// The folder of a project while somebody works in it: its open files, and what models want to change.

/** One file that is open or that a model wants to change. */
export type Doc = {
  /** What is on the disk; `null` if the file isn't there yet. */
  disk: string | null
  /** The same with what the user has typed. */
  mine: string
  /** What a model made of it. `null` if it wants to delete the file. */
  wanted?: string | null
  /** Another program has changed the file too. */
  changed?: boolean
  /** A picture or something else that is no text. */
  other?: File
}
export type Place = { path: string; from: number; to: number; /** Changes each time, also for the same place. */ n: number }
const dirty = (d: Doc) => !d.other && d.mine !== (d.disk ?? '')
export const unsaved = dirty

/** The folder that is open next to a chat. */
export const Folder = createContext<Workspace | undefined>(undefined)

const gone = (e: unknown) => e instanceof DOMException && (e.name === 'NotFoundError' || e.name === 'TypeMismatchError')

export class Workspace {
  docs = new Map<string, Doc>()
  tabs: string[] = []
  active?: string
  /** Where the editor should go. */
  place?: Place
  /** What the user has marked in the open file. */
  marked?: { from: number; to: number }
  /** Goes up when files were added or deleted. */
  version = 0
  /** Puts something into the message that the user is writing. */
  onAsk?: (what: Meta | File) => void
  private files?: Promise<{ files: string[]; cut: boolean }>
  private paths = new Set<string>()
  private read = 0
  private timer?: ReturnType<typeof setTimeout>
  private listeners = new Set<() => void>()
  private count = 0
  private key: string
  disk: Disk

  constructor(key: string, disk: Disk) {
    this.key = key
    this.disk = disk
    void this.index()
    void this.restore()
  }

  subscribe = (f: () => void) => { this.listeners.add(f); return () => { this.listeners.delete(f) } }
  state = () => this.count
  private changed() {
    this.count++
    for (const f of this.listeners) f()
    // Only what isn't on the disk yet is remembered here.
    clearTimeout(this.timer)
    this.timer = setTimeout(() => {
      const open = [...this.docs].filter(([, d]) => dirty(d) || d.wanted !== undefined).map(([path, d]) => [path, { disk: d.disk, mine: d.mine, wanted: d.wanted }] as const)
      void (open.length ? keep('drafts', this.key, open) : forget('drafts', this.key))
    }, 500)
  }
  private async restore() {
    for (const [path, d] of await recall<[string, Doc][]>('drafts', this.key) ?? []) {
      if (this.docs.has(path)) continue
      const now = await this.onDisk(path).catch(() => undefined)
      if (now === undefined) continue
      const mine = d.mine === (d.disk ?? '') ? now ?? '' : d.mine
      this.docs.set(path, { disk: now, mine, wanted: d.wanted === mine ? undefined : d.wanted, changed: now !== d.disk && mine !== (now ?? '') })
      this.tabs.push(path)
      this.active ??= path
    }
    this.changed()
  }

  /** All files that git doesn't ignore. Other programs add some too, so it is read again after some seconds. */
  index(): Promise<{ files: string[]; cut: boolean }> {
    if (!this.files || Date.now() - this.read > 10_000) {
      this.read = Date.now()
      this.files = walk(this.disk).then((w) => { this.paths = new Set(w.files); this.count++; for (const f of this.listeners) f(); return w })
    }
    return this.files
  }
  /** Whether there is such a file, as far as is known right now. */
  has = (path: string) => this.paths.has(path) || this.docs.has(path)
  private moved() { this.version++; this.files = undefined }
  /** Other programs may have added or deleted files. */
  again() { this.moved(); this.changed(); void this.index() }

  /** What is on the disk: `null` if there is no such file, `undefined` if it is no text. */
  private async onDisk(path: string): Promise<string | null | undefined> {
    try { return await textOf(await this.disk.file(path)) } catch (e) { if (gone(e)) return null; throw e }
  }
  /** Takes over what other programs have done to an open file. */
  async refresh(path: string) {
    const d = this.docs.get(path)
    if (!d || d.other) return
    const now = await this.onDisk(path)
    if (now === undefined || now === d.disk || this.docs.get(path) !== d) return
    if (!dirty(d) && now !== null) { d.mine = now; if (d.wanted === now) delete d.wanted } else d.changed = true
    if (!d.changed || now === d.mine) { d.disk = now; d.changed = false }
    this.changed()
  }
  /** The text as a model sees it, with everything it wants to change and what the user hasn't saved. */
  async text(path: string): Promise<string | null | undefined> {
    const d = this.docs.get(path)
    if (!d) return this.onDisk(path)
    if (d.other) return undefined
    if (d.wanted !== undefined) return d.wanted
    await this.refresh(path)
    return d.disk === null && !d.mine ? null : d.mine
  }

  async open(path: string, from?: number, to = from) {
    if (!this.docs.has(path)) {
      const file = await this.disk.file(path)
      const text = await textOf(file)
      // Somebody may have opened it meanwhile.
      if (!this.docs.has(path)) this.docs.set(path, text === undefined ? { disk: null, mine: '', other: file } : { disk: text, mine: text })
    } else void this.refresh(path)
    if (!this.tabs.includes(path)) this.tabs.push(path)
    if (this.active !== path) this.marked = undefined
    this.active = path
    if (from) this.place = { path, from, to: to ?? from, n: this.count }
    this.changed()
  }
  create(path: string) {
    if (!this.docs.has(path)) this.docs.set(path, { disk: null, mine: '' })
    if (!this.tabs.includes(path)) this.tabs.push(path)
    this.active = path
    this.changed()
  }
  close(path: string) {
    const i = this.tabs.indexOf(path)
    this.tabs = this.tabs.filter((p) => p !== path)
    this.docs.delete(path)
    if (this.active === path) { this.active = this.tabs[Math.min(i, this.tabs.length - 1)]; this.marked = undefined }
    this.changed()
  }
  mark(from?: number, to?: number) {
    if (this.marked?.from === from && this.marked?.to === to) return
    this.marked = from && to ? { from, to } : undefined
    this.changed()
  }

  /** The user typed something, in the file or in what the model made of it. */
  type(path: string, text: string, wanted: boolean) {
    const d = this.docs.get(path)
    if (!d || (wanted ? d.wanted : d.mine) === text) return
    if (wanted) d.wanted = text
    else d.mine = text
    this.changed()
  }
  /** Keeps what a model wants, until the user has decided about it. */
  async propose(path: string, text: string | null) {
    if (!this.docs.has(path)) {
      const now = await this.onDisk(path)
      this.docs.set(path, { disk: now ?? null, mine: now ?? '' })
    }
    const d = this.docs.get(path)!
    const fresh = d.wanted === undefined
    if (text === d.mine && d.disk !== null) delete d.wanted
    else d.wanted = text
    if (!this.tabs.includes(path)) this.tabs.push(path)
    // Doesn't take the user away from something that they are writing.
    const at = this.active && this.docs.get(this.active)
    if (fresh && (!at || (!dirty(at) && at.wanted === undefined))) { this.active = path; this.marked = undefined }
    this.changed()
  }
  /** Whether closing it would lose something. */
  get pending(): boolean { return [...this.docs.values()].some((d) => dirty(d) || d.wanted !== undefined) }
  get wanted(): string[] { return [...this.docs].filter(([, d]) => d.wanted !== undefined).map(([path]) => path) }

  async accept(path: string) {
    const d = this.docs.get(path)
    if (!d || d.wanted === undefined) return
    if (d.wanted === null) {
      if (d.disk !== null) await this.disk.remove(path)
      this.moved()
      return this.close(path)
    }
    d.mine = d.wanted
    delete d.wanted
    this.changed()
    await this.save(path)
  }
  reject(path: string) {
    const d = this.docs.get(path)
    if (!d) return
    delete d.wanted
    if (d.disk === null && !d.mine) return this.close(path)
    this.changed()
  }
  /** Writes a file. If another program has changed it too, only with `anyway`. */
  async save(path: string, anyway = false) {
    const d = this.docs.get(path)
    if (!d || d.other) return
    const now = await this.onDisk(path)
    if (!anyway && now !== d.disk && now !== d.mine) {
      d.changed = true
      this.changed()
      throw new ApiError('folder_changed', baseName(path))
    }
    const text = d.mine
    await this.disk.write(path, text)
    if (d.disk === null) this.moved()
    d.disk = text
    d.changed = false
    this.changed()
  }
  /** Forgets what the user has typed, and takes the file as it is. */
  async reload(path: string) {
    const now = await this.onDisk(path)
    if (typeof now !== 'string') return this.close(path)
    const d = this.docs.get(path)!
    Object.assign(d, { disk: now, mine: now, changed: false })
    this.changed()
  }
  async remove(path: string) {
    await this.disk.remove(path)
    this.moved()
    if (this.docs.has(path)) this.close(path)
    else this.changed()
  }
}

// One for each project, for as long as this page is open.

type Known = { space?: Workspace; /** The folder that was open last time, which takes a click to open again. */ before?: string; asked?: boolean }
const known = new Map<string, Known>()
const watchers = new Set<() => void>()
const tell = () => { for (const f of watchers) f() }
const put = (key: string, k: Known) => { known.set(key, k); tell() }
const NONE: Known = {}

/** Projects are numbered by the server, and different users may share a browser. */
export const keyOf = (user: number, project: number) => `${user}-${project}`

/** The folder of a project, if one was chosen in this browser. */
export function useFolder(key: string | undefined): Known {
  const now = useSyncExternalStore((f) => { watchers.add(f); return () => { watchers.delete(f) } }, () => (key && known.get(key)) || NONE)
  if (key && !known.has(key)) {
    known.set(key, {})
    void again(key).then(async (f) => {
      if (!f || known.get(key)?.space) return
      const disk = await f.open(false).catch(() => undefined)
      put(key, disk ? { space: new Workspace(key, disk) } : { before: f.name })
    })
  }
  return now
}
export function connect(key: string, disk: Disk) { put(key, { space: new Workspace(key, disk) }) }
export async function choose(key: string) {
  const disk = await pick(key)
  if (disk) { await forget('drafts', key); connect(key, disk) }
}
export async function reopen(key: string) {
  const disk = await (await again(key))?.open(true)
  if (disk) connect(key, disk)
}
export async function leave(key: string) {
  await Promise.all([forget('folders', key), forget('drafts', key)])
  put(key, {})
}

/** Draws again whenever something in it changes. */
export function useSpace(space: Workspace | undefined) {
  return useSyncExternalStore(space?.subscribe ?? nothing, space?.state ?? zero)
}
const nothing = () => () => {}
const zero = () => 0

addEventListener('beforeunload', (e) => { if ([...known.values()].some((k) => [...(k.space?.docs.values() ?? [])].some(dirty))) e.preventDefault() })
addEventListener('focus', () => { for (const k of known.values()) if (k.space) { k.space.again(); for (const path of k.space.docs.keys()) void k.space.refresh(path).catch(() => {}) } })
