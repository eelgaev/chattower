import { CheckIcon, ChevronDownIcon, CopyIcon, PlusIcon, Trash2Icon } from 'lucide-react'
import { useId, useState, type ComponentProps, type FormEvent, type ReactNode } from 'react'
import { AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle } from './components/ui/alert-dialog'
import { Button } from './components/ui/button'
import { Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle } from './components/ui/card'
import { Checkbox } from './components/ui/checkbox'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from './components/ui/collapsible'
import { Dialog, DialogContent, DialogHeader, DialogTitle, DialogTrigger } from './components/ui/dialog'
import { Field, FieldContent, FieldDescription, FieldGroup, FieldLabel, FieldLegend, FieldSet, FieldTitle } from './components/ui/field'
import { Input } from './components/ui/input'
import { InputGroup, InputGroupAddon, InputGroupButton, InputGroupInput } from './components/ui/input-group'
import { RadioGroup, RadioGroupItem } from './components/ui/radio-group'
import { Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from './components/ui/select'
import { Spinner } from './components/ui/spinner'
import { Switch } from './components/ui/switch'
import { Textarea } from './components/ui/textarea'
import { copy } from './copy'
import { ErrorText } from './ErrorText'
import { t } from './i18n'

// The parts that all forms and lists of the settings are made of.

export function TextField({ label, hint, ...input }: { label: string; hint?: ReactNode } & ComponentProps<typeof Input>) {
  const id = useId()
  return (
    <Field data-disabled={input.disabled || undefined}>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Input id={id} aria-describedby={hint ? id + 'hint' : undefined} {...input} />
      {hint && <FieldDescription id={id + 'hint'}>{hint}</FieldDescription>}
    </Field>
  )
}

export function AreaField({ label, hint, ...input }: { label: string; hint?: ReactNode } & ComponentProps<typeof Textarea>) {
  const id = useId()
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Textarea id={id} dir="auto" aria-describedby={hint ? id + 'hint' : undefined} {...input} />
      {hint && <FieldDescription id={id + 'hint'}>{hint}</FieldDescription>}
    </Field>
  )
}

/** A value to copy, like a key or an address. `copied` is what goes to the clipboard, if it isn't the value itself. */
export function CopyField({ label, hint, value, copied: what }: { label: string; hint?: ReactNode; value: string; copied?: string }) {
  const id = useId()
  const [copied, setCopied] = useState(false)
  const press = async () => { setCopied(await copy(what ?? value)); setTimeout(() => setCopied(false), 2000) }
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <InputGroup>
        <InputGroupInput id={id} dir="ltr" readOnly aria-describedby={hint ? id + 'hint' : undefined} value={value} onFocus={(e) => e.target.select()} className="font-mono" />
        <InputGroupAddon align="inline-end"><InputGroupButton onClick={() => void press()}>{copied ? <CheckIcon /> : <CopyIcon />}{copied ? t.copied : t.copy}</InputGroupButton></InputGroupAddon>
      </InputGroup>
      {hint && <FieldDescription id={id + 'hint'}>{hint}</FieldDescription>}
    </Field>
  )
}

export function SwitchField({ label, hint, checked, disabled, onChange }: { label: string; hint?: string; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  const id = useId()
  return (
    <Field orientation="horizontal" data-disabled={disabled || undefined}>
      <FieldContent>
        <FieldLabel htmlFor={id}>{label}</FieldLabel>
        {hint && <FieldDescription id={id + 'hint'}>{hint}</FieldDescription>}
      </FieldContent>
      <Switch id={id} aria-describedby={hint ? id + 'hint' : undefined} checked={checked} disabled={disabled} onCheckedChange={onChange} />
    </Field>
  )
}

/** Checkboxes for some of many things. */
export function Choices<T extends string | number>({ items, chosen, onChange }: { items: { value: T; label: string }[]; chosen: T[]; onChange: (chosen: T[]) => void }) {
  const id = useId()
  return (
    <FieldGroup data-slot="checkbox-group" className="grid sm:grid-cols-2">
      {items.map(({ value, label }) => (
        <Field key={value} orientation="horizontal">
          <Checkbox id={id + value} checked={chosen.includes(value)} onCheckedChange={(on) => onChange(on ? [...chosen, value] : chosen.filter((x) => x !== value))} />
          <FieldLabel htmlFor={id + value}><bdi>{label}</bdi></FieldLabel>
        </Field>
      ))}
    </FieldGroup>
  )
}

/** A menu to pick one value. `null` is a value like any other, for example "automatic". */
export function Pick<T extends string | number | boolean | null>({ value, items, onChange, className, ...trigger }: { value: T; items: { value: T; label: string }[]; onChange: (value: T) => void } & Omit<ComponentProps<typeof SelectTrigger>, 'value' | 'onChange'>) {
  return (
    <Select items={items} value={value} onValueChange={(v) => onChange(v as T)}>
      <SelectTrigger className={className} {...trigger}><SelectValue /></SelectTrigger>
      <SelectContent alignItemWithTrigger={false}>
        <SelectGroup>
          {items.map((i) => <SelectItem key={String(i.value)} value={i.value}><bdi>{i.label}</bdi></SelectItem>)}
        </SelectGroup>
      </SelectContent>
    </Select>
  )
}

export function PickField<T extends string | number | boolean | null>({ label, hint, ...pick }: { label: string; hint?: string } & ComponentProps<typeof Pick<T>>) {
  const id = useId()
  return (
    <Field>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Pick<T> id={id} {...pick} />
      {hint && <FieldDescription>{hint}</FieldDescription>}
    </Field>
  )
}

/** Runs the work of a form, and knows if it still runs, succeeded or failed. */
export function useWork() {
  const [busy, setBusy] = useState(false)
  const [done, setDone] = useState(false)
  const [error, setError] = useState<unknown>()
  const run = async (work: () => Promise<unknown>) => {
    setBusy(true)
    setDone(false)
    setError(undefined)
    try {
      await work()
      setDone(true)
    } catch (e) {
      setError(e)
    }
    setBusy(false)
  }
  const submit = (work: () => Promise<unknown>) => (e: FormEvent) => {
    e.preventDefault()
    // A form inside of a dialog is also a child of the page's form for React.
    e.stopPropagation()
    void run(work)
  }
  return { busy, done, error, run, submit, setError }
}

/** The button that sends a form, what became of it, and other buttons next to it. */
export function Submit({ work: { busy, done, error }, label, busyLabel, saved, disabled, children }: { work: ReturnType<typeof useWork>; label: string; busyLabel?: string; disabled?: boolean; /** Says "Saved." after it worked. */ saved?: boolean; children?: ReactNode }) {
  return (
    <>
      <ErrorText error={error} />
      <div className="flex flex-wrap items-center gap-2">
        <Button type="submit" disabled={busy || disabled}>{busy && <Spinner data-icon="inline-start" />}{busy ? busyLabel ?? label : label}</Button>
        <span role="status" className="flex items-center gap-1.5 text-sm text-muted-foreground empty:hidden">{saved && done && <><CheckIcon className="size-4" />{t.saved}</>}</span>
        {children}
      </div>
    </>
  )
}

/** Asks before something that can't be undone. */
export function Sure({ open, onOpenChange, title, hint = t.noUndo, label = t.remove, onDo }: { open: boolean; onOpenChange: (open: boolean) => void; title: string; hint?: string; label?: string; onDo: () => Promise<unknown> }) {
  const work = useWork()
  const go = () => void work.run(async () => { await onDo(); onOpenChange(false) })
  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle className="wrap-anywhere">{title}</AlertDialogTitle>
          <AlertDialogDescription>{hint}</AlertDialogDescription>
        </AlertDialogHeader>
        <ErrorText error={work.error} />
        <AlertDialogFooter>
          <AlertDialogCancel>{t.cancel}</AlertDialogCancel>
          <AlertDialogAction variant="destructive" disabled={work.busy} onClick={go}>{label}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

export const sureOf = (name: string) => t.sure.replace('{name}', () => name)

export function Delete({ name, hint, onDelete, className }: { name: string; hint?: string; onDelete: () => Promise<unknown>; className?: string }) {
  const [open, setOpen] = useState(false)
  return (
    <>
      <Button type="button" variant="destructive" className={className} onClick={() => setOpen(true)}><Trash2Icon data-icon="inline-start" />{t.remove}</Button>
      <Sure open={open} onOpenChange={setOpen} title={sureOf(name)} hint={hint} onDo={onDelete} />
    </>
  )
}

/** One of a few, as cards. */
export function Cards<T extends string>({ label, items, value, onChange }: { label: string; items: { value: T; label: string }[]; value: T; onChange: (value: T) => void }) {
  const id = useId()
  return (
    <FieldSet>
      <FieldLegend variant="label" id={id}>{label}</FieldLegend>
      <RadioGroup aria-labelledby={id} value={value} onValueChange={(v) => onChange(v as T)} className="grid gap-2 sm:grid-cols-2">
        {items.map((i) => (
          <FieldLabel key={i.value} htmlFor={id + i.value}>
            <Field orientation="horizontal">
              <FieldContent><FieldTitle>{i.label}</FieldTitle></FieldContent>
              <RadioGroupItem id={id + i.value} value={i.value} />
            </Field>
          </FieldLabel>
        ))}
      </RadioGroup>
    </FieldSet>
  )
}

/** A part of the settings. */
export function Section({ title, hint, action, children }: { title: string; hint?: string; action?: ReactNode; children?: ReactNode }) {
  return (
    <Card>
      <CardHeader>
        <CardTitle role="heading" aria-level={2}>{title}</CardTitle>
        {hint && <CardDescription>{hint}</CardDescription>}
        {action && <CardAction>{action}</CardAction>}
      </CardHeader>
      {children && <CardContent>{children}</CardContent>}
    </Card>
  )
}

/** A button that opens a form to add something. `children` gets a function that closes it. */
export function Add({ title, hint, children }: { title: string; hint?: string; children: (close: () => void) => ReactNode }) {
  const [open, setOpen] = useState(false)
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger render={<Button size="sm" />}><PlusIcon data-icon="inline-start" />{title}</DialogTrigger>
      <DialogContent className="max-h-[calc(100svh-2rem)] overflow-y-auto p-6 sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          {hint && <p className="text-muted-foreground">{hint}</p>}
        </DialogHeader>
        {children(() => setOpen(false))}
      </DialogContent>
    </Dialog>
  )
}

export function Rows({ children }: { children: ReactNode }) {
  return <ul className="-my-2 flex flex-col divide-y">{children}</ul>
}

/** An entry of a list that opens to show more. */
export function Row({ title, hint, icon, badges, children }: { title: ReactNode; hint?: ReactNode; icon?: ReactNode; badges?: ReactNode; children: ReactNode }) {
  return (
    <li>
      <Collapsible>
        <CollapsibleTrigger className="group/row -mx-2 flex w-[calc(100%+1rem)] items-center gap-3 rounded-lg px-2 py-3 text-start outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50">
          {icon}
          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="truncate font-medium">{title}</span>
            {hint && <span className="truncate text-muted-foreground">{hint}</span>}
          </span>
          {badges}
          <ChevronDownIcon className="size-4 shrink-0 text-muted-foreground transition-transform group-aria-expanded/row:rotate-180" />
        </CollapsibleTrigger>
        <CollapsibleContent><div className="flex flex-col gap-6 pt-2 pb-6">{children}</div></CollapsibleContent>
      </Collapsible>
    </li>
  )
}
