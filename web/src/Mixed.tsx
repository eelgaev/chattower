import { BlendIcon } from 'lucide-react'
import { useId, useRef } from 'react'
import type { Choice, Mixed } from './api'
import { Button } from './components/ui/button'
import { Combobox, ComboboxContent, ComboboxEmpty, ComboboxInput, ComboboxItem, ComboboxList, ComboboxTrigger } from './components/ui/combobox'
import { Field, FieldDescription, FieldGroup, FieldLabel } from './components/ui/field'
import { InputGroupButton } from './components/ui/input-group'
import { Popover, PopoverContent, PopoverTrigger } from './components/ui/popover'
import { SwitchField } from './forms'
import { lang, t } from './i18n'
import { cn } from './lib/utils'
import { ModelPicker, modelsFor, type Models } from './ModelPicker'

const CODES = 'af am ar az be bg bn bs ca cs cy da de el en es et eu fa fi fil fr ga gl gu he hi hr hu hy id is it ja ka kk km kn ko ky lo lt lv mk ml mn mr ms my nb ne nl pa pl ps pt pt-BR ro ru si sk sl so sq sr sv sw ta te tg th tk tr uk ur uz vi yi zh-Hans zh-Hant zu'.split(' ')
const names = (l: string) => { const n = new Intl.DisplayNames([l], { type: 'language' }); return (code: string) => n.of(code) ?? code }
type Language = { /** Models know languages best by their English names. */ name: string; label: string }
/** The language of the message comes first. */
const languages = (): Language[] => {
  const [here, english] = [names(lang), names('en')]
  return [{ name: '', label: t.sameLanguage }, ...CODES.map((c) => ({ name: english(c), label: here(c) })).sort((a, b) => a.label.localeCompare(b.label, lang))]
}

/** The model that writes the final text if the user hasn't chosen one before: another than the first, if there is one. */
const other = ({ groups, current }: Models): Choice => {
  const all = groups.flatMap((g) => g.items)
  const o = all.find((o) => o.info && o !== current) ?? current ?? all[0]
  return { server_id: o?.server.id ?? null, model: o?.name ?? null }
}

type Props = { models: Models; mixed: Mixed | null; /** What the user had the last time. */ last?: Mixed; onChange: (m: Mixed | null) => void }

/** Mixed mode: the model of the chat thinks and uses tools, and a second one writes the final text, in any language. */
export function MixedMenu({ models, mixed, last, onChange }: Props) {
  const id = useId()
  const anchor = useRef<HTMLButtonElement>(null)
  const all = languages()
  const writer = mixed ? modelsFor(models, mixed) : undefined
  const language = all.find((l) => l.name === mixed?.language) ?? (mixed ? { name: mixed.language, label: mixed.language } : all[0]!)
  const label = [writer?.current?.label ?? mixed?.model, mixed?.language && language.label].filter(Boolean).join(' · ')
  return (
    <Popover>
      <PopoverTrigger render={<InputGroupButton size={mixed ? 'sm' : 'icon-sm'} variant={mixed ? 'outline' : 'ghost'} className={cn(mixed && 'min-w-0 shrink-2 max-sm:aspect-square max-sm:shrink-0 max-sm:px-0')} aria-label={mixed ? `${t.mixed}: ${label}` : t.mixed} title={t.mixedHint} />}>
        <BlendIcon className={cn(mixed && 'text-primary')} />{mixed && <bdi className="truncate max-sm:hidden">{label}</bdi>}
      </PopoverTrigger>
      <PopoverContent side="top" align="end" aria-label={t.mixed} className="w-88 max-w-[calc(100vw-1rem)] p-4">
        <FieldGroup className="gap-4">
          <SwitchField label={t.mixed} hint={t.mixedHint} checked={!!mixed} onChange={(on) => onChange(on ? last ?? { ...other(models), language: '' } : null)} />
          {mixed && (
            <>
              <Field>
                <FieldLabel>{t.writer}</FieldLabel>
                <span className="flex min-w-0"><ModelPicker models={writer!} choice={mixed} onChoose={(c) => onChange({ ...mixed, ...c })} /></span>
              </Field>
              <Field>
                <FieldLabel htmlFor={id}>{t.writeIn}</FieldLabel>
                <Combobox<Language> autoHighlight items={all} value={language} isItemEqualToValue={(a, b) => a.name === b.name} itemToStringLabel={(l) => l.label} onValueChange={(l) => { if (l) onChange({ ...mixed, language: l.name }) }}>
                  <ComboboxTrigger ref={anchor} id={id} render={<Button variant="outline" size="sm" className="justify-between font-normal" />}><bdi className="truncate">{language.label}</bdi></ComboboxTrigger>
                  <ComboboxContent anchor={anchor}>
                    <ComboboxInput showTrigger={false} aria-label={t.languageSearch} placeholder={t.languageSearch} />
                    <ComboboxEmpty>{t.languageNone}</ComboboxEmpty>
                    <ComboboxList>{(l: Language) => <ComboboxItem key={l.name} value={l}><bdi className="truncate">{l.label}</bdi></ComboboxItem>}</ComboboxList>
                  </ComboboxContent>
                </Combobox>
                <FieldDescription>{t.writeInHint}</FieldDescription>
              </Field>
            </>
          )}
        </FieldGroup>
      </PopoverContent>
    </Popover>
  )
}
