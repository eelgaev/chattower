import { CircleCheckIcon, LibraryIcon, PlusIcon } from 'lucide-react'
import { useCallback, useEffect, useRef, useState } from 'react'
import { ApiError, call, EVERYONE, type Base, type Choice, type Group, type ProjectFile, type Server, type User } from './api'
import { Alert, AlertDescription, AlertTitle } from './components/ui/alert'
import { Button } from './components/ui/button'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia } from './components/ui/empty'
import { Field, FieldContent, FieldGroup, FieldLegend, FieldSet, FieldTitle } from './components/ui/field'
import { Progress } from './components/ui/progress'
import { Skeleton } from './components/ui/skeleton'
import { ErrorText } from './ErrorText'
import { FileList, useUploads } from './FileList'
import { Add, AreaField, Choices, Delete, Row, Rows, Section, Submit, SwitchField, TextField, useWork } from './forms'
import { t } from './i18n'
import { ModelPicker, useModels } from './ModelPicker'

type Props = { user: User; servers: Server[]; /** Opens the settings for files. */ onStorage: () => void; /** There are other things to use in chats now. */ onUser: () => void }

/** Documents that models can search for everyone, or for some groups. */
export function Knowledge({ user, servers, onStorage, onUser }: Props) {
  const [bases, setBases] = useState<Base[]>()
  const [groups, setGroups] = useState<Group[]>([])
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => { onUser(); return call<Base[]>('GET', 'bases').then(setBases, setError) }, [onUser])
  useEffect(() => { void load(); call<Group[]>('GET', 'groups').then(setGroups, setError) }, [load])
  return (
    <>
      <Section title={t.bases} hint={t.basesHint} action={user.files > 0 && <Add title={t.addBase}>{(close) => <BaseForm groups={groups} onDone={() => { close(); void load() }} />}</Add>}>
        <div className="flex flex-col gap-4">
          <ErrorText error={error} />
          {!user.files && <><p className="text-sm text-muted-foreground">{t.storageOff}</p><Button size="sm" variant="outline" className="self-start" onClick={onStorage}>{t.storageOn}</Button></>}
          {user.files > 0 && bases?.length === 0 && (
            <Empty>
              <EmptyHeader><EmptyMedia variant="icon"><LibraryIcon /></EmptyMedia><EmptyDescription>{t.noBases}</EmptyDescription></EmptyHeader>
            </Empty>
          )}
          {!!bases?.length && (
            <Rows>
              {bases.map((b) => (
                <Row key={b.id} icon={<LibraryIcon className="size-4 shrink-0 text-muted-foreground" />} title={<bdi>{b.name}</bdi>} hint={t.fileCount.replace('{n}', b.count.toLocaleString())}>
                  <BaseFiles base={b} largest={user.files} onChange={load} />
                  <BaseForm base={b} groups={groups} onDone={() => void load()} />
                </Row>
              ))}
            </Rows>
          )}
        </div>
      </Section>
      <Meaning servers={servers} />
    </>
  )
}

function BaseFiles({ base, largest, onChange }: { base: Base; largest: number; onChange: () => Promise<unknown> }) {
  const [files, setFiles] = useState<ProjectFile[]>([])
  const [count, setCount] = useState(0)
  const [error, setError] = useState<unknown>()
  const chooser = useRef<HTMLInputElement>(null)
  const load = useCallback((skip = 0) => call<{ files: ProjectFile[]; count: number }>('GET', `bases/${base.id}/files?skip=${skip}`).then((r) => {
    setFiles((old) => (skip ? [...old, ...r.files] : r.files))
    setCount(r.count)
  }, setError), [base.id])
  useEffect(() => void load(), [load])
  const changed = async () => { await load(); await onChange() }
  const uploads = useUploads(`bases/${base.id}`, largest, changed)
  return (
    <div className="flex flex-col items-start gap-3" data-base-files>
      <input ref={chooser} type="file" multiple hidden onChange={(e) => { uploads.add(e.target.files!); e.target.value = '' }} />
      <div className="max-h-96 w-full overflow-y-auto empty:hidden"><FileList uploads={uploads} files={files} pathOf={(f) => `bases/${base.id}/files/${f.id}`} onRemoved={changed} /></div>
      <ErrorText error={error} />
      <div className="flex gap-2">
        {largest > 0 && <Button type="button" size="sm" variant="outline" onClick={() => chooser.current!.click()}><PlusIcon data-icon="inline-start" />{t.addFiles}</Button>}
        {files.length < count && <Button type="button" size="sm" variant="ghost" onClick={() => void load(files.length)}>{t.more}</Button>}
      </div>
    </div>
  )
}

function BaseForm({ base, groups, onDone }: { base?: Base; groups: Group[]; onDone: () => void }) {
  const [name, setName] = useState(base?.name ?? '')
  const [description, setDescription] = useState(base?.description ?? '')
  const [chosen, setChosen] = useState(base?.groups ?? [EVERYONE])
  const work = useWork()
  const save = work.submit(async () => { await call('POST', base ? `bases/${base.id}` : 'bases', { name, description, groups: chosen }); onDone() })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <TextField label={t.name} dir="auto" required maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
        <AreaField label={t.baseAbout} hint={t.baseAboutHint} rows={2} maxLength={500} value={description} onChange={(e) => setDescription(e.target.value)} />
        <FieldSet>
          <FieldLegend variant="label">{t.baseFor}</FieldLegend>
          <Choices items={groups.map((g) => ({ value: g.id, label: g.id === EVERYONE ? t.everyone : g.name }))} chosen={chosen} onChange={setChosen} />
        </FieldSet>
        <Submit work={work} label={base ? t.save : t.addBase} saved={!!base}>
          {base && <Delete name={base.name} hint={t.removeBaseHint} className="ms-auto" onDelete={async () => { await call('DELETE', `bases/${base.id}`); onDone() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}

type Progressed = { on: boolean; files?: number; done?: number; problem?: { error: string; detail: string } | null }
const SETTINGS = ['embed_server', 'embed_model', 'embed_question', 'embed_passage'] as const

/** Finds passages that say the same with other words. It needs an embedding model. */
function Meaning({ servers }: { servers: Server[] }) {
  const [values, setValues] = useState<Record<string, string>>()
  const [error, setError] = useState<unknown>()
  useEffect(() => void call<Record<string, string>>('GET', 'settings').then(setValues, setError), [])
  if (!values) return error ? <ErrorText error={error} /> : <Skeleton className="h-40" />
  return <MeaningForm values={values} servers={servers} />
}

function MeaningForm({ values, servers }: { values: Record<string, string>; servers: Server[] }) {
  const [on, setOn] = useState(values.embed_server !== '')
  const [choice, setChoice] = useState<Choice>({ server_id: Number(values.embed_server) || null, model: values.embed_model || null })
  const [question, setQuestion] = useState(values.embed_question!)
  const [passage, setPassage] = useState(values.embed_passage!)
  const [numbers, setNumbers] = useState<number>()
  const [now, setNow] = useState<Progressed>()
  const models = useModels(servers, choice, 'vectors')
  const work = useWork()
  const look = useCallback(() => call<Progressed>('GET', 'meaning').then(setNow, () => {}), [])
  useEffect(() => void look(), [look])
  const open = now?.on && now.files !== undefined && now.done! < now.files
  useEffect(() => {
    if (!open) return
    const timer = setInterval(() => { if (!document.hidden) void look() }, 3000)
    return () => clearInterval(timer)
  }, [open, look])
  const save = work.submit(async () => {
    setNumbers(undefined)
    if (on && !choice.server_id) throw new ApiError('pick_model')
    // Spaces at the end of these words matter.
    const all = on ? [String(choice.server_id), choice.model ?? '', question, passage] : ['']
    await call('POST', 'settings', Object.fromEntries(all.map((v, i) => [SETTINGS[i], v])))
    try { if (on) setNumbers((await call<{ numbers: number }>('POST', 'meaning/test')).numbers) } finally { await look() }
  })
  return (
    <Section title={t.meaning} hint={t.meaningHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <SwitchField label={t.meaningOn} checked={on} onChange={setOn} />
          {on && <>
            <Field orientation="horizontal"><FieldContent><FieldTitle>{t.embedModel}</FieldTitle></FieldContent><ModelPicker models={models} choice={choice} onChoose={setChoice} /></Field>
            <TextField label={t.embedQuestion} dir="ltr" maxLength={200} value={question} placeholder="search_query: " onChange={(e) => setQuestion(e.target.value)} />
            <TextField label={t.embedPassage} hint={t.embedHint} dir="ltr" maxLength={200} value={passage} placeholder="search_document: " onChange={(e) => setPassage(e.target.value)} />
          </>}
          {numbers !== undefined && <Alert role="status"><CircleCheckIcon /><AlertTitle>{t.meaningWorks}</AlertTitle><AlertDescription>{t.meaningNumbers.replace('{n}', String(numbers))}</AlertDescription></Alert>}
          {now?.on && !!now.files && (
            <div className="flex flex-col gap-2 text-sm text-muted-foreground">
              <span role="status">{t.filesReady.replace('{done}', now.done!.toLocaleString()).replace('{n}', now.files.toLocaleString())}</span>
              {open && <Progress value={(100 * now.done!) / now.files} aria-label={t.meaning} />}
            </div>
          )}
          {now?.on && now.problem && !work.error && <ErrorText error={new ApiError(now.problem.error, now.problem.detail)} />}
          <Submit work={work} label={on ? t.saveAndTest : t.save} busyLabel={on ? t.testing : undefined} saved={!on} />
        </FieldGroup>
      </form>
    </Section>
  )
}
