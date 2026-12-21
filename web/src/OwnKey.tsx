import { useId, useState } from 'react'
import { call, type Server } from './api'
import { Button } from './components/ui/button'
import { Field, FieldDescription, FieldLabel } from './components/ui/field'
import { Input } from './components/ui/input'
import { Spinner } from './components/ui/spinner'
import { ErrorText } from './ErrorText'
import { useWork } from './forms'
import { t } from './i18n'

export const KEY_ERRORS = ['own_key_missing', 'own_key_refused']

/** The user's own API key for a server where everyone brings one. Not a form, as it can be inside of one. */
export function OwnKey({ server, error, onSaved }: { server: Server; error?: unknown; onSaved: () => void }) {
  const [key, setKey] = useState('')
  const id = useId()
  const work = useWork()
  const save = (key: string) => work.run(async () => { await call('POST', `servers/${server.id}/key`, { key }); setKey(''); onSaved() })
  return (
    <div className="flex flex-col gap-3">
      <Field>
        <FieldLabel htmlFor={id}>{t.ownKey.replace('{name}', server.name)}</FieldLabel>
        <Input id={id} dir="ltr" type="password" autoComplete="off" value={key} placeholder={server.own_key ? t.keep : ''} onChange={(e) => setKey(e.target.value)} onKeyDown={(e) => { if (e.key === 'Enter') { e.preventDefault(); if (key.trim()) void save(key.trim()) } }} />
        <FieldDescription>{t.ownKeyHint}</FieldDescription>
      </Field>
      <ErrorText error={work.error ?? error} />
      <div className="flex gap-2">
        <Button type="button" size="sm" disabled={work.busy || !key.trim()} onClick={() => void save(key.trim())}>{work.busy && <Spinner data-icon="inline-start" />}{t.save}</Button>
        {server.own_key && <Button type="button" size="sm" variant="outline" disabled={work.busy} onClick={() => void save('')}>{t.removeKey}</Button>}
      </div>
    </div>
  )
}
