import { CalendarIcon, ChevronDownIcon, ListTodoIcon, PencilIcon, PlusIcon, Trash2Icon } from 'lucide-react'
import { useCallback, useEffect, useState } from 'react'
import { call, type Task } from './api'
import { Badge } from './components/ui/badge'
import { Button } from './components/ui/button'
import { Checkbox } from './components/ui/checkbox'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from './components/ui/collapsible'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from './components/ui/dialog'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia } from './components/ui/empty'
import { FieldGroup } from './components/ui/field'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from './components/ui/input-group'
import { Item, ItemActions, ItemContent, ItemDescription, ItemGroup, ItemMedia, ItemTitle } from './components/ui/item'
import { Skeleton } from './components/ui/skeleton'
import { ErrorText } from './ErrorText'
import { AreaField, Submit, Sure, sureOf, TextField, useWork } from './forms'
import { lang, t } from './i18n'
import { IconButton } from './IconButton'
import { cn } from './lib/utils'

/** A day as the server writes it, in the user's time zone. */
const dayOf = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`

function dueText(due: string): string {
  const now = new Date()
  if (due === dayOf(now)) return t.today
  if (due === dayOf(new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1))) return t.tomorrow
  return new Intl.DateTimeFormat(lang, { day: 'numeric', month: 'short', ...(due.startsWith(`${now.getFullYear()}-`) ? { weekday: 'short' } : { year: 'numeric' }) }).format(new Date(due + 'T00:00'))
}

/** The user's list, which models can read and change too. */
export function Tasks() {
  const [list, setList] = useState<Task[]>()
  const [error, setError] = useState<unknown>()
  const [title, setTitle] = useState('')
  const [change, setChange] = useState<Task>()
  const [remove, setRemove] = useState<Task | 'done'>()
  const work = useWork()
  const load = useCallback(() => call<Task[]>('GET', 'tasks').then(setList, setError), [])
  useEffect(() => void load(), [load])
  const add = work.submit(async () => {
    await call('POST', 'tasks', { title })
    setTitle('')
    await load()
  })
  const tick = async (task: Task) => {
    const next = { ...task, done: !task.done }
    setList((l) => l?.map((x) => (x.id === task.id ? next : x)))
    setError(undefined)
    try {
      await call('POST', `tasks/${task.id}`, next)
    } catch (e) {
      setError(e)
    }
    await load()
  }
  if (!list) return <div className="mx-auto w-full max-w-3xl p-4">{error ? <ErrorText error={error} /> : <Skeleton className="h-48" />}</div>
  const row = (x: Task) => (
    <Item key={x.id} role="listitem" variant="outline" size="sm">
      <ItemMedia><Checkbox aria-label={`${t.taskDone}: ${x.title}`} checked={x.done} onCheckedChange={() => void tick(x)} /></ItemMedia>
      <ItemContent className="min-w-0">
        <ItemTitle className={cn('w-full', x.done && 'text-muted-foreground line-through')}><bdi className="wrap-anywhere">{x.title}</bdi></ItemTitle>
        {x.notes && <ItemDescription className="line-clamp-none wrap-anywhere whitespace-pre-wrap"><bdi>{x.notes}</bdi></ItemDescription>}
      </ItemContent>
      <ItemActions className="gap-0">
        {x.due && <Badge variant={!x.done && x.due < dayOf(new Date()) ? 'destructive' : 'secondary'} className="me-1"><CalendarIcon data-icon="inline-start" />{dueText(x.due)}</Badge>}
        <IconButton label={`${t.change}: ${x.title}`} onClick={() => setChange(x)}><PencilIcon /></IconButton>
        <IconButton label={`${t.remove}: ${x.title}`} onClick={() => setRemove(x)}><Trash2Icon /></IconButton>
      </ItemActions>
    </Item>
  )
  const open = list.filter((x) => !x.done)
  const done = list.filter((x) => x.done)
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex w-full max-w-3xl flex-col gap-4 p-4 md:py-6">
        <form onSubmit={add} className="flex flex-col gap-2">
          <InputGroup>
            <InputGroupInput dir={title ? 'auto' : undefined} aria-label={t.newTask} placeholder={t.newTask} required autoFocus maxLength={200} value={title} onChange={(e) => setTitle(e.target.value)} />
            <InputGroupAddon align="inline-end"><InputGroupButton type="submit" size="icon-xs" variant="default" aria-label={t.addTask} title={t.addTask} focusableWhenDisabled disabled={work.busy || !title.trim()} className="aria-disabled:opacity-50"><PlusIcon /></InputGroupButton></InputGroupAddon>
          </InputGroup>
          <ErrorText error={work.error ?? error} />
        </form>
        {open.length > 0 ? <ItemGroup aria-label={t.tasks} className="gap-2">{open.map(row)}</ItemGroup> : (
          <Empty className="py-12">
            <EmptyHeader>
              <EmptyMedia variant="icon"><ListTodoIcon /></EmptyMedia>
              <EmptyDescription>{done.length ? t.allDone : t.noTasks}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        )}
        {done.length > 0 && (
          <Collapsible className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2">
              <CollapsibleTrigger render={<Button variant="ghost" size="sm" className="group/done" />}><ChevronDownIcon data-icon="inline-start" className="transition-transform group-aria-expanded/done:rotate-180" />{t.doneTasks(done.length)}</CollapsibleTrigger>
              <Button variant="ghost" size="sm" onClick={() => setRemove('done')}>{t.removeDone}</Button>
            </div>
            <CollapsibleContent><ItemGroup aria-label={t.doneTasks(done.length)} className="gap-2">{done.map(row)}</ItemGroup></CollapsibleContent>
          </Collapsible>
        )}
      </div>
      {change && <Change task={change} onClose={() => setChange(undefined)} onDone={() => { setChange(undefined); void load() }} />}
      {remove && <Sure open onOpenChange={(o) => { if (!o) setRemove(undefined) }} title={remove === 'done' ? t.removeDoneSure : sureOf(remove.title)} onDo={async () => { await call('DELETE', remove === 'done' ? 'tasks/done' : `tasks/${remove.id}`); await load() }} />}
    </div>
  )
}

function Change({ task, onClose, onDone }: { task: Task; onClose: () => void; onDone: () => void }) {
  const [title, setTitle] = useState(task.title)
  const [notes, setNotes] = useState(task.notes)
  const [due, setDue] = useState(task.due ?? '')
  const work = useWork()
  const save = work.submit(async () => {
    await call('POST', `tasks/${task.id}`, { title, notes, due: due || null, done: task.done })
    onDone()
  })
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent>
        <DialogHeader><DialogTitle>{t.changeTask}</DialogTitle></DialogHeader>
        <form onSubmit={save}>
          <FieldGroup>
            <TextField label={t.taskTitle} dir="auto" required maxLength={200} autoFocus value={title} onChange={(e) => setTitle(e.target.value)} />
            <TextField label={t.due} type="date" value={due} onChange={(e) => setDue(e.target.value)} />
            <AreaField label={t.notes} maxLength={500} value={notes} onChange={(e) => setNotes(e.target.value)} />
            <Submit work={work} label={t.save} />
          </FieldGroup>
        </form>
      </DialogContent>
    </Dialog>
  )
}
