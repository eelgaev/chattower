import { PencilIcon, PlusIcon, XIcon } from 'lucide-react'
import { useCallback, useEffect, useRef, useState, type Ref, useImperativeHandle } from 'react'
import { call, MAX_INSTRUCTIONS, type Choice, type Memory, type Project, type User, type WholeProject } from './api'
import { Button } from './components/ui/button'
import { Card, CardAction, CardContent, CardHeader, CardTitle } from './components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './components/ui/dialog'
import { FieldGroup } from './components/ui/field'
import { FolderCard } from './folder/FolderCard'
import { keyOf } from './folder/workspace'
import { ErrorText } from './ErrorText'
import { FileList, useUploads } from './FileList'
import { AreaField, Choices, Submit, SwitchField, useWork } from './forms'
import { t } from './i18n'
import { IconButton } from './IconButton'
import { Members } from './Members'
import { MemoryForm } from './Memory'
import { modelsFor, ModelPicker, type Models } from './ModelPicker'
import { Repos } from './Repos'

type Base = { id: number; name: string }
type Props = {
  project: Project; user: User; models: Models; /** The knowledge bases that the user may use. */ bases: Base[]
  /** What the list of projects says about it has changed. */ onChanged: () => void
  /** Opens the settings for files. */ onStorage: () => void; /** The same for git repositories. */ onGit: () => void
  /** Takes files that were dropped here. */ ref?: Ref<(files: Iterable<File>) => void>
}

/** What all chats of a project share. People who only use it can't change anything here. */
export function ProjectPanel({ project: p, user, models, bases, onChanged, onStorage, onGit, ref }: Props) {
  const { id } = p
  const [project, setProject] = useState<WholeProject>()
  const [error, setError] = useState<unknown>()
  const [writing, setWriting] = useState(false)
  const chooser = useRef<HTMLInputElement>(null)
  const load = useCallback(() => call<WholeProject>('GET', `projects/${id}`).then(setProject, setError), [id])
  // `user.files` changes when an admin switches file storage on.
  useEffect(() => void load(), [load, user.files])

  const uploads = useUploads(`projects/${id}`, user.files, load)
  useImperativeHandle(ref, () => uploads.add)

  if (!project) return <ErrorText error={error} />
  const { changes } = project
  return (
    <div className="@container"><div className="grid gap-4 @2xl:grid-cols-2 @2xl:items-start">
      <FolderCard id={keyOf(user.id, id)} />
      {(changes || project.instructions) && <Card size="sm">
        <CardHeader>
          <CardTitle role="heading" aria-level={3}>{t.instructions}</CardTitle>
          {changes && <CardAction><IconButton label={t.changeInstructions} onClick={() => setWriting(true)}><PencilIcon /></IconButton></CardAction>}
        </CardHeader>
        <CardContent>
          {project.instructions
            ? <p dir="auto" className="line-clamp-6 text-sm wrap-anywhere whitespace-pre-wrap">{project.instructions}</p>
            : <p className="text-sm text-muted-foreground">{t.instructionsHint}</p>}
        </CardContent>
      </Card>}
      {(changes || project.files.length > 0) && <Card size="sm" data-project-files={changes || undefined}>
        <CardHeader>
          <CardTitle role="heading" aria-level={3}>{t.files}</CardTitle>
          {changes && user.files > 0 && <CardAction><IconButton label={t.addFiles} onClick={() => chooser.current!.click()}><PlusIcon /></IconButton></CardAction>}
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          <input ref={chooser} type="file" multiple hidden onChange={(e) => { uploads.add(e.target.files!); e.target.value = '' }} />
          <FileList uploads={uploads} files={project.files} pathOf={(f) => `files/${f.id}`} onRemoved={load} fixed={!changes} />
          {!changes ? null : user.files > 0 ? !project.files.length && !uploads.uploads.length && <p className="text-sm text-muted-foreground">{t.filesHint}</p>
            : user.admin ? <><p className="text-sm text-muted-foreground">{t.storageOff}</p><Button size="sm" variant="outline" className="self-start" onClick={onStorage}>{t.storageOn}</Button></>
            : !project.files.length && <p className="text-sm text-muted-foreground">{t.storageAsk}</p>}
          <ErrorText error={error} />
        </CardContent>
      </Card>}
      <Repos project={id} user={user} changes={changes} onGit={onGit} />
      <Start project={p} models={models} changes={changes} onChanged={onChanged} />
      <Notes project={project} onChanged={load} />
      <Bases project={p} bases={bases} changes={changes} onChanged={onChanged} />
      <Members project={p} whole={project} user={user} onChanged={load} onLeft={onChanged} />
      {writing && <Instructions project={project} onClose={() => setWriting(false)} onDone={() => { setWriting(false); void load() }} />}
    </div></div>
  )
}

/** The model that new chats begin with. */
function Start({ project: p, models, changes, onChanged }: { project: Project; models: Models; changes: boolean; onChanged: () => void }) {
  const [error, setError] = useState<unknown>()
  const choice = { server_id: p.server_id, model: p.model }
  const mine = modelsFor(models, choice)
  if (!models.groups.length || !changes && !mine.current) return null
  const save = (c: Choice) => void call('POST', `projects/${p.id}/model`, c).then(() => { setError(undefined); onChanged() }, setError)
  return (
    <Card size="sm">
      <CardHeader>
        <CardTitle role="heading" aria-level={3}>{t.startModel}</CardTitle>
        {changes && p.server_id !== null && <CardAction><IconButton label={t.startModelNone} onClick={() => save({ server_id: null, model: null })}><XIcon /></IconButton></CardAction>}
      </CardHeader>
      <CardContent className="flex flex-col items-start gap-3">
        {changes ? <><div className="flex max-w-full"><ModelPicker models={mine} choice={choice} below onChoose={save} /></div><p className="text-sm text-muted-foreground">{t.startModelHint}</p></> : <bdi className="max-w-full truncate text-sm">{mine.current!.label}</bdi>}
        <ErrorText error={error} />
      </CardContent>
    </Card>
  )
}

/** What its chats remember for each other. */
function Notes({ project: p, onChanged }: { project: WholeProject; onChanged: () => Promise<unknown> }) {
  const [open, setOpen] = useState<Memory | 'new'>()
  if (!p.changes && !p.notes.length) return null
  return (
    <Card size="sm">
      <CardHeader>
        <CardTitle role="heading" aria-level={3}>{t.projectNotes}</CardTitle>
        {p.changes && <CardAction><IconButton label={t.addNote} onClick={() => setOpen('new')}><PlusIcon /></IconButton></CardAction>}
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {p.notes.length > 0 && (
          <ul aria-label={t.projectNotes} className="-mx-2 flex max-h-64 flex-col overflow-y-auto text-sm">
            {p.notes.map((m) => <li key={m.id}>{p.changes ? <button type="button" dir="auto" aria-label={`${t.change}: ${m.text}`} className="w-full cursor-pointer rounded-md px-2 py-1.5 text-start wrap-anywhere outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50" onClick={() => setOpen(m)}>{m.text}</button> : <p dir="auto" className="px-2 py-1.5 wrap-anywhere">{m.text}</p>}</li>)}
          </ul>
        )}
        {(!p.notes.length || p.shared) && <p className="text-sm text-muted-foreground">{p.notes.length ? t.notesShared : t.notesHint}</p>}
      </CardContent>
      {open && (
        <Dialog open onOpenChange={(o) => { if (!o) setOpen(undefined) }}>
          <DialogContent className="sm:max-w-lg">
            <DialogHeader><DialogTitle>{open === 'new' ? t.addNote : t.change}</DialogTitle><DialogDescription>{p.shared ? t.notesShared : t.notesHint}</DialogDescription></DialogHeader>
            <MemoryForm memory={open === 'new' ? undefined : open} path={`projects/${p.id}/notes`} hint={t.noteHint} onDone={() => { setOpen(undefined); void onChanged() }} />
          </DialogContent>
        </Dialog>
      )}
    </Card>
  )
}

/** Which knowledge bases its chats look into. */
function Bases({ project: p, bases, changes, onChanged }: { project: Project; bases: Base[]; changes: boolean; onChanged: () => void }) {
  const [open, setOpen] = useState(false)
  const shown = bases.filter((b) => p.bases?.includes(b.id))
  // Someone else chose them, and this user can't see them.
  const hidden = (p.bases?.length ?? 0) - shown.length
  if (!bases.length && !hidden) return null
  return (
    <Card size="sm">
      <CardHeader>
        <CardTitle role="heading" aria-level={3}>{t.bases}</CardTitle>
        {changes && <CardAction><IconButton label={t.chooseBases} onClick={() => setOpen(true)}><PencilIcon /></IconButton></CardAction>}
      </CardHeader>
      <CardContent className="flex flex-col gap-1 text-sm">
        {p.bases === null ? <p>{t.allBases}</p> : !p.bases.length ? <p>{t.noBasesHere}</p> : shown.map((b) => <bdi key={b.id} className="truncate">{b.name}</bdi>)}
        {hidden > 0 && <p className="text-muted-foreground">{t.hiddenBases.replace('{n}', String(hidden))}</p>}
      </CardContent>
      {open && <ChooseBases project={p} bases={bases} onClose={() => setOpen(false)} onDone={() => { setOpen(false); onChanged() }} />}
    </Card>
  )
}

function ChooseBases({ project: p, bases, onClose, onDone }: { project: Project; bases: Base[]; onClose: () => void; onDone: () => void }) {
  const [some, setSome] = useState(p.bases !== null)
  // Those that the user can't see stay chosen.
  const [chosen, setChosen] = useState(p.bases ?? [])
  const work = useWork()
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle>{t.chooseBases}</DialogTitle><DialogDescription>{t.chooseBasesHint}</DialogDescription></DialogHeader>
        <form onSubmit={work.submit(async () => { await call('POST', `projects/${p.id}/bases`, { bases: some ? chosen : null }); onDone() })}>
          <FieldGroup>
            <SwitchField label={t.allBases} checked={!some} onChange={(all) => setSome(!all)} />
            {some && <Choices items={bases.map((b) => ({ value: b.id, label: b.name }))} chosen={chosen} onChange={setChosen} />}
            <Submit work={work} label={t.save} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}

function Instructions({ project, onClose, onDone }: { project: WholeProject; onClose: () => void; onDone: () => void }) {
  const [text, setText] = useState(project.instructions)
  const work = useWork()
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle>{t.changeInstructions}</DialogTitle><DialogDescription>{t.instructionsHint}</DialogDescription></DialogHeader>
        <form onSubmit={work.submit(async () => { await call('POST', `projects/${project.id}`, { name: project.name, instructions: text }); onDone() })}>
          <FieldGroup>
            <AreaField label={t.instructions} rows={8} maxLength={MAX_INSTRUCTIONS} autoFocus className="max-h-[50svh]" value={text} onChange={(e) => setText(e.target.value)} />
            <Submit work={work} label={t.save} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}
