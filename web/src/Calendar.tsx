import { CalendarDaysIcon, CalendarIcon, ChevronLeftIcon, ChevronRightIcon, ClockIcon, MapPinIcon, PlusIcon, RefreshCwIcon, RepeatIcon, Settings2Icon, TextIcon, UnplugIcon, UsersIcon } from 'lucide-react'
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { ApiError, call, type CalendarAccount, type CalendarEvent, type CalendarMonth, type EventDetails, type OneCalendar, type User } from './api'
import { Alert, AlertDescription, AlertTitle } from './components/ui/alert'
import { Badge } from './components/ui/badge'
import { Button } from './components/ui/button'
import { Dialog, DialogContent, DialogHeader, DialogTitle } from './components/ui/dialog'
import { DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from './components/ui/dropdown-menu'
import { Empty, EmptyDescription, EmptyHeader } from './components/ui/empty'
import { Field, FieldDescription, FieldGroup, FieldLegend, FieldSet } from './components/ui/field'
import { Item, ItemContent, ItemDescription, ItemGroup, ItemTitle } from './components/ui/item'
import { Skeleton } from './components/ui/skeleton'
import { Spinner } from './components/ui/spinner'
import { ErrorText } from './ErrorText'
import { AreaField, Cards, Choices, Delete, PickField, Row, Rows, Submit, Sure, SwitchField, TextField, useWork } from './forms'
import { lang, t } from './i18n'
import { IconButton } from './IconButton'
import { cn } from './lib/utils'

const DAYS = ['SU', 'MO', 'TU', 'WE', 'TH', 'FR', 'SA']
const HOUR = 3600_000

/** How the user's country writes times, if it speaks the language of the app. */
const locale = () => navigator.languages.find((l) => l.split('-')[0] === lang) ?? lang
/** 0 is Sunday. */
function firstDay(): number {
  const l = new Intl.Locale(locale()) as Intl.Locale & { getWeekInfo?: () => { firstDay: number }; weekInfo?: { firstDay: number } }
  return ((l.getWeekInfo?.() ?? l.weekInfo)?.firstDay ?? (lang === 'he' ? 7 : 1)) % 7
}
const format = (d: Date, how: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(locale(), how).format(d)
const time = (seconds: number) => format(new Date(seconds * 1000), { timeStyle: 'short' })
/** A day as the server writes it. */
const dayOf = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
const dateOf = (day: string) => new Date(day + 'T00:00')
const plus = (d: Date, days: number) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + days)
/** The value of an input for a day or a time, some milliseconds later. Clock changes don't matter here. */
const later = (value: string, by: number) => new Date(read(value) + by).toISOString().slice(0, value.length)
const read = (value: string) => Date.parse(value.length > 10 ? value + ':00Z' : value)

/** The days of the page with this month, in whole weeks. */
function pageOf(month: Date): Date[] {
  const start = plus(month, -((month.getDay() - firstDay() + 7) % 7))
  const length = new Date(month.getFullYear(), month.getMonth() + 1, 0).getDate() + Math.round((month.getTime() - start.getTime()) / (24 * HOUR))
  return Array.from({ length: Math.ceil(length / 7) * 7 }, (_, i) => plus(start, i))
}

/** The first and the last day of an event. */
const span = ({ at }: CalendarEvent): [string, string] => typeof at.start === 'string' ? [at.start, at.end as string] : [dayOf(new Date(at.start * 1000)), dayOf(new Date(Math.max(at.start, (at.end as number) - 1) * 1000))]
const order = (a: CalendarEvent, b: CalendarEvent) => (typeof a.at.start === 'string' ? 0 : a.at.start) - (typeof b.at.start === 'string' ? 0 : b.at.start) || a.at.title.localeCompare(b.at.title)
const nameOf = (c: OneCalendar) => c.name || t.calendar

/** When an event is, as seen from one day. */
function whenOf(e: CalendarEvent, day: string): string {
  const { start, end } = e.at
  if (typeof start === 'string' || typeof end === 'string') return t.wholeDay
  const [first, last] = span(e)
  if (first === last) return start === end ? time(start) : new Intl.DateTimeFormat(locale(), { timeStyle: 'short' }).formatRange(new Date(start * 1000), new Date(end * 1000))
  return day === first ? t.fromTime.replace('{q}', time(start)) : day === last ? t.untilTime.replace('{q}', time(end)) : t.wholeDay
}

const Dot = ({ color, className }: { color: string; className?: string }) => <span aria-hidden className={cn('size-2 shrink-0 rounded-full', className)} style={{ backgroundColor: color }} />

/** What is open: an event that exists, or a day for a new one. */
type Open = CalendarEvent | string

export function Calendar({ user, onServers }: { user: User; /** Opens the settings for calendar servers. */ onServers: () => void }) {
  const [today, setToday] = useState(() => dayOf(new Date()))
  const [month, setMonth] = useState(() => { const d = new Date(); return new Date(d.getFullYear(), d.getMonth(), 1) })
  const [day, setDay] = useState(today)
  const [data, setData] = useState<CalendarMonth>()
  const [error, setError] = useState<unknown>()
  const [loading, setLoading] = useState(false)
  const [syncing, setSyncing] = useState(false)
  const [open, setOpen] = useState<Open>()
  const [manage, setManage] = useState(false)
  const days = pageOf(month)
  const [from, to] = [dayOf(days[0]!), dayOf(plus(days.at(-1)!, 1))]

  // Only the answer to the newest question counts.
  const newest = useRef(0)
  const load = useCallback(async () => {
    const mine = ++newest.current
    setLoading(true)
    setError(undefined)
    try {
      let all: CalendarMonth | undefined
      let next: string | null = null
      do {
        const part: CalendarMonth = await call('GET', `calendar?from=${from}&to=${to}${next ? `&after=${next}` : ''}`)
        if (newest.current !== mine) return
        all = { ...part, events: [...all?.events ?? [], ...part.events] }
        next = part.next
      } while (next)
      setData(all)
    } catch (e) {
      if (newest.current === mine) setError(e)
    }
    if (newest.current === mine) setLoading(false)
  }, [from, to])
  useEffect(() => { void load() }, [load])
  // What runs for a longer time loads the month that is open when it is done.
  const reload = useRef(load)
  useEffect(() => { reload.current = load }, [load])

  const here = useRef(true)
  useEffect(() => { here.current = true; return () => { here.current = false; newest.current++ } }, [])
  const busy = useRef(false)
  /** Asks the calendar servers what is new. */
  const sync = useCallback(async (now: boolean) => {
    if (busy.current) return
    busy.current = true
    setSyncing(true)
    try {
      for (let first = now, more = true; more && here.current; first = false) {
        const r = await call<{ changed: boolean; more: boolean }>('POST', first ? 'calendar/sync?now=1' : 'calendar/sync')
        more = r.more
        // Also when nothing changed, to show or hide the problems of an account.
        if (here.current && (r.changed || !more)) await reload.current()
      }
    } catch (e) {
      setError(e)
    }
    busy.current = false
    setSyncing(false)
  }, [])
  const connected = !!data?.accounts.length
  useEffect(() => { if (connected) void sync(false) }, [connected, sync])

  // It may stay open for days.
  useEffect(() => {
    const look = () => { if (document.visibilityState !== 'visible') return; setToday(dayOf(new Date())); if (connected) void sync(false) }
    document.addEventListener('visibilitychange', look)
    return () => document.removeEventListener('visibilitychange', look)
  }, [connected, sync])

  if (!data) return <div className="mx-auto w-full max-w-3xl p-4">{error ? <ErrorText error={error} /> : <Skeleton className="h-96" />}</div>

  const calendars = new Map(data.calendars.map((c) => [c.id, c]))
  const colorOf = (e: CalendarEvent) => calendars.get(e.calendar)?.color ?? '#888888'
  const byDay = new Map<string, CalendarEvent[]>()
  for (const e of data.events.filter((e) => calendars.has(e.calendar)).sort(order)) {
    const [first, last] = span(e)
    for (const d of days.map(dayOf)) if (d >= first && d <= last) byDay.set(d, [...byDay.get(d) ?? [], e])
  }
  const go = (d: Date, chosen?: string) => {
    setMonth(new Date(d.getFullYear(), d.getMonth(), 1))
    setDay(chosen ?? (today.startsWith(dayOf(d).slice(0, 7)) ? today : dayOf(new Date(d.getFullYear(), d.getMonth(), 1))))
  }
  const hide = async (c: OneCalendar, hidden: boolean) => {
    setData((d) => d && { ...d, calendars: d.calendars.map((x) => (x.id === c.id ? { ...x, hidden } : x)) })
    try { await call('POST', `calendar/calendars/${c.id}`, { hidden }) } catch (e) { setError(e) }
    await load()
  }
  const broken = data.accounts.filter((a) => a.error)
  const list = byDay.get(day) ?? []
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
      <div className="flex flex-wrap items-center gap-1 px-3 pb-2">
        <IconButton label={t.lastMonth} onClick={() => go(new Date(month.getFullYear(), month.getMonth() - 1, 1))}><ChevronLeftIcon className="rtl:rotate-180" /></IconButton>
        <IconButton label={t.nextMonth} onClick={() => go(new Date(month.getFullYear(), month.getMonth() + 1, 1))}><ChevronRightIcon className="rtl:rotate-180" /></IconButton>
        <h2 aria-live="polite" className="px-1 text-base font-medium">{format(month, { month: 'long', year: 'numeric' })}</h2>
        {(loading || syncing) && <Spinner className="size-4 text-muted-foreground" />}
        <div className="ms-auto flex items-center gap-1">
          <Button variant="outline" size="sm" onClick={() => go(dateOf(today), today)}>{t.today}</Button>
          {connected && <IconButton label={t.syncNow} disabled={syncing} focusableWhenDisabled onClick={() => void sync(true)}><RefreshCwIcon /></IconButton>}
          <DropdownMenu>
            <DropdownMenuTrigger render={<Button variant="ghost" size="icon-sm" aria-label={t.calendars} title={t.calendars} />}><CalendarDaysIcon /></DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="w-64">
              {data.calendars.length > 0 && <>
                <DropdownMenuGroup>
                  {data.calendars.map((c) => <DropdownMenuCheckboxItem key={c.id} checked={!c.hidden} closeOnClick={false} onCheckedChange={(on) => void hide(c, !on)}><Dot color={c.color} /><bdi className="truncate">{nameOf(c)}</bdi></DropdownMenuCheckboxItem>)}
                </DropdownMenuGroup>
                <DropdownMenuSeparator />
              </>}
              <DropdownMenuGroup><DropdownMenuItem onClick={() => setManage(true)}><Settings2Icon />{t.manageCalendars}</DropdownMenuItem></DropdownMenuGroup>
            </DropdownMenuContent>
          </DropdownMenu>
          <Button size="sm" aria-label={t.newEvent} onClick={() => setOpen(day)}><PlusIcon data-icon="inline-start" /><span className="max-sm:hidden">{t.newEvent}</span></Button>
        </div>
      </div>
      {(!!error || broken.length > 0) && (
        <div className="flex flex-col gap-2 px-3 pb-2">
          <ErrorText error={error} />
          {broken.map((a) => <Alert key={a.id} variant="destructive"><UnplugIcon /><AlertTitle><bdi>{a.server}</bdi> (<bdi>{a.username}</bdi>)</AlertTitle><AlertDescription>{t.errors[a.error] ?? a.error}</AlertDescription></Alert>)}
        </div>
      )}
      <div className="flex flex-1 flex-col border-t lg:min-h-0 lg:flex-row">
        <div className="flex min-w-0 flex-col md:min-h-[36rem] md:flex-1">
          <div aria-hidden className="grid grid-cols-7 border-b text-center text-xs text-muted-foreground">
            {days.slice(0, 7).map((d) => <span key={d.getDay()} className="truncate py-1.5">{format(d, { weekday: 'short' })}</span>)}
          </div>
          <ul aria-label={format(month, { month: 'long', year: 'numeric' })} className="grid flex-1 auto-rows-fr grid-cols-7">
            {days.map((d) => {
              const key = dayOf(d)
              const all = byDay.get(key) ?? []
              const shown = all.length > 3 ? 2 : 3
              return (
                <li key={key} className={cn('relative flex min-h-14 min-w-0 flex-col gap-0.5 overflow-hidden border-e border-b p-1 md:min-h-24', d.getMonth() !== month.getMonth() && 'bg-muted/40', key === day && 'bg-accent')}>
                  <button type="button" aria-pressed={key === day} aria-current={key === today ? 'date' : undefined} aria-label={`${format(d, { dateStyle: 'full' })}, ${t.events(all.length)}`} onClick={() => setDay(key)} onDoubleClick={() => setOpen(key)}
                    className="flex justify-center rounded-sm outline-none after:absolute after:inset-0 focus-visible:after:ring-3 focus-visible:after:ring-ring/50 focus-visible:after:ring-inset md:justify-start">
                    <span className={cn('grid size-6 place-items-center rounded-full text-xs tabular-nums', d.getMonth() !== month.getMonth() && 'text-muted-foreground', key === today && 'bg-primary font-medium text-primary-foreground')}>{d.getDate()}</span>
                  </button>
                  <span aria-hidden className="flex justify-center gap-0.5 md:hidden">{all.slice(0, 4).map((e) => <Dot key={e.id + e.at.key} color={colorOf(e)} className="size-1.5" />)}</span>
                  <div className="hidden flex-col gap-0.5 md:flex">
                    {all.slice(0, shown).map((e) => <Chip key={e.id + e.at.key} event={e} first={span(e)[0] === key} color={colorOf(e)} onOpen={() => setOpen(e)} />)}
                    {all.length > shown && <span aria-hidden className="px-1 text-xs text-muted-foreground">{t.moreEvents.replace('{n}', String(all.length - shown))}</span>}
                  </div>
                </li>
              )
            })}
          </ul>
        </div>
        <section aria-label={format(dateOf(day), { dateStyle: 'full' })} className="flex shrink-0 flex-col gap-3 p-4 lg:w-80 lg:overflow-y-auto">
          <h3 className="font-medium">{format(dateOf(day), { weekday: 'long', day: 'numeric', month: 'long' })}</h3>
          {list.length === 0 ? <Empty className="p-6"><EmptyHeader><EmptyDescription>{data.calendars.length ? t.noEvents : t.noEventsYet}</EmptyDescription></EmptyHeader></Empty> : (
            <ItemGroup className="gap-2">
              {list.map((e) => (
                <div role="listitem" key={e.id + e.at.key}>
                  <Item size="sm" variant="outline" className="w-full items-stretch text-start hover:bg-muted" render={<button type="button" onClick={() => setOpen(e)} />}>
                    <span aria-hidden className="w-1 shrink-0 rounded-full" style={{ backgroundColor: colorOf(e) }} />
                    <ItemContent className="min-w-0">
                      <ItemTitle className="w-full"><bdi className="wrap-anywhere">{e.at.title || t.noTitle}</bdi></ItemTitle>
                      <ItemDescription className="flex flex-wrap items-center gap-x-2"><span>{whenOf(e, day)}</span>{e.at.repeats && <RepeatIcon role="img" aria-label={t.repeats} className="size-3.5" />}{e.at.place && <bdi className="truncate">{e.at.place}</bdi>}</ItemDescription>
                    </ItemContent>
                  </Item>
                </div>
              ))}
            </ItemGroup>
          )}
          {data.large > 0 && <p className="text-xs text-muted-foreground">{t.largeEvents(data.large)}</p>}
        </section>
      </div>
      {open !== undefined && <OpenEvent open={open} data={data} today={today} onClose={() => setOpen(undefined)} onChanged={(at) => { setOpen(undefined); if (at && (at < from || at >= to)) go(dateOf(at), at); else { if (at) setDay(at); void load() } }} />}
      {manage && <Manage data={data} admin={user.admin} onServers={onServers} onClose={() => setManage(false)} onChanged={load} onSync={() => void sync(true)} />}
    </div>
  )
}

/** An event inside of a day of the month. */
function Chip({ event: { at }, first, color, onOpen }: { event: CalendarEvent; first: boolean; color: string; onOpen: () => void }) {
  const whole = typeof at.start === 'string'
  return (
    <button type="button" onClick={onOpen} title={at.title} className="relative z-1 flex min-w-0 items-center gap-1 rounded-sm px-1 text-start text-xs leading-5 outline-none hover:bg-foreground/10 focus-visible:ring-2 focus-visible:ring-ring"
      style={whole ? { backgroundColor: `color-mix(in oklab, ${color} 25%, transparent)` } : undefined}>
      {!whole && <Dot color={color} className="size-1.5" />}
      {!whole && first && <span className="shrink-0 text-muted-foreground tabular-nums max-2xl:hidden">{time(at.start as number)}</span>}
      <bdi className="truncate">{at.title || t.noTitle}</bdi>
    </button>
  )
}

/** Reads everything about an event before it can be changed. */
function OpenEvent({ open, data, today, onClose, onChanged }: { open: Open; data: CalendarMonth; today: string; onClose: () => void; onChanged: (at?: string) => void }) {
  const [details, setDetails] = useState<EventDetails>()
  const [error, setError] = useState<unknown>()
  const fresh = typeof open === 'string'
  useEffect(() => {
    if (fresh) return
    call<{ event: EventDetails }>('GET', `calendar/events/${open.id}?at=${encodeURIComponent(open.at.key)}`).then((r) => setDetails(r.event), setError)
  }, [open, fresh])
  const calendar = fresh ? undefined : data.calendars.find((c) => c.id === open.calendar)
  const form = fresh || calendar?.writable
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle className="pe-6"><bdi className="wrap-anywhere">{fresh ? t.newEvent : form ? t.changeEvent : open.at.title || t.noTitle}</bdi></DialogTitle></DialogHeader>
        {fresh ? <EventForm day={open} data={data} today={today} onChanged={onChanged} />
          : !details ? error ? <ErrorText error={error} /> : <Skeleton className="h-40" />
          : form ? <EventForm id={open.id} calendar={open.calendar} details={details} data={data} today={today} onChanged={onChanged} />
          : <Facts details={details} calendar={calendar} />}
      </DialogContent>
    </Dialog>
  )
}

/** An event that can only be read. */
function Facts({ details: d, calendar }: { details: EventDetails; calendar?: OneCalendar }) {
  const when = (v: string) => v.length > 10 ? format(new Date(v), { dateStyle: 'full', timeStyle: 'short' }) : format(dateOf(v), { dateStyle: 'full' })
  const line = (icon: ReactNode, text: ReactNode) => <div className="flex gap-3 [&>svg]:mt-0.5 [&>svg]:size-4 [&>svg]:shrink-0 [&>svg]:text-muted-foreground">{icon}<div className="min-w-0 wrap-anywhere whitespace-pre-wrap">{text}</div></div>
  return (
    <div className="flex flex-col gap-3">
      {line(<ClockIcon />, <>{when(d.start)}{d.end !== d.start && <><br />{when(d.end)}</>}</>)}
      {d.repeats && line(<RepeatIcon />, t.repeats)}
      {d.place && line(<MapPinIcon />, <bdi>{d.place}</bdi>)}
      {d.guests.length > 0 && line(<UsersIcon />, <bdi>{d.guests.join(', ')}</bdi>)}
      {d.notes && line(<TextIcon />, <bdi>{d.notes}</bdi>)}
      {calendar && line(<CalendarIcon />, <><bdi>{nameOf(calendar)}</bdi> · <span className="text-muted-foreground">{t.readOnly}</span></>)}
    </div>
  )
}

type Every = EventDetails['repeat']

function EventForm({ id, calendar, details: d, day, data, today, onChanged }: { id?: number; calendar?: number; details?: EventDetails; day?: string; data: CalendarMonth; today: string; /** With the day where it is now. */ onChanged: (at?: string) => void }) {
  // A new event begins at the next full hour, or in the morning of another day.
  const [times, setTimes] = useState(() => {
    if (d) return { start: d.start, end: d.end }
    const start = `${day}T${day === today && new Date().getHours() < 23 ? String(new Date().getHours() + 1).padStart(2, '0') : '09'}:00`
    return { start, end: later(start, HOUR) }
  })
  const [title, setTitle] = useState(d?.title ?? '')
  const [place, setPlace] = useState(d?.place ?? '')
  const [notes, setNotes] = useState(d?.notes ?? '')
  const [repeat, setRepeat] = useState<Every>(d?.repeat ?? 'never')
  const [interval, setInterval] = useState(String(d?.interval ?? 1))
  const [days, setDays] = useState(d?.days ?? [])
  const [until, setUntil] = useState(() => (typeof d?.until === 'number' ? dayOf(new Date(d.until * 1000)) : d?.until ?? ''))
  const [only, setOnly] = useState(true)
  const writable = data.calendars.filter((c) => c.writable)
  const [into, setInto] = useState(writable.find((c) => !c.hidden)?.id ?? writable[0]?.id)
  const work = useWork()
  const whole = times.start.length === 10
  const one = !!d?.repeats && only
  const rule = JSON.stringify([repeat, interval, days, until])
  const [oldRule] = useState(rule)

  const setWhole = (on: boolean) => setTimes(({ start, end }) => on ? { start: start.slice(0, 10), end: end.slice(0, 10) } : { start: start + 'T09:00', end: end + (end > start ? 'T09:00' : 'T10:00') })
  const setStart = (start: string) => setTimes((o) => {
    const by = read(start) - read(o.start)
    // Moving the start keeps the length. Half-typed dates are no dates.
    return { start, end: Number.isFinite(by) && read(o.end) >= read(o.start) ? later(o.end, by) : o.end }
  })
  const save = work.submit(async () => {
    const same = one || repeat === 'other' || (!!d && rule === oldRule)
    await call('POST', id === undefined ? 'calendar/events' : `calendar/events/${id}`, {
      calendar: id === undefined ? into : undefined, at: d?.key, only: one, title, place, notes, ...times,
      ...(same ? {} : { repeat, interval: Number(interval) || 1, days: repeat === 'week' ? days : [], until: until || null }),
    })
    onChanged(times.start.slice(0, 10))
  })
  // Somebody else changed or deleted it, so what is open here is old.
  const old = work.error instanceof ApiError && work.error.code === 'calendar_changed'
  const when = whole ? 'date' : 'datetime-local'
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <TextField label={t.eventTitle} dir="auto" required autoFocus maxLength={200} value={title} onChange={(e) => setTitle(e.target.value)} />
        {d?.repeats && <Cards label={t.changeWhich} value={only ? 'one' : 'all'} onChange={(v) => setOnly(v === 'one')} items={[{ value: 'one', label: t.onlyThis }, { value: 'all', label: t.allTimes }]} />}
        <SwitchField label={t.wholeDay} checked={whole} onChange={setWhole} />
        <div className="grid gap-4 sm:grid-cols-2">
          <TextField label={t.starts} type={when} required value={times.start} onChange={(e) => setStart(e.target.value)} />
          <TextField label={t.ends} type={when} required min={times.start} value={times.end} onChange={(e) => setTimes({ ...times, end: e.target.value })} />
        </div>
        {!one && <PickField<Every> label={t.repeat} value={repeat} onChange={setRepeat} items={(['never', 'day', 'week', 'month', 'year', ...(d?.repeat === 'other' ? ['other' as const] : [])] as Every[]).map((value) => ({ value, label: t.every[value] }))} />}
        {!one && repeat !== 'never' && repeat !== 'other' && (
          <>
            <div className="grid gap-4 sm:grid-cols-2">
              <TextField label={t.interval[repeat]} type="number" dir="ltr" required min={1} max={99} value={interval} onChange={(e) => setInterval(e.target.value)} />
              <TextField label={t.lastDay} hint={t.lastDayHint} type="date" min={times.start.slice(0, 10)} value={until} onChange={(e) => setUntil(e.target.value)} />
            </div>
            {repeat === 'week' && (
              <FieldSet>
                <FieldLegend variant="label">{t.onDays}</FieldLegend>
                <Choices items={DAYS.map((_, i) => (i + firstDay()) % 7).map((i) => ({ value: DAYS[i]!, label: format(new Date(2023, 0, 1 + i), { weekday: 'long' }) }))} chosen={days} onChange={setDays} />
                <FieldDescription>{t.onDaysHint}</FieldDescription>
              </FieldSet>
            )}
          </>
        )}
        <TextField label={t.place} dir="auto" maxLength={200} value={place} onChange={(e) => setPlace(e.target.value)} />
        <AreaField label={t.notes} maxLength={4000} value={notes} onChange={(e) => setNotes(e.target.value)} />
        {id === undefined && writable.length > 1 && <PickField label={t.calendar} value={into!} onChange={setInto} items={writable.map((c) => ({ value: c.id, label: nameOf(c) }))} />}
        {id !== undefined && data.calendars.length > 1 && <Field><FieldDescription className="flex items-center gap-2"><Dot color={data.calendars.find((c) => c.id === calendar)!.color} /><bdi>{nameOf(data.calendars.find((c) => c.id === calendar)!)}</bdi></FieldDescription></Field>}
        {!!d?.guests.length && <Alert><UsersIcon /><AlertTitle>{t.guests}</AlertTitle><AlertDescription><p><bdi className="wrap-anywhere">{d.guests.join(', ')}</bdi></p><p>{t.guestsHint}</p></AlertDescription></Alert>}
        <Submit work={work} label={t.save}>
          {old && <Button type="button" variant="outline" onClick={() => onChanged()}>{t.showNewest}</Button>}
          {id !== undefined && <Delete name={d!.title || t.noTitle} hint={d!.repeats ? (one ? t.deletesOne : t.deletesAll) : undefined} className="ms-auto" onDelete={async () => { await call('DELETE', `calendar/events/${id}${one ? `?at=${encodeURIComponent(d!.key)}` : ''}`); onChanged() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}

/** The calendars that are only here, and the accounts on other servers. */
function Manage({ data, admin, onServers, onClose, onChanged, onSync }: { data: CalendarMonth; admin: boolean; onServers: () => void; onClose: () => void; onChanged: () => Promise<unknown>; onSync: () => void }) {
  const [leave, setLeave] = useState<CalendarAccount>()
  const [adding, setAdding] = useState(false)
  const [connecting, setConnecting] = useState(false)
  const own = data.calendars.filter((c) => c.account === null)
  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto sm:max-w-lg">
        <DialogHeader><DialogTitle>{t.calendars}</DialogTitle></DialogHeader>
        <div className="flex min-w-0 flex-col gap-6">
          <section className="flex flex-col gap-3">
            <div className="flex flex-col gap-1"><h3 className="font-medium">{t.ownCalendars}</h3><p className="text-muted-foreground">{t.ownCalendarsHint}</p></div>
            {own.length > 0 && <Rows>{own.map((c) => <Row key={c.id} icon={<Dot color={c.color} className="size-3" />} title={<bdi>{nameOf(c)}</bdi>}><CalendarForm calendar={c} onDone={onChanged} /></Row>)}</Rows>}
            {adding ? <CalendarForm onDone={async () => { await onChanged(); setAdding(false) }} /> : <Button variant="outline" size="sm" className="self-start" onClick={() => setAdding(true)}><PlusIcon data-icon="inline-start" />{t.addCalendar}</Button>}
          </section>
          <section className="flex flex-col gap-3">
            <div className="flex flex-col gap-1"><h3 className="font-medium">{t.otherCalendars}</h3><p className="text-muted-foreground">{data.servers.length ? t.otherCalendarsHint : admin ? t.noCalendarServersAdmin : t.noCalendarServers}</p></div>
            {data.accounts.length > 0 && (
              <ul className="flex flex-col divide-y">
                {data.accounts.map((a) => (
                  <li key={a.id} className="flex items-center gap-2 py-2">
                    <span className="flex min-w-0 flex-1 flex-col"><bdi className="truncate font-medium">{a.server}</bdi><bdi className="truncate text-muted-foreground">{a.username}</bdi></span>
                    {a.error && <Badge variant="destructive" className="max-w-40"><span className="truncate">{t.errors[a.error] ?? a.error}</span></Badge>}
                    <Button variant="outline" size="sm" onClick={() => setLeave(a)}>{t.disconnect}</Button>
                  </li>
                ))}
              </ul>
            )}
            {data.servers.length === 0 ? admin && <Button variant="outline" size="sm" className="self-start" onClick={onServers}>{t.addCalendarServer}</Button>
              : connecting ? <Connect data={data} onDone={async () => { await onChanged(); setConnecting(false); onSync() }} />
              : <Button variant="outline" size="sm" className="self-start" onClick={() => setConnecting(true)}><PlusIcon data-icon="inline-start" />{t.connectCalendar}</Button>}
          </section>
        </div>
        {leave && <Sure open onOpenChange={(o) => { if (!o) setLeave(undefined) }} title={t.disconnectSure.replace('{name}', () => leave.server)} hint={t.disconnectHint} label={t.disconnect} onDo={async () => { await call('DELETE', `calendar/accounts/${leave.id}`); await onChanged() }} />}
      </DialogContent>
    </Dialog>
  )
}

function CalendarForm({ calendar, onDone }: { calendar?: OneCalendar; onDone: () => Promise<unknown> }) {
  const [name, setName] = useState(calendar ? nameOf(calendar) : '')
  const [color, setColor] = useState(calendar?.color ?? '#16a34a')
  const work = useWork()
  const save = work.submit(async () => { await call('POST', calendar ? `calendar/calendars/${calendar.id}` : 'calendar/calendars', { name, color }); await onDone() })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <div className="flex gap-4 [&>:last-child]:w-20">
          <TextField label={t.name} dir="auto" required maxLength={100} autoFocus={!calendar} value={name} onChange={(e) => setName(e.target.value)} />
          <TextField label={t.color} type="color" className="p-1" value={color} onChange={(e) => setColor(e.target.value)} />
        </div>
        <Submit work={work} label={calendar ? t.save : t.addCalendar} saved={!!calendar}>
          {calendar && <Delete name={nameOf(calendar)} hint={t.removeCalendarHint} className="ms-auto" onDelete={async () => { await call('DELETE', `calendar/calendars/${calendar.id}`); await onDone() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}

function Connect({ data, onDone }: { data: CalendarMonth; onDone: () => Promise<unknown> }) {
  const [server, setServer] = useState(data.servers[0]!.id)
  const [username, setUsername] = useState('')
  const [password, setPassword] = useState('')
  const work = useWork()
  const save = work.submit(async () => { await call('POST', 'calendar/accounts', { server, username, password }); await onDone() })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <PickField label={t.server} value={server} onChange={setServer} items={data.servers.map((s) => ({ value: s.id, label: s.name }))} />
        <TextField label={t.username} dir="ltr" required autoFocus autoComplete="off" maxLength={100} value={username} onChange={(e) => setUsername(e.target.value)} />
        <TextField label={t.password} hint={t.appPassword} dir="ltr" type="password" required autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
        <Submit work={work} label={t.connect} busyLabel={t.testing} />
      </FieldGroup>
    </form>
  )
}
