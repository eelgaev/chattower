import { ArrowDownToLineIcon, ArrowUpIcon, BotIcon, ClockIcon, Columns2Icon, PencilIcon, SquareIcon, XIcon } from 'lucide-react'
import { useEffect, useRef, useState, type DragEvent, type FormEvent, type KeyboardEvent } from 'react'
import { ApiError, call, type Chat, type Choice, type Effort, type Mixed, type Project, type Server, type Usable, type User } from './api'
import { Drafts, type Draft } from './Attachments'
import { Beside, ColumnHead, type Column } from './Beside'
import { useCompact } from './Compact'
import { Button } from './components/ui/button'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia } from './components/ui/empty'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupTextarea } from './components/ui/input-group'
import { Item, ItemActions, ItemContent, ItemGroup, ItemMedia, ItemTitle } from './components/ui/item'
import { ErrorText } from './ErrorText'
import { isHere, metaOf, prepare, type Meta } from './files'
import { Folder, type Workspace } from './folder/workspace'
import { Sure } from './forms'
import { t } from './i18n'
import { ContextCard, ContextRing, fillOf } from './Context'
import { cn } from './lib/utils'
import { MixedMenu } from './Mixed'
import { EffortPicker, ModelPicker, useModels } from './ModelPicker'
import { PlusMenu } from './PlusMenu'
import { Speak } from './Speak'
import { ProjectPanel } from './Project'
import { usePrompts } from './Prompts'
import { textOf, ThreadView } from './Thread'
import { useThread } from './useThread'
import { useVersions } from './Versions'

type Props = {
  chat?: Chat
  id: number | null
  /** Where a new chat goes. */
  project?: Project
  /** The only knowledge bases that the project of this chat looks into. */
  bases?: number[] | null
  servers: Server[]
  user: User
  /** A new chat will be deleted when the user leaves it. */
  temporary: boolean
  /** Not behind another page. */
  shown: boolean
  /** The folder that is open next to it. */
  space?: Workspace
  onCreated: (id: number) => void
  onChanged: () => void
  /** Something about the project, like who may use it. */
  onProject: () => void
  onAddServer: () => void
  /** Opens the settings for files. */
  onStorage: () => void
  /** Opens the settings for git repositories. */
  onGit: () => void
}
/** Files with one message. */
const MAX_FILES = 10
/** Models next to the first one. */
const MAX_BESIDE = 2
/** New chats begin with the models that the user chose last, as long as they may still use them. */
type Last = { choice?: Choice; mixed?: Mixed; /** Whether two models were on. */ two?: boolean }
const remembered = (): Last => { try { return JSON.parse(localStorage.getItem('models') ?? '{}') } catch { return {} } }
const remember = (l: Last) => localStorage.setItem('models', JSON.stringify({ ...remembered(), ...l }))
/** Waits until the reply is complete. */
type Queued = { key: number; text: string; files: Meta[] }
/** Another model that answers the same questions, in a chat of its own as soon as it has something to answer. */
type Side = { key: number; id: number | null; choice: Choice }

export function ChatView({ chat, id, project, bases, servers, user, temporary, shown, space, onCreated, onChanged, onProject, onAddServer, onStorage, onGit }: Props) {
  const { admin, titles, follow_ups: followUps } = user
  const [draft, setDraft] = useState('')
  const [files, setFiles] = useState<Draft[]>([])
  const [over, setOver] = useState<'chat' | 'project'>()
  /** The number of the message in the list that is written again. */
  const [editing, setEditing] = useState<number>()
  const [last] = useState(remembered)
  const known = (c?: Choice) => !!c && servers.some((s) => s.id === c.server_id)
  // The project decides what its new chats begin with, then what the user chose last.
  const first = (): Choice => {
    const own = project && { server_id: project.server_id, model: project.model }
    if (!chat) for (const c of [own, last.choice]) if (c && known(c)) return c
    return { server_id: chat?.server_id ?? (servers.length === 1 ? servers[0]!.id : null), model: chat?.model ?? null }
  }
  const [choice, setChoice] = useState<Choice>(first)
  const chosen = useRef(false)
  const [mixed, setMixed] = useState<Mixed | null>(() => (chat ? (chat.writer_server === null ? null : { server_id: chat.writer_server, model: chat.writer_model, language: chat.language }) : last.two && known(last.mixed) ? last.mixed! : null))
  const models = useModels(servers, choice)
  // Where the user chose another model, until it has answered.
  const [switched, setSwitched] = useState<number>()
  const [restoring, setRestoring] = useState<number>()
  const [usable, setUsable] = useState<Usable[]>([])
  const [off, setOff] = useState(chat?.tools_off ?? '')
  const [effort, setEffort] = useState<Effort>(chat?.effort ?? '')
  const [sent, setSent] = useState<number>()
  const [queue, setQueue] = useState<Queued[]>([])
  const line = useRef(queue)
  const setLine = (q: Queued[]) => { line.current = q; setQueue(q) }
  const posting = useRef(false)
  const titled = useRef(chat?.titled ?? false)
  /** What the user could ask next. */
  const [ideas, setIdeas] = useState<string[]>([])
  const [sides, setSides] = useState<Side[]>([])
  const columns = useRef(new Map<number, Column>())
  /** Whether each of them still writes, and whether its last reply is complete. */
  const [states, setStates] = useState<Record<number, { busy: boolean; complete: boolean }>>({})
  const [keeping, setKeeping] = useState<'main' | Side>()
  const [closing, setClosing] = useState<Side>()
  const comparing = sides.length > 0
  const input = useRef<HTMLTextAreaElement>(null)
  const chooser = useRef<HTMLInputElement>(null)
  const keys = useRef(0)
  const addTo = useRef<(files: Iterable<File>) => void>(null)

  const main = useThread(id, choice, onChanged, async (stop) => {
    const path = `chats/${main.id.current}/`
    if (titles && !titled.current && !temporary) {
      titled.current = true
      await call('POST', path + 'title').then(onChanged, () => { titled.current = false })
    }
    if (followUps && !comparing && !line.current.length) await call<{ questions: string[] }>('POST', path + 'follow-ups', undefined, stop).then((r) => { if (!stop.aborted) setIdeas(r.questions) }, () => {}) // nobody misses them
  }, space)
  const { messages, setError } = main
  const { versions, show } = useVersions(main, !comparing)
  const compactor = useCompact(main)
  const idle = main.phase === 'idle' && !sides.some((s) => states[s.key]?.busy)
  const complete = main.complete && sides.every((s) => states[s.key]?.complete ?? true)

  useEffect(() => { if (shown) call<Usable[]>('GET', 'tools').then(setUsable, () => {}) }, [shown]) // without it, everything just stays on
  useEffect(() => {
    if (id !== null && chat) call<Chat[]>('GET', `chats/${id}/beside`).then((all) => setSides(all.map((c) => ({ key: keys.current++, id: c.id, choice: { server_id: c.server_id, model: c.model } }))), setError)
  }, []) // eslint-disable-line react-hooks/exhaustive-deps -- only when the chat is opened
  /** Changes something about the chat, at once on the screen. A new chat gets it when it is created. */
  const change = async <T,>(set: (v: T) => void, before: T, next: T, what: string, body: unknown) => {
    set(next)
    if (main.id.current === null) return
    try {
      await call('POST', `chats/${main.id.current}/${what}`, body)
      onChanged()
    } catch (e) {
      set(before)
      setError(e)
    }
  }
  // The model of the project was changed on its page.
  useEffect(() => { if (!chat && main.id.current === null && !chosen.current) setChoice(first()) }, [project?.server_id, project?.model]) // eslint-disable-line react-hooks/exhaustive-deps -- only then
  const choose = (c: Choice) => { chosen.current = true; remember({ choice: c }); setSwitched(messages.length); void change(setChoice, choice, c, 'model', c) }
  const mix = (next: Mixed | null) => { remember(next ? { mixed: next, two: true } : { two: false }); void change(setMixed, mixed, next, 'mixed', next ?? { server_id: null, model: null }) }
  const switchTools = (next: string) => void change(setOff, off, next, 'tools', { off: next })
  const switchEffort = (next: Effort) => void change(setEffort, effort, next, 'effort', { effort: next })

  const attach = async (list: Iterable<File>) => {
    const fresh = [...list].slice(0, MAX_FILES - files.length).map((file) => ({ file, key: keys.current++ }))
    setFiles((f) => [...f, ...fresh.map((x) => ({ key: x.key, name: x.file.name }))])
    // One after the other, because pictures take a lot of memory while they are made smaller.
    for (const { file, key } of fresh) {
      const done = await prepare(file).then((meta) => ({ meta }), (error: unknown) => ({ error }))
      setFiles((f) => f.map((x) => (x.key === key ? { ...x, ...done } : x)))
    }
  }
  /** What the user wants to ask about comes from the editor. */
  const ask = (what: Meta | File) => {
    if (what instanceof File) void attach([what])
    else setFiles((f) => (f.length < MAX_FILES && !f.some((x) => x.name === what.name && x.meta?.size === what.size) ? [...f, { key: keys.current++, name: what.name, meta: what }] : f))
    input.current?.focus()
  }
  const asked = useRef(ask)
  asked.current = ask
  useEffect(() => {
    if (!space) return
    const onAsk = space.onAsk = (what) => asked.current(what)
    return () => { if (space.onAsk === onAsk) space.onAsk = undefined }
  }, [space])
  const reset = () => { setEditing(undefined); setDraft(''); setFiles([]) }

  /** Sends a message to the first chat and to those beside it, and gets all replies. `replaces` is the number of an older message that it takes the place of. */
  const say = async (text: string, metas: Meta[], replaces?: number): Promise<boolean> => {
    posting.current = true
    setIdeas([])
    try {
      if (main.id.current === null) {
        main.setPhase('working')
        setError(undefined)
        main.id.current = (await call<{ id: number }>('POST', 'chats', { ...choice, project_id: project?.id ?? null, temporary })).id
        if (off) await call('POST', `chats/${main.id.current}/tools`, { off })
        if (effort) await call('POST', `chats/${main.id.current}/effort`, { effort })
        if (mixed) await call('POST', `chats/${main.id.current}/mixed`, mixed)
        onCreated(main.id.current)
      }
      const old = replaces === undefined ? undefined : { id: messages[replaces]!.id, nth: messages.slice(0, replaces).filter((m) => m.role === 'user').length }
      const made = await main.post(text, metas, replaces)
      if (made === undefined) return false
      setEditing(undefined)
      setSent(made)
      for (const c of columns.current.values()) c.say(main.id.current, text, metas, old)
      void main.answer()
      return true
    } catch (e) {
      main.fail(e)
      return false
    } finally {
      posting.current = false
    }
  }
  const send = async (e?: FormEvent) => {
    e?.preventDefault()
    if (!ready || (idle && posting.current)) return
    const metas = files.map((f) => f.meta!)
    // At once, because the user may already write the next message while this one is saved.
    setDraft('')
    setFiles([])
    if (!idle) setLine([...line.current, { key: keys.current++, text: draft, files: metas }])
    else if (!await say(draft, metas, editing)) {
      setDraft((d) => d || draft)
      setFiles((f) => (f.length ? f : files))
    }
  }
  const sendQueued = async (q: Queued) => {
    setLine(line.current.filter((x) => x !== q))
    if (!await say(q.text, q.files)) setLine([q, ...line.current])
  }
  // After an error or a stop, and while a tool waits for an answer, queued messages wait for the user.
  useEffect(() => { if (idle && complete && line.current[0] && !posting.current) void sendQueued(line.current[0]) }, [idle, complete, queue]) // eslint-disable-line react-hooks/exhaustive-deps -- only when a reply ends
  const stop = () => { main.stop(); compactor.stop(); for (const c of columns.current.values()) c.stop() }
  /** Gives a queued message to the reply that runs. If that has just ended, it stays in the queue. */
  const steer = async (q: Queued) => {
    try {
      if (await main.steer(q.text, q.files)) setLine(line.current.filter((x) => x !== q))
    } catch (e) { main.setError(e) }
  }
  // A message that ends the reply is sent once it has ended.
  const interrupting = useRef<Queued>(undefined)
  const interrupt = (q: Queued) => { interrupting.current = q; stop() }
  useEffect(() => {
    const q = interrupting.current
    if (idle && q && !posting.current) { interrupting.current = undefined; if (line.current.includes(q)) void sendQueued(q) }
  }, [idle]) // eslint-disable-line react-hooks/exhaustive-deps -- only when a reply ends

  // Two models would change the same files.
  const comparable = !space && sides.length < MAX_BESIDE && (comparing || models.groups.flatMap((g) => g.items).length > 1)
  const compare = () => { setIdeas([]); setSides((all) => [...all, { key: keys.current++, id: null, choice: { server_id: null, model: null } }]) }
  const alter = (key: number, to: Partial<Side>) => setSides((all) => all.map((s) => (s.key === key ? { ...s, ...to } : s)))
  const drop = (key: number) => { columns.current.delete(key); setSides((all) => all.filter((s) => s.key !== key)) }
  /** Goes on with one model, and deletes what the others wrote. */
  const keep = async (who: 'main' | Side) => {
    const chosen = who === 'main' ? main.id.current : who.id
    if (main.id.current !== null) await call('POST', `chats/${main.id.current}/keep`, { chat: chosen })
    if (who !== 'main') {
      setChoice(who.choice)
      setSwitched(undefined)
      if (main.id.current !== null) await main.load()
    }
    columns.current.clear()
    setSides([])
    onChanged()
  }
  const close = async (s: Side) => {
    if (s.id !== null) await call('DELETE', `chats/${s.id}`)
    drop(s.key)
  }
  /** Puts spoken words where the cursor is. */
  const hear = (words: string) => {
    const at = input.current
    const [from, to] = at ? [at.selectionStart, at.selectionEnd] : [draft.length, draft.length]
    setDraft((d) => {
      const [before, after] = [d.slice(0, from), d.slice(to)]
      return before + (before && !/\s$/.test(before) ? ' ' : '') + words + (/^[\p{L}\p{N}]/u.test(after) ? ' ' : '') + after
    })
    at?.focus()
  }
  const prompts = usePrompts(draft, (text) => { setDraft(text); input.current?.focus() }, setError)

  const edit = (i: number) => {
    const m = messages[i]!
    setEditing(i)
    setDraft(textOf(m))
    setFiles(m.blocks.filter((b) => b.kind === 'file').map(metaOf).map((meta) => ({ key: keys.current++, name: meta.name, ...(isHere(meta) ? { meta } : { error: new ApiError('file_gone') }) })))
    input.current?.focus()
  }
  /** Opens a new chat with the messages up to `i`. */
  const fork = async (i: number) => {
    try {
      const { id: made } = await call<{ id: number }>('POST', `chats/${main.id.current}/fork`, { message: messages[i]!.id })
      onChanged()
      location.hash = '#chat/' + made
    } catch (e) {
      setError(e)
    }
  }
  /** Goes back to where another model took over. The chat continues with the model that is chosen now. */
  const restore = async (i: number) => {
    await main.cut(i)
    setSwitched(i)
    if (editing !== undefined) reset()
  }
  // A changed message can't wait in line: it takes the place of what is being written.
  const ready = (idle || editing === undefined) && files.every((f) => f.meta) && (!!draft.trim() || files.length > 0)

  const key = (e: KeyboardEvent) => {
    if (prompts.key(e)) return
    if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void send() }
    if (e.key === 'Escape' && editing !== undefined) reset()
  }

  if (!servers.length) return (
    <Empty>
      <EmptyHeader>
        <EmptyMedia variant="icon"><BotIcon /></EmptyMedia>
        <EmptyDescription>{admin ? t.addFirst : t.askAdmin}</EmptyDescription>
      </EmptyHeader>
      {admin && <EmptyContent><Button onClick={onAddServer}>{t.add}</Button></EmptyContent>}
    </Empty>
  )

  const canDrop = (e: DragEvent) => e.dataTransfer.types.includes('Files')
  const fresh = !messages.length && main.id.current === null && !comparing
  const fill = comparing ? null : fillOf(messages, models.current?.info?.context)
  const page = fresh && !!project
  /** Files that are dropped on those of the project stay in it. */
  const target = (e: DragEvent) => (user.files && (e.target as Element).closest('[data-project-files]') ? 'project' : 'chat')
  return (
    <Folder value={space}><section aria-label={t.chats} className={cn('@container relative flex min-h-0 flex-1 flex-col', page ? 'gap-6 overflow-y-auto pt-[12svh] pb-6' : fresh && 'justify-center gap-6 pb-[12svh]')}
      onDragOver={(e) => { if (canDrop(e)) { e.preventDefault(); setOver(target(e)) } }}
      onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(undefined) }}
      onDrop={(e) => { if (canDrop(e)) { e.preventDefault(); setOver(undefined); if (target(e) === 'project') addTo.current?.(e.dataTransfer.files); else void attach(e.dataTransfer.files) } }}>
      {fill && !fresh && <ContextCard fill={fill} className="absolute end-4 top-3 z-20 hidden @min-[72rem]:block" />}
      {fresh ? (
        <h2 className="px-4 text-center text-2xl font-semibold text-balance sm:text-3xl">{temporary ? t.temporary : project ? <bdi className="wrap-anywhere">{project.name}</bdi> : t.hello}{project && !temporary && <span className="mt-2 block text-base font-normal text-muted-foreground">{t.projectHello}</span>}{temporary && <span className="mt-2 block text-base font-normal text-muted-foreground">{t.temporaryHint}</span>}</h2>
      ) : (
        <div className={comparing ? 'grid min-h-0 flex-1 snap-x auto-cols-[minmax(20rem,1fr)] grid-flow-col grid-rows-1 overflow-x-auto border-b max-sm:auto-cols-[90%]' : 'flex min-h-0 flex-1 flex-col'}>
          <div className="flex min-h-0 min-w-0 flex-1 snap-start flex-col">
            {comparing && <ColumnHead models={models} choice={choice} onChoose={choose} onKeep={idle ? () => (messages.length ? setKeeping('main') : void keep('main')) : undefined} />}
            <ThreadView thread={main} servers={servers} choice={choice} info={models.current?.info} switched={switched} sent={sent} beside={comparing} editing={editing !== undefined} onEdit={idle ? edit : undefined} onRestore={comparing ? undefined : setRestoring}
              versions={comparing ? undefined : versions} onVersion={idle && !comparing ? (first) => void show(first) : undefined} onFork={comparing || temporary || chat?.temporary ? undefined : (i) => void fork(i)}
              onCompact={idle && complete && !comparing && editing === undefined ? () => void compactor.compact() : undefined} onUncompact={comparing ? undefined : (i) => void compactor.undo(i)} compacting={compactor.text}>
              {idle && ideas.length > 0 && (
                <div role="group" aria-label={t.followUps} className="flex flex-wrap gap-2">
                  {ideas.map((q) => <Button key={q} variant="outline" size="sm" className="h-auto max-w-full rounded-full py-1.5 text-start whitespace-normal" onClick={() => void say(q, [])}><bdi>{q}</bdi></Button>)}
                </div>
              )}
            </ThreadView>
          </div>
          {sides.map((s) => (
            <Beside key={s.key} ref={(c) => { if (c) columns.current.set(s.key, c); else columns.current.delete(s.key) }} id={s.id} main={main.id} started={messages.length > 0} posting={posting} servers={servers} choice={s.choice}
              onChoose={(choice) => alter(s.key, { choice })} onOpened={(id) => alter(s.key, { id })} onState={(state) => setStates((all) => ({ ...all, [s.key]: state }))} onChanged={onChanged}
              onKeep={idle && (s.id !== null || !messages.length) ? () => (messages.length ? setKeeping(s) : void keep(s)) : undefined} onClose={states[s.key]?.busy ? undefined : () => (s.id !== null ? setClosing(s) : drop(s.key))} />
          ))}
        </div>
      )}
      <form className={cn('relative mx-auto flex w-full max-w-3xl flex-col gap-2 px-4 pb-4', comparing && 'pt-3')} onSubmit={send}>
        {fresh && <ErrorText error={main.error} />}
        {prompts.menu}
        {queue.length > 0 && (
          <ItemGroup aria-label={t.queue} className="max-h-48 gap-1.5 overflow-y-auto">
            {queue.map((q) => (
              <Item key={q.key} role="listitem" variant="muted" size="xs">
                <ItemMedia variant="icon"><ClockIcon /></ItemMedia>
                <ItemContent className="min-w-0"><ItemTitle className="w-full font-normal"><bdi className="truncate">{q.text || q.files.map((f) => f.name).join(', ')}</bdi></ItemTitle></ItemContent>
                <ItemActions>
                  {idle && <Button type="button" size="xs" variant="outline" onClick={() => void sendQueued(q)}>{t.sendNow}</Button>}
                  {!idle && !comparing && main.phase !== 'idle' && <Button type="button" size="xs" variant="outline" title={t.steerHint} onClick={() => void steer(q)}>{t.steerNow}</Button>}
                  {!idle && <Button type="button" size="xs" variant="ghost" onClick={() => interrupt(q)}>{t.interrupt}</Button>}
                  <Button type="button" size="icon-xs" variant="ghost" aria-label={t.removeQueued} title={t.removeQueued} onClick={() => setLine(line.current.filter((x) => x !== q))}><XIcon /></Button>
                </ItemActions>
              </Item>
            ))}
          </ItemGroup>
        )}
        <input ref={chooser} type="file" multiple hidden onChange={(e) => { void attach(e.target.files!); e.target.value = '' }} />
        <InputGroup className="rounded-2xl bg-card shadow-sm">
          {editing !== undefined && (
            <InputGroupAddon align="block-start">
              <PencilIcon /><span className="min-w-0 flex-1 text-start font-normal">{comparing ? t.editHintComparing : t.editHint}</span>
              <InputGroupButton size="icon-xs" aria-label={t.cancel} title={t.cancel} onClick={reset}><XIcon /></InputGroupButton>
            </InputGroupAddon>
          )}
          <Drafts files={files} onRemove={(k) => setFiles((f) => f.filter((x) => x.key !== k))} />
          <InputGroupTextarea ref={input} dir={draft ? 'auto' : undefined} rows={2} autoFocus className="max-h-[40svh] p-3 text-base" aria-label={t.message} placeholder={t.message} value={draft} onChange={(e) => setDraft(e.target.value)} {...prompts.attrs} onKeyDown={key} onPaste={(e) => { if (e.clipboardData.files.length) { e.preventDefault(); void attach(e.clipboardData.files) } }} />
          <InputGroupAddon align="block-end" className="min-w-0">
            <PlusMenu onAttach={() => chooser.current!.click()} room={files.length < MAX_FILES} usable={usable.filter((u) => !bases || !u.what.startsWith('base:') || bases.includes(Number(u.what.slice(5))))} off={off} onSwitch={switchTools} onCompare={comparable ? compare : undefined} />
            <span className="ms-auto flex min-w-0 items-center gap-1">
              {comparable && <InputGroupButton size="icon-sm" variant="ghost" className="max-sm:hidden" aria-label={t.compare} title={t.compareHint} onClick={compare}><Columns2Icon /></InputGroupButton>}
              {fill && <ContextRing fill={fill} className="@min-[72rem]:hidden" />}
              {!comparing && <ModelPicker models={models} choice={choice} hint={t.switchHint} onChoose={choose} effort={effort} onEffort={switchEffort} />}
              {!comparing && <MixedMenu models={models} mixed={mixed} last={mixed ?? (known(remembered().mixed) ? remembered().mixed : undefined)} onChange={mix} />}
            </span>
            {/* Phones have no room for this next to a recording. */}
            {comparing && <span className="contents max-sm:group-has-data-speaking/input-group:hidden"><EffortPicker effort={effort} onChoose={switchEffort} /></span>}
            {user.speech && <Speak onText={hear} onError={main.setError} />}
            {(idle || ready) && <InputGroupButton type="submit" variant="default" size="icon-sm" className="rounded-full aria-disabled:opacity-50" aria-label={idle ? t.send : t.sendLater} title={idle ? t.send : t.sendLater} focusableWhenDisabled disabled={!ready}><ArrowUpIcon /></InputGroupButton>}
            {!idle && <InputGroupButton variant="default" size="icon-sm" className="rounded-full" aria-label={t.stop} title={t.stop} onClick={stop}><SquareIcon className="fill-current" /></InputGroupButton>}
          </InputGroupAddon>
        </InputGroup>
      </form>
      {page && <div className="mx-auto w-full max-w-3xl px-4"><ProjectPanel ref={addTo} project={project} models={models} bases={usable.filter((u) => u.what.startsWith('base:')).map((u) => ({ id: Number(u.what.slice(5)), name: u.name ?? '' }))} user={user} onChanged={onProject} onStorage={onStorage} onGit={onGit} /></div>}
      {over && (
        <div className="pointer-events-none absolute inset-3 z-20 grid place-items-center rounded-2xl border-2 border-dashed border-primary bg-background/90">
          <p className="flex items-center gap-2 font-medium"><ArrowDownToLineIcon className="size-5" />{over === 'project' ? t.dropProject : t.dropHere}</p>
        </div>
      )}
      <Sure open={restoring !== undefined} onOpenChange={(o) => { if (!o) setRestoring(undefined) }} title={t.restoreTitle} hint={t.restoreHint} label={t.restore} onDo={() => restore(restoring!)} />
      <Sure open={keeping !== undefined} onOpenChange={(o) => { if (!o) setKeeping(undefined) }} title={t.keepTitle} hint={t.keepHint} label={t.keepThis} onDo={() => keep(keeping!)} />
      <Sure open={closing !== undefined} onOpenChange={(o) => { if (!o) setClosing(undefined) }} title={t.closeTitle} hint={t.closeHint} label={t.closeBeside} onDo={() => close(closing!)} />
    </section></Folder>
  )
}
