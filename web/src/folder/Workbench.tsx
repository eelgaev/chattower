import { CheckIcon, ChevronRightIcon, EllipsisVerticalIcon, FilePlusIcon, FolderXIcon, PanelLeftIcon, RefreshCwIcon, SaveIcon, SparklesIcon, Trash2Icon, XIcon } from 'lucide-react'
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactNode } from 'react'
import { ApiError } from '../api'
import { Button } from '../components/ui/button'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '../components/ui/dialog'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '../components/ui/dropdown-menu'
import { FieldGroup } from '../components/ui/field'
import { Input } from '../components/ui/input'
import { Spinner } from '../components/ui/spinner'
import { ErrorText } from '../ErrorText'
import { quote } from '../files'
import { Submit, Sure, sureOf, TextField, useWork } from '../forms'
import { t } from '../i18n'
import { IconButton } from '../IconButton'
import { cn } from '../lib/utils'
import { isDark, onTheme } from '../theme'
import { baseName, clean, dirName, hidden, type Entry } from './disk'
import { Changes, Models, Plain } from './Editor'
import { folderIcon, iconOf } from './icons'
import { leave, unsaved, useSpace, type Doc, type Workspace } from './workspace'

const asError = (e: unknown) => (e instanceof ApiError ? e : new ApiError('folder_failed', e instanceof Error ? e.message : String(e)))
/** Files that a search shows at most. */
const MOST = 200
/** Below this, the list covers the editor. */
const NARROW = 560

/** The folder of a project: its files, an editor, and what models want to change. */
export default function Workbench({ space, id, onAsked }: { space: Workspace; /** Under which the folder is remembered. */ id: string; /** Something was put into the message. */ onAsked: () => void }) {
  useSpace(space)
  const models = useMemo(() => new Models(space), [space])
  // The editors below let go of their texts a moment after this.
  useEffect(() => () => queueMicrotask(() => models.end()), [models])
  useEffect(() => { models.tidy() })
  const root = useRef<HTMLDivElement>(null)
  const [list, setList] = useState(true)
  const [error, setError] = useState<unknown>()
  const [making, setMaking] = useState(false)
  const [closing, setClosing] = useState<string>()
  const [leaving, setLeaving] = useState(false)
  const [rejecting, setRejecting] = useState(false)

  const run = useCallback((work: Promise<unknown> | void) => { setError(undefined); void Promise.resolve(work).catch((e: unknown) => setError(asError(e))) }, [])
  const open = useCallback((path: string) => {
    run(space.open(path))
    if (root.current!.clientWidth < NARROW) setList(false)
  }, [run, space])
  const ended = useCallback((path: string) => { const d = space.docs.get(path); if (d && (unsaved(d) || d.wanted !== undefined)) setClosing(path); else space.close(path) }, [space])

  const path = space.active
  const doc = path === undefined ? undefined : space.docs.get(path)
  const wanted = space.wanted
  /** Goes on with the next file that somebody has to look at. */
  const decide = async (how: 'accept' | 'reject', paths: string[]) => {
    for (const p of paths) await (how === 'accept' ? space.accept(p) : space.reject(p))
    const next = space.wanted[0]
    if (next) await space.open(next)
  }
  const ask = () => {
    if (!path || !doc) return
    if (doc.other) space.onAsk?.(doc.other)
    else {
      const [text, m] = [doc.wanted ?? doc.mine, space.marked]
      const part = m ? text.split('\n').slice(m.from - 1, m.to).join('\n') : text
      if (!part.trim()) return
      space.onAsk?.(quote(m ? `${path}:${m.from}${m.to > m.from ? '-' + m.to : ''}` : path, part.replaceAll('\r', '')))
    }
    onAsked()
  }
  const key = (e: KeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 's') {
      e.preventDefault()
      if (path && doc && doc.wanted === undefined && unsaved(doc)) run(space.save(path))
    }
  }
  return (
    <section ref={root} aria-label={t.folder} onKeyDownCapture={key} className="@container relative flex h-full min-h-0 min-w-0 flex-1 flex-col border-t bg-background">
      {wanted.length > 1 && (
        <div role="status" className="flex shrink-0 flex-wrap items-center gap-2 border-b bg-muted/50 px-3 py-1.5 text-sm">
          <span className="min-w-0 flex-1 font-medium">{t.toReview(wanted.length)}</span>
          <Button size="xs" variant="outline" onClick={() => setRejecting(true)}><XIcon data-icon="inline-start" />{t.rejectAll}</Button>
          <Button size="xs" onClick={() => run(decide('accept', wanted))}><CheckIcon data-icon="inline-start" />{t.acceptAll}</Button>
        </div>
      )}
      <div className="relative flex min-h-0 flex-1">
        {list && (
          <nav aria-label={t.files} className="flex w-60 shrink-0 flex-col border-e bg-sidebar @max-[560px]:absolute @max-[560px]:inset-0 @max-[560px]:z-20 @max-[560px]:w-full">
            <div className="flex h-9 shrink-0 items-center ps-3 pe-1">
              <h2 className="min-w-0 flex-1 truncate text-xs font-semibold" title={space.disk.name}><bdi>{space.disk.name}</bdi></h2>
              <IconButton label={t.newFile} size="icon-xs" onClick={() => setMaking(true)}><FilePlusIcon /></IconButton>
              <IconButton label={t.rereadFolder} size="icon-xs" onClick={() => space.again()}><RefreshCwIcon /></IconButton>
              <IconButton label={t.folderLeave} size="icon-xs" onClick={() => { if (space.pending) setLeaving(true); else void leave(id) }}><FolderXIcon /></IconButton>
            </div>
            <Tree space={space} onOpen={open} />
          </nav>
        )}
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex h-9 shrink-0 items-stretch border-b bg-sidebar">
            <IconButton label={t.fileList} className="m-1 shrink-0 self-center" size="icon-xs" aria-pressed={list} onClick={() => setList(!list)}><PanelLeftIcon className="rtl:rotate-180" /></IconButton>
            <Tabs space={space} onOpen={open} onClose={ended} />
          </div>
          {error !== undefined && <div className="flex shrink-0 items-start gap-1 p-2"><div className="min-w-0 flex-1"><ErrorText error={error} /></div><IconButton label={t.close} onClick={() => setError(undefined)}><XIcon /></IconButton></div>}
          {!path || !doc ? <p className="m-auto max-w-72 p-6 text-center text-sm text-balance text-muted-foreground">{t.openHint}</p> : <>
            <Bar space={space} path={path} doc={doc} onAsk={ask} onRun={run} onDecide={(how) => run(decide(how, [path]))} />
            {doc.other ? <Other file={doc.other} />
              : (
                <div dir="ltr" className="flex min-h-0 min-w-0 flex-1">
                  {typeof doc.wanted === 'string' ? <Changes key="changes" space={space} models={models} path={path} mine={doc.mine} wanted={doc.wanted} onAsk={ask} />
                    : <Plain key="file" space={space} models={models} path={path} mine={doc.mine} still={doc.wanted === null} onAsk={ask} />}
                </div>
              )}
          </>}
        </div>
      </div>
      {making && <NewFile space={space} onClose={() => setMaking(false)} />}
      <Sure open={closing !== undefined} onOpenChange={(o) => { if (!o) setClosing(undefined) }} title={t.closeUnsaved} hint={t.closeUnsavedHint} label={t.close} onDo={async () => space.close(closing!)} />
      <Sure open={leaving} onOpenChange={setLeaving} title={t.folderLeaveSure} hint={t.folderLeaveHint} label={t.folderLeave} onDo={() => leave(id)} />
      <Sure open={rejecting} onOpenChange={setRejecting} title={t.rejectSure} hint={t.rejectHint} label={t.rejectAll} onDo={() => decide('reject', space.wanted)} />
    </section>
  )
}

const useDark = () => useSyncExternalStore(onTheme, isDark)
function Icon({ path }: { path: string }) {
  return <img src={iconOf(path, useDark())} alt="" className="size-4 shrink-0" />
}
/** Says that a file isn't saved, or that a model wants to change it. */
function Dot({ doc }: { doc?: Doc }) {
  const what = !doc ? undefined : doc.wanted !== undefined ? t.markWanted : unsaved(doc) ? t.markUnsaved : undefined
  return what && <span role="img" aria-label={what} title={what} className={cn('size-2 shrink-0 rounded-full', doc!.wanted !== undefined ? 'bg-primary' : 'border border-current')} />
}

function Tabs({ space, onOpen, onClose }: { space: Workspace; onOpen: (path: string) => void; onClose: (path: string) => void }) {
  useSpace(space)
  const row = useRef<HTMLDivElement>(null)
  useEffect(() => { row.current?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' }) }, [space.active])
  const same = space.tabs.map(baseName)
  return (
    <div ref={row} dir="ltr" className="flex min-w-0 flex-1 overflow-x-auto [scrollbar-width:none]">
      {space.tabs.map((path, i) => {
        const name = same[i]!
        const now = path === space.active
        return (
          <div key={path} aria-current={now || undefined} className={cn('group/tab flex shrink-0 items-center gap-1 border-e ps-2.5 pe-1 text-xs', now ? 'bg-background' : 'text-muted-foreground hover:bg-muted')} onAuxClick={(e) => { if (e.button === 1) onClose(path) }}>
            <button type="button" title={path} className="flex h-full items-center gap-1.5 outline-none focus-visible:underline" onClick={() => onOpen(path)}>
              <Icon path={path} />
              <span className={cn('max-w-40 truncate', space.docs.get(path)?.wanted === null && 'line-through')}>{name}</span>
              {/* Two files with the same name differ in their folder. */}
              {same.indexOf(name) !== same.lastIndexOf(name) && <span className="max-w-28 truncate opacity-70">{dirName(path) || './'}</span>}
              <Dot doc={space.docs.get(path)} />
            </button>
            <Button type="button" variant="ghost" size="icon-xs" className="size-5" aria-label={t.closeFile.replace('{name}', () => name)} onClick={() => onClose(path)}><XIcon /></Button>
          </div>
        )
      })}
    </div>
  )
}

/** What can be done with the open file. */
function Bar({ space, path, doc, onAsk, onRun, onDecide }: { space: Workspace; path: string; doc: Doc; onAsk: () => void; onRun: (work: Promise<unknown>) => void; onDecide: (how: 'accept' | 'reject') => void }) {
  const [deleting, setDeleting] = useState(false)
  const wants = doc.wanted !== undefined
  const note = doc.wanted === null ? t.wantsDelete : wants ? (doc.disk === null ? t.wantsNew : t.wantsChange) : undefined
  const marked = space.marked
  return (
    <div className="shrink-0 border-b">
      <div className="flex min-h-9 flex-wrap items-center gap-1 px-2 py-1">
        <span dir="ltr" title={path} className="flex min-w-0 flex-1 basis-32 text-xs text-muted-foreground"><span className="truncate">{dirName(path) && dirName(path) + '/'}</span><span className="shrink-0 text-foreground">{baseName(path)}</span></span>
        <Button size="xs" variant="ghost" title={`${marked ? t.askLines(marked.from, marked.to) : t.askFile} (Ctrl+L)`} aria-label={marked ? t.askLines(marked.from, marked.to) : t.askFile} onClick={onAsk}><SparklesIcon data-icon="inline-start" />{t.askAi}{marked && <span dir="ltr" className="text-muted-foreground">{marked.from}{marked.to > marked.from && `–${marked.to}`}</span>}</Button>
        {!wants && !doc.other && <Button size="xs" variant="outline" disabled={!unsaved(doc)} title="Ctrl+S" onClick={() => onRun(space.save(path))}><SaveIcon data-icon="inline-start" />{space.disk.writable ? t.save : t.download}</Button>}
        {!wants && doc.disk !== null && space.disk.writable && (
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button variant="ghost" size="icon-xs" aria-label={t.fileMore} title={t.fileMore} />}><EllipsisVerticalIcon /></DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-auto">
              <DropdownMenuItem variant="destructive" onClick={() => setDeleting(true)}><Trash2Icon />{t.deleteFile}</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
      </div>
      {(note || doc.changed) && (
        <div role="status" className="flex flex-wrap items-center gap-2 bg-muted/50 px-3 py-1.5 text-xs">
          <span className="min-w-0 flex-1">{doc.changed ? t.changedElsewhere : note}</span>
          {wants && <span className="flex gap-1">
            <Button size="xs" variant="outline" onClick={() => onDecide('reject')}><XIcon data-icon="inline-start" />{t.reject}</Button>
            <Button size="xs" onClick={() => onDecide('accept')}><CheckIcon data-icon="inline-start" />{t.accept}</Button>
          </span>}
          {doc.changed && !wants && <><Button size="xs" variant="outline" onClick={() => onRun(space.reload(path))}>{t.loadAgain}</Button><Button size="xs" variant="outline" onClick={() => onRun(space.save(path, true))}>{t.overwrite}</Button></>}
        </div>
      )}
      <Sure open={deleting} onOpenChange={setDeleting} title={sureOf(baseName(path))} label={t.deleteFile} onDo={() => space.remove(path).catch((e: unknown) => { throw asError(e) })} />
    </div>
  )
}

/** A file that is no text. */
function Other({ file }: { file: File }) {
  const [url, setUrl] = useState<string>()
  useEffect(() => {
    if (!file.type.startsWith('image/')) return setUrl(undefined)
    const made = URL.createObjectURL(file)
    setUrl(made)
    return () => URL.revokeObjectURL(made)
  }, [file])
  if (!url) return <p className="m-auto max-w-72 p-6 text-center text-sm text-balance text-muted-foreground">{t.notText}</p>
  return <div className="min-h-0 flex-1 overflow-auto p-4"><img src={url} alt={file.name} className="mx-auto max-w-full rounded-md bg-muted" /></div>
}

function Tree({ space, onOpen }: { space: Workspace; onOpen: (path: string) => void }) {
  const [query, setQuery] = useState('')
  const [found, setFound] = useState<string[]>()
  const [shown, setShown] = useState<ReadonlySet<string>>(new Set())
  const { active } = space
  // The open file is always in sight.
  useEffect(() => {
    if (!active) return
    const above = active.split('/').slice(0, -1).map((_, i, all) => all.slice(0, i + 1).join('/'))
    setShown((s) => (above.every((p) => s.has(p)) ? s : new Set([...s, ...above])))
  }, [active])
  useEffect(() => {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean)
    if (!words.length) return setFound(undefined)
    let on = true
    void space.index().then(({ files }) => { if (on) setFound(files.filter((f) => words.every((w) => f.toLowerCase().includes(w))).sort((a, b) => Number(baseName(b).toLowerCase().includes(words[0]!)) - Number(baseName(a).toLowerCase().includes(words[0]!))).slice(0, MOST)) })
    return () => { on = false }
  }, [query, space, space.version])
  const flip = (path: string) => setShown((s) => { const next = new Set(s); if (!next.delete(path)) next.add(path); return next })
  const key = (e: KeyboardEvent) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
    const all = [...e.currentTarget.querySelectorAll<HTMLElement>('input, [data-file]')]
    const next = all[all.indexOf(document.activeElement as HTMLElement) + (e.key === 'ArrowDown' ? 1 : -1)]
    if (next) { e.preventDefault(); next.focus() }
  }
  return (
    <div className="flex min-h-0 flex-1 flex-col" onKeyDown={key}>
      <div className="px-2 pb-2"><Input type="search" className="h-7 text-xs" placeholder={t.findFile} aria-label={t.findFile} value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter' && found?.[0]) onOpen(found[0]) }} /></div>
      <div dir="ltr" className="min-h-0 flex-1 overflow-y-auto px-1 pb-4">
        {found ? (found.length ? <ul>{found.map((path) => <li key={path}><FileRow space={space} path={path} depth={0} where onOpen={onOpen} /></li>)}</ul> : <p dir="auto" className="px-2 text-xs text-muted-foreground">{t.noHits}</p>)
          : <Branch space={space} dir="" depth={0} shown={shown} onFlip={flip} onOpen={onOpen} />}
      </div>
    </div>
  )
}

const row = 'flex h-6.5 w-full items-center gap-1.5 rounded-md pe-2 text-start text-xs outline-none hover:bg-sidebar-accent focus-visible:ring-2 focus-visible:ring-ring/50'
const indent = (depth: number) => ({ paddingLeft: 6 + depth * 12 })

function FileRow({ space, path, depth, where, onOpen }: { space: Workspace; path: string; depth: number; /** Says the folder too. */ where?: boolean; onOpen: (path: string) => void }) {
  const doc = space.docs.get(path)
  const now = space.active === path
  return (
    <button type="button" data-file={path} aria-current={now || undefined} title={path} className={cn(row, now && 'bg-sidebar-accent font-medium')} style={indent(depth)} onClick={() => onOpen(path)}>
      {!where && <span className="w-3 shrink-0" />}
      <Icon path={path} />
      <span className={cn('truncate', where ? 'shrink-0 max-w-full' : 'flex-1', doc?.wanted === null && 'line-through')}>{baseName(path)}</span>
      {where && <span className="min-w-0 flex-1 truncate text-muted-foreground">{dirName(path)}</span>}
      <Dot doc={doc} />
    </button>
  )
}

/** One folder. It is read when somebody opens it. */
function Branch({ space, dir, depth, shown, onFlip, onOpen }: { space: Workspace; dir: string; depth: number; shown: ReadonlySet<string>; onFlip: (path: string) => void; onOpen: (path: string) => void }) {
  const [list, setList] = useState<Entry[]>()
  const { version, disk } = space
  useEffect(() => {
    let on = true
    void disk.list(dir).catch(() => []).then((all) => { if (on) setList(all.filter((e) => !hidden(e.path))) })
    return () => { on = false }
  }, [disk, dir, version])
  if (!list) return <Spinner className="m-1.5 size-3.5" />
  // Files that a model wants to add are only here so far.
  const fresh = [...space.docs].filter(([path, d]) => d.disk === null && !d.other && dirName(path) === dir && !list.some((e) => e.path === path)).map(([path]) => path)
  const line = (e: Entry): ReactNode => {
    if (!e.dir) return <FileRow space={space} path={e.path} depth={depth} onOpen={onOpen} />
    const open = shown.has(e.path)
    return <>
      <button type="button" data-file={e.path} aria-expanded={open} className={row} style={indent(depth)} onClick={() => onFlip(e.path)}>
        <ChevronRightIcon className={cn('size-3 shrink-0 text-muted-foreground transition-transform', open && 'rotate-90')} />
        <img src={folderIcon(open)} alt="" className="size-4 shrink-0" />
        <span className="truncate">{e.name}</span>
      </button>
      {open && <Branch space={space} dir={e.path} depth={depth + 1} shown={shown} onFlip={onFlip} onOpen={onOpen} />}
    </>
  }
  return <ul>{list.map((e) => <li key={e.path}>{line(e)}</li>)}{fresh.map((path) => <li key={path}><FileRow space={space} path={path} depth={depth} onOpen={onOpen} /></li>)}</ul>
}

function NewFile({ space, onClose }: { space: Workspace; onClose: () => void }) {
  const [path, setPath] = useState(space.active && dirName(space.active) ? dirName(space.active) + '/' : '')
  const work = useWork()
  const make = async () => {
    const at = clean(path)
    if (!at || path.trim().endsWith('/')) throw new ApiError('folder_path')
    try {
      if (await space.text(at) === null) {
        space.create(at)
        if (space.disk.writable) await space.save(at)
      } else await space.open(at)
    } catch (e) { throw asError(e) }
    onClose()
  }
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent>
        <DialogHeader><DialogTitle>{t.newFile}</DialogTitle></DialogHeader>
        <form onSubmit={work.submit(make)}>
          <FieldGroup>
            <TextField label={t.newFilePath} dir="ltr" autoFocus required spellCheck={false} autoComplete="off" placeholder="src/main.js" value={path} onChange={(e) => setPath(e.target.value)} />
            <Submit work={work} label={t.newFile} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}
