import { CheckIcon, ChevronDownIcon, CloudIcon, SearchIcon, ServerIcon, SquareTerminalIcon } from 'lucide-react'
import { useEffect, useRef, useState, type ComponentProps, type KeyboardEvent, type ReactNode } from 'react'
import { ApiError, call, type Choice, type Effort, type Model, type Server } from './api'
import { cn } from 'cn'
import { DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger } from './components/ui/dropdown-menu'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from './components/ui/input-group'
import { Popover, PopoverContent, PopoverTrigger } from './components/ui/popover'
import { lang, t } from './i18n'
import { KEY_ERRORS, OwnKey } from './OwnKey'

/** Programs on the server that run models for chats. Everyone brings their own key for them. */
export const PROGRAMS = ['claude_code', 'codex', 'opencode']

/** 131072 tokens are "128k", and so are 128000. */
export const size = (n: number) => {
  const k = n % 1000 ? 1024 : 1000
  return n >= k * k ? `${Math.round(n / k / k * 10) / 10}M` : n >= k ? `${Math.round(n / k)}k` : String(n)
}

export function facts(m: Model): string {
  return [m.context && t.context.replace('{n}', size(m.context)), m.vision && t.vision, m.audio && t.audio, m.video && t.video, m.tools && t.tools, m.thinking && t.thinking].filter(Boolean).join(' · ')
}

type Option = { server: Server; name: string | null; info?: Model; label: string }
type Group = { server: Server; items: Option[]; error?: ApiError }
export type Models = { groups: Group[]; current?: Option; /** The model was replaced or removed. The server looks for the best match by itself. */ gone: boolean; /** Asks the servers again. */ reload: () => void }

/**
 * What each server runs right now, and which of it the chat uses.
 * A server with one model is saved without the model's name, so replacing the model just works.
 */
export function useModels(servers: Server[], choice: Choice, /** For embedding models. */ use?: 'vectors'): Models {
  const [models, setModels] = useState<Record<number, Model[] | ApiError>>({})
  const [again, setAgain] = useState(0)
  useEffect(() => {
    let on = true
    for (const s of servers) {
      call<{ models: Model[] }>('GET', `servers/${s.id}/models` + (use ? `?for=${use}` : '')).then((r) => r.models, (e: ApiError) => e)
        .then((r) => { if (on) setModels((m) => ({ ...m, [s.id]: r })) })
    }
    return () => { on = false }
  }, [servers, use, again])

  const groups = servers.map((server): Group => {
    const list = models[server.id]
    if (!Array.isArray(list)) return { server, error: list, items: [{ server, name: null, label: list ? `${server.name} (${KEY_ERRORS.includes(list.code) ? t.keyNeeded : t.serverDown})` : server.name }] }
    if (!list.length) return { server, items: [{ server, name: null, label: `${server.name} (${t.noModel})` }] }
    if (list.length === 1) return { server, items: [{ server, name: null, info: list[0], label: list[0]!.name }] }
    return { server, items: list.map((m) => ({ server, name: m.name, info: m, label: m.name })) }
  })
  return modelsFor({ groups, reload: () => setAgain((n) => n + 1) }, choice)
}

/** The same models for another choice. */
export function modelsFor({ groups, reload }: Pick<Models, 'groups' | 'reload'>, choice: Choice): Models {
  // A server that hasn't answered yet has one nameless model.
  const mine = groups.find((g) => g.server.id === choice.server_id)?.items ?? []
  const current = mine.find((o) => o.name === choice.model) ?? mine.find((o) => o.name === null)
  return { groups, current, gone: !current && choice.model !== null && mine.length > 0, reload }
}

const iconOf = (s: Server) => (['openai', 'anthropic', 'google'].includes(s.kind ?? '') ? <CloudIcon /> : PROGRAMS.includes(s.kind ?? '') ? <SquareTerminalIcon /> : <ServerIcon />)
const keyOf = (o: Option) => `${o.server.id} ${o.name ?? ''}`
/** Longer lists get a search box. */
const SHORT = 6

/** Choices below each other. Up and down move within the column, the other arrows to the next one. */
function Column({ label, children, className }: { label: string; children: ReactNode; className?: string }) {
  const keys = (e: KeyboardEvent<HTMLElement>) => {
    const way = { ArrowDown: 1, ArrowUp: -1 }[e.key]
    const side = { ArrowRight: lang === 'he' ? -1 : 1, ArrowLeft: lang === 'he' ? 1 : -1 }[e.key]
    const options = (c: Element) => [...c.querySelectorAll<HTMLElement>('[role=option]:not(:disabled)')]
    let to: HTMLElement | undefined
    if (way) { const all = options(e.currentTarget); to = all[(all.indexOf(document.activeElement as HTMLElement) + way + all.length) % all.length] }
    if (side) {
      const columns = [...e.currentTarget.parentElement!.querySelectorAll('[role=listbox]')]
      const next = columns[columns.indexOf(e.currentTarget.querySelector('[role=listbox]')!) + side]
      to = next && (next.querySelector<HTMLElement>('[aria-selected=true]') ?? options(next)[0])
    }
    if (to && !(side && e.target instanceof HTMLInputElement)) { e.preventDefault(); to.focus() }
  }
  return (
    <div onKeyDown={keys} className={cn('flex min-h-0 min-w-0 flex-col', className)}>
      <p aria-hidden="true" className="px-3 pt-2.5 pb-1 text-xs font-medium text-muted-foreground max-sm:hidden">{label}</p>
      {children}
    </div>
  )
}

function Row({ selected, children, ...more }: { selected: boolean; children: ReactNode } & ComponentProps<'button'>) {
  const me = useRef<HTMLButtonElement>(null)
  useEffect(() => { if (selected) me.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' }) }, [selected])
  return (
    <button ref={me} type="button" role="option" aria-selected={selected} {...more}
      className="flex w-full shrink-0 cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-start text-sm outline-none hover:bg-accent focus-visible:bg-accent disabled:pointer-events-none disabled:opacity-50 aria-selected:font-medium aria-selected:bg-accent max-sm:w-auto [&>svg]:size-4 [&>svg]:shrink-0 [&>svg]:text-muted-foreground">
      {children}
    </button>
  )
}
const LIST = 'flex min-h-0 gap-0.5 p-1.5 sm:flex-1 sm:flex-col sm:overflow-y-auto'

type Props = { models: Models; choice: Choice; hint?: string; /** Opens downwards. */ below?: boolean; onChoose: (c: Choice) => void; /** How much the model thinks. Without it, there is no column for it. */ effort?: Effort; onEffort?: (e: Effort) => void }

/** Who runs the model, the model, and how much it thinks, next to each other. Can be changed in the middle of a chat. */
export function ModelPicker({ models: { groups, current, gone, reload }, choice, hint, below, onChoose, effort, onEffort }: Props) {
  const [open, setOpen] = useState(false)
  const [at, setAt] = useState<number>()
  const [words, setWords] = useState('')
  const list = useRef<HTMLDivElement>(null)
  const label = current?.label ?? (gone ? `${choice.model} (${t.modelGone})` : t.pick)
  const thinks = !!onEffort && !!current?.info?.effort
  const group = groups.find((g) => g.server.id === (at ?? current?.server.id)) ?? groups[0]
  const find = words.trim().toLowerCase()
  const shown = find ? groups.flatMap((g) => g.items).filter((o) => `${o.label} ${o.server.name}`.toLowerCase().includes(find)) : group?.items ?? []
  const toggle = (on: boolean) => { setOpen(on); if (on) { setAt(undefined); setWords('') } }
  const choose = (o: Option) => {
    onChoose({ server_id: o.server.id, model: o.name })
    setAt(o.server.id)
    // Who wants to can go on and choose how much it thinks.
    if (!onEffort || !o.info?.effort) setOpen(false)
  }
  const locked = !find && group?.error && KEY_ERRORS.includes(group.error.code)
  return (
    <Popover open={open} onOpenChange={toggle}>
      <PopoverTrigger render={<InputGroupButton size="sm" variant="outline" className="min-w-0 shrink" title={hint} aria-label={`${t.model}: ${label}` + (thinks && effort ? `, ${t.effort}: ${t.efforts[effort]}` : '')} />}>
        {current && iconOf(current.server)}
        <bdi className="truncate">{label}</bdi>
        {thinks && effort && <span className="shrink-0 text-muted-foreground">{t.efforts[effort]}</span>}
        <ChevronDownIcon />
      </PopoverTrigger>
      <PopoverContent align={below ? 'start' : 'end'} side={below ? 'bottom' : 'top'} aria-label={t.pick} initialFocus={() => list.current?.querySelector<HTMLElement>('[aria-selected=true]') ?? true}
        className={cn('flex max-h-(--available-height) w-[calc(100vw-1rem)] flex-col overflow-hidden sm:h-88 sm:flex-row', onEffort ? 'sm:w-[42rem]' : 'sm:w-[32rem]')}>
        <Column label={t.provider} className="bg-muted/40 sm:w-44 sm:border-e">
          <div role="listbox" aria-label={t.provider} className={cn(LIST, 'max-sm:overflow-x-auto max-sm:[scrollbar-width:none]')}>
            {groups.map((g) => (
              <Row key={g.server.id} selected={!find && g === group} onClick={() => { setAt(g.server.id); setWords('') }}>
                {iconOf(g.server)}<bdi className="truncate">{g.server.name}</bdi>
                {g.server.id === current?.server.id && <span className="ms-auto size-1.5 shrink-0 rounded-full bg-primary" />}
              </Row>
            ))}
          </div>
        </Column>
        <Column label={t.model} className="sm:flex-1">
          {groups.flatMap((g) => g.items).length > SHORT && (
            <InputGroup className="mx-1.5 my-1 w-auto shrink-0">
              <InputGroupInput type="search" dir={words ? 'auto' : undefined} aria-label={t.searchModels} placeholder={t.searchModels} value={words} onChange={(e) => setWords(e.target.value)}
                onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); if (shown[0]) choose(shown[0]) } }} />
              <InputGroupAddon><SearchIcon /></InputGroupAddon>
            </InputGroup>
          )}
          {locked ? <div className="p-3"><OwnKey server={group.server} error={group.error!.code === 'own_key_missing' ? undefined : group.error} onSaved={reload} /></div> : (
            <div ref={list} role="listbox" aria-label={t.model} className={cn(LIST, 'flex-col max-sm:h-56 max-sm:overflow-y-auto')}>
              {shown.map((o) => {
                const selected = !!current && keyOf(o) === keyOf(current)
                return (
                  <Row key={keyOf(o)} selected={selected} onClick={() => choose(o)}>
                    {find && iconOf(o.server)}
                    <span className="flex min-w-0 flex-1 flex-col">
                      <bdi className="truncate">{o.label}</bdi>
                      {(find || (o.info && facts(o.info))) && <span className="truncate text-xs font-normal text-muted-foreground">{[find && o.server.name, o.info && facts(o.info)].filter(Boolean).join(' · ')}</span>}
                    </span>
                    {selected && <CheckIcon />}
                  </Row>
                )
              })}
              {!shown.length && <p className="p-2 text-sm text-muted-foreground">{t.noModelHit}</p>}
            </div>
          )}
        </Column>
        {onEffort && (
          <Column label={t.effort} className="bg-muted/40 max-sm:border-t sm:w-40 sm:border-s">
            <div role="listbox" aria-label={t.effort} className={cn(LIST, 'max-sm:flex-wrap')}>
              {efforts.map((e) => <Row key={e} disabled={!thinks} selected={thinks && e === (effort ?? '')} onClick={() => { onEffort(e); setOpen(false) }}><span className="flex-1">{t.efforts[e]}</span>{thinks && e === (effort ?? '') && <CheckIcon className="max-sm:hidden" />}</Row>)}
            </div>
            {!thinks && current?.info && <p className="px-3 pb-3 text-xs text-muted-foreground">{t.effortFixed}</p>}
          </Column>
        )}
      </PopoverContent>
    </Popover>
  )
}

const efforts: Effort[] = ['', 'off', 'low', 'medium', 'high', 'max']

/** How much the model thinks before it answers, for several models at once. */
export function EffortPicker({ effort, onChoose }: { effort: Effort; onChoose: (e: Effort) => void }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={<InputGroupButton size="sm" variant="outline" aria-label={`${t.effort}: ${t.efforts[effort]}`} />}>
        <span className="text-muted-foreground max-sm:hidden">{t.effort}</span>{t.efforts[effort]}<ChevronDownIcon />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" side="top" className="w-40">
        <DropdownMenuGroup>
          <DropdownMenuLabel>{t.effort}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={effort} onValueChange={(e: Effort) => onChoose(e)}>
            {efforts.map((e) => <DropdownMenuRadioItem key={e} value={e} closeOnClick>{t.efforts[e]}</DropdownMenuRadioItem>)}
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
