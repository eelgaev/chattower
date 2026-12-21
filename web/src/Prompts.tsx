import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent } from 'react'
import { call, type Prompt } from './api'
import { Badge } from './components/ui/badge'
import { FieldGroup } from './components/ui/field'
import { Skeleton } from './components/ui/skeleton'
import { ErrorText } from './ErrorText'
import { Add, AreaField, Delete, Row, Rows, Section, Submit, SwitchField, TextField, useWork } from './forms'
import { t } from './i18n'
import { cn } from './lib/utils'

/** Offers prompts while the message is nothing but `/` and the beginning of a name. */
export function usePrompts(draft: string, onText: (text: string) => void, onError: (e: unknown) => void) {
  const word = /^\/(\S*)$/.exec(draft)?.[1]?.toLowerCase()
  const on = word !== undefined
  const [all, setAll] = useState<Prompt[]>([])
  const [at, setAt] = useState(0)
  const [closed, setClosed] = useState(false)
  const id = useId()
  useEffect(() => {
    setClosed(false)
    if (on) call<Prompt[]>('GET', 'prompts').then(setAll, () => {}) // then "/" is just a slash
  }, [on])
  useEffect(() => setAt(0), [word])
  const list = on && !closed ? all.filter((p) => p.name.toLowerCase().includes(word)).sort((a, b) => Number(b.name.toLowerCase().startsWith(word)) - Number(a.name.toLowerCase().startsWith(word))) : []
  const pick = (p: Prompt) => void call<{ text: string }>('GET', `prompts/${p.id}`).then((r) => onText(r.text), onError)
  /** Says whether the key was for the list. */
  const key = (e: KeyboardEvent): boolean => {
    if (!list.length || e.nativeEvent.isComposing) return false
    if (e.key === 'ArrowDown') setAt((at + 1) % list.length)
    else if (e.key === 'ArrowUp') setAt((at + list.length - 1) % list.length)
    else if ((e.key === 'Enter' && !e.shiftKey) || e.key === 'Tab') pick(list[at] ?? list[0]!)
    else if (e.key === 'Escape') setClosed(true)
    else return false
    e.preventDefault()
    return true
  }
  const menu = list.length > 0 && (
    <ul id={id} role="listbox" aria-label={t.prompts} className="absolute inset-x-4 bottom-full z-20 mb-1 max-h-64 overflow-y-auto rounded-xl border bg-popover p-1 text-popover-foreground shadow-md">
      {list.map((p, i) => <Option key={p.id} id={id + i} prompt={p} active={i === at} onPick={() => pick(p)} onHover={() => setAt(i)} />)}
    </ul>
  )
  return { key, menu, attrs: list.length ? { 'aria-autocomplete': 'list', 'aria-controls': id, 'aria-activedescendant': id + at } as const : {} }
}

function Option({ id, prompt, active, onPick, onHover }: { id: string; prompt: Prompt; active: boolean; onPick: () => void; onHover: () => void }) {
  const row = useRef<HTMLLIElement>(null)
  useEffect(() => { if (active) row.current!.scrollIntoView({ block: 'nearest' }) }, [active])
  return (
    <li ref={row} id={id} role="option" aria-selected={active} className={cn('flex cursor-default items-center gap-2 rounded-md px-2 py-1.5 text-sm', active && 'bg-accent text-accent-foreground')}
      onMouseDown={(e) => e.preventDefault()} onMouseMove={onHover} onClick={onPick}>
      <span className="min-w-0 flex-1 truncate"><span dir="ltr">/</span><bdi>{prompt.name}</bdi></span>
      {prompt.everyone && <Badge variant="secondary">{t.everyone}</Badge>}
    </li>
  )
}

/** The list of prompts, or of skills: those are read by models when they fit. */
export function Prompts({ admin, skills = false }: { admin: boolean; skills?: boolean }) {
  const path = skills ? 'skills' : 'prompts'
  const [list, setList] = useState<Prompt[]>()
  const [error, setError] = useState<unknown>()
  const load = useCallback(() => void call<Prompt[]>('GET', path).then(setList, setError), [path])
  useEffect(load, [load])
  return (
    <Section title={t[path]} hint={skills ? t.skillsHint : t.promptsHint} action={<Add title={skills ? t.addSkill : t.addPrompt}>{(close) => <PromptForm path={path} admin={admin} onDone={() => { close(); load() }} />}</Add>}>
      <ErrorText error={error} />
      {!list ? !error && <Skeleton className="h-12" /> : !list.length ? <p className="text-sm text-muted-foreground">{skills ? t.noSkills : t.noPrompts}</p> : (
        <Rows>
          {list.map((p) => (
            <Row key={p.id} title={<>{!skills && <span dir="ltr">/</span>}<bdi>{p.name}</bdi></>} hint={p.description && <bdi>{p.description}</bdi>} badges={p.everyone && <Badge variant="secondary">{t.everyone}</Badge>}>
              <Saved path={path} prompt={p} admin={admin} onDone={load} />
            </Row>
          ))}
        </Rows>
      )}
    </Section>
  )
}

type Path = 'prompts' | 'skills'

/** A prompt with its text, which is only loaded when somebody looks at it. */
function Saved({ path, prompt, admin, onDone }: { path: Path; prompt: Prompt; admin: boolean; onDone: () => void }) {
  const [text, setText] = useState<string>()
  const [error, setError] = useState<unknown>()
  useEffect(() => void call<{ text: string }>('GET', `${path}/${prompt.id}`).then((r) => setText(r.text), setError), [path, prompt.id])
  if (text === undefined) return error ? <ErrorText error={error} /> : <Skeleton className="h-24" />
  if (prompt.everyone && !admin) return <p dir="auto" className="text-sm whitespace-pre-wrap">{text}</p>
  return <PromptForm path={path} prompt={prompt} text={text} admin={admin} onDone={onDone} />
}

function PromptForm({ path, prompt, text: before = '', admin, onDone }: { path: Path; prompt?: Prompt; text?: string; admin: boolean; onDone: () => void }) {
  const [name, setName] = useState(prompt?.name ?? '')
  const [about, setAbout] = useState(prompt?.description ?? '')
  const [text, setText] = useState(before)
  const [everyone, setEveryone] = useState(prompt?.everyone ?? false)
  const work = useWork()
  const save = work.submit(async () => {
    await call('POST', prompt ? `${path}/${prompt.id}` : path, { name, text, everyone, ...(path === 'skills' && { description: about }) })
    onDone()
  })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <TextField label={t.name} {...(path === 'prompts' && { hint: t.promptNameHint, title: t.promptNameHint, pattern: '[^\\s\\/]+' })} dir="auto" required maxLength={64} autoFocus={!prompt} value={name} onChange={(e) => setName(e.target.value)} />
        {path === 'skills' && <TextField label={t.skillAbout} hint={t.skillAboutHint} dir="auto" required maxLength={250} value={about} onChange={(e) => setAbout(e.target.value)} />}
        <AreaField label={path === 'skills' ? t.instructions : t.text} required maxLength={16000} className="max-h-96" value={text} onChange={(e) => setText(e.target.value)} />
        {admin && <SwitchField label={t.forEveryone} checked={everyone} onChange={setEveryone} />}
        <Submit work={work} label={prompt ? t.save : path === 'skills' ? t.addSkill : t.addPrompt} saved={!!prompt}>
          {prompt && <Delete name={prompt.name} className="ms-auto" onDelete={async () => { await call('DELETE', `${path}/${prompt.id}`); onDone() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}
