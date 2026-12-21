import { InfoIcon, PlusIcon, Trash2Icon, TriangleAlertIcon, XIcon } from 'lucide-react'
import { useState } from 'react'
import { call, type Banner } from './api'
import { Alert, AlertAction, AlertDescription } from './components/ui/alert'
import { Button } from './components/ui/button'
import { FieldGroup } from './components/ui/field'
import { AreaField, PickField, Section, Submit, useWork } from './forms'
import { t } from './i18n'
import { IconButton } from './IconButton'
import { Markdown } from './Markdown'

const closed = (): string[] => JSON.parse(localStorage.getItem('banners') ?? '[]')

/** Messages from the admins. Who closed one sees it again only after it was changed. */
export function Banners({ banners }: { banners: Banner[] }) {
  const [hidden, setHidden] = useState(closed)
  const close = (text: string) => {
    // Forgets those that no longer exist.
    const next = [...hidden.filter((h) => banners.some((b) => b.text === h)), text]
    localStorage.setItem('banners', JSON.stringify(next))
    setHidden(next)
  }
  const shown = banners.filter((b) => !hidden.includes(b.text))
  if (!shown.length) return null
  return (
    <div className="mx-auto flex max-h-[40svh] w-full max-w-3xl flex-col gap-2 overflow-y-auto px-4 pb-2">
      {shown.map((b) => (
        <Alert key={b.text} role="note" className="shrink-0 pe-10">
          {b.kind === 'warning' ? <TriangleAlertIcon /> : <InfoIcon />}
          <AlertDescription className="text-foreground"><Markdown text={b.text} className="gap-1" /></AlertDescription>
          <AlertAction className="top-1 end-1"><IconButton label={t.closeBanner} onClick={() => close(b.text)}><XIcon /></IconButton></AlertAction>
        </Alert>
      ))}
    </div>
  )
}

const MAX = 5

export function EditBanners({ value, onSaved }: { value: string; onSaved: () => void }) {
  const [list, setList] = useState(() => (JSON.parse(value) as Banner[]).map((b, key) => ({ ...b, key })))
  const work = useWork()
  const set = (key: number, b: Partial<Banner>) => setList((l) => l.map((x) => (x.key === key ? { ...x, ...b } : x)))
  const save = work.submit(async () => {
    await call('POST', 'settings', { banners: JSON.stringify(list.map(({ kind, text }) => ({ kind, text: text.trim() }))) })
    onSaved()
  })
  return (
    <Section title={t.banners} hint={t.bannersHint}>
      <form onSubmit={save}>
        <FieldGroup>
          {list.map((b) => (
            <FieldGroup key={b.key} className="gap-3 rounded-lg border p-3">
              <AreaField label={t.message} hint={t.markdownHint} required maxLength={1000} value={b.text} onChange={(e) => set(b.key, { text: e.target.value })} />
              <PickField<Banner['kind']> label={t.kindOfBanner} value={b.kind} onChange={(kind) => set(b.key, { kind })} items={[{ value: 'info', label: t.bannerKinds.info }, { value: 'warning', label: t.bannerKinds.warning }]} />
              <Button type="button" variant="outline" size="sm" className="self-start" onClick={() => setList((l) => l.filter((x) => x.key !== b.key))}><Trash2Icon data-icon="inline-start" />{t.remove}</Button>
            </FieldGroup>
          ))}
          <Submit work={work} label={t.save} saved>
            {list.length < MAX && <Button type="button" variant="outline" className="order-first" onClick={() => setList((l) => [...l, { kind: 'info', text: '', key: Math.max(-1, ...l.map((x) => x.key)) + 1 }])}><PlusIcon data-icon="inline-start" />{t.addBanner}</Button>}
          </Submit>
        </FieldGroup>
      </form>
    </Section>
  )
}
