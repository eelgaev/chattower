import { useState } from 'react'
import { call } from './api'
import { Button } from './components/ui/button'
import { FieldGroup } from './components/ui/field'
import { Spinner } from './components/ui/spinner'
import { ErrorText } from './ErrorText'
import { PickField, Section, Submit, TextField, useWork } from './forms'
import { t } from './i18n'

type Security = 'starttls' | 'tls' | 'plain'
const ports: Record<Security, string> = { starttls: '587', tls: '465', plain: '25' }

/** The mail server that sends links to confirm addresses and reset passwords. */
export function Mail({ values, email }: { values: Record<string, string>; /** Of the admin, who gets the test. */ email: string }) {
  const [host, setHost] = useState(values.mail_host ?? '')
  const [security, setSecurity] = useState<Security>((values.mail_security as Security) || 'starttls')
  const [port, setPort] = useState(values.mail_port || ports[security])
  const [user, setUser] = useState(values.mail_user ?? '')
  const [password, setPassword] = useState('')
  const [from, setFrom] = useState(values.mail_from ?? '')
  const [site, setSite] = useState(values.mail_site || location.origin)
  // The server forgets the password when the host changes.
  const [savedHost, setSavedHost] = useState(values.mail_host ?? '')
  const [stored, setStored] = useState(Boolean(values.has_mail_password))
  const kept = stored && host.trim() === savedHost
  const work = useWork()
  const test = useWork()
  const [sent, setSent] = useState(false)
  const save = work.submit(async () => {
    setSent(false)
    test.setError(undefined)
    await call('POST', 'settings', { mail_host: host.trim(), mail_port: port.trim(), mail_security: security, mail_user: user.trim(), mail_from: from.trim(), mail_site: site.trim().replace(/\/+$/, ''), ...(password && { mail_password: password }) })
    setStored(!!password || kept)
    setSavedHost(host.trim())
    setPassword('')
  })
  const send = () => void test.run(async () => { setSent(false); await call('POST', 'mail-test', {}); setSent(true) })
  // A port that belongs to the other kind of security follows it.
  const secure = (s: Security) => { setSecurity(s); if (!port || Object.values(ports).includes(port.trim())) setPort(ports[s]) }
  return (
    <Section title={t.mail} hint={t.mailHint}>
      <form onSubmit={save}>
        <FieldGroup>
          <TextField label={t.mailHost} hint={t.mailHostHint} dir="ltr" autoComplete="off" value={host} placeholder="smtp.example.com" onChange={(e) => setHost(e.target.value)} />
          <PickField<Security> label={t.mailSecurity} value={security} onChange={secure} items={[{ value: 'starttls', label: t.mailStarttls }, { value: 'tls', label: t.mailTls }, { value: 'plain', label: t.mailPlain }]} />
          <TextField label={t.mailPort} type="number" min={1} max={65535} dir="ltr" required value={port} onChange={(e) => setPort(e.target.value)} />
          <TextField label={t.mailUser} dir="ltr" autoComplete="off" value={user} onChange={(e) => setUser(e.target.value)} />
          <TextField label={t.password} type="password" dir="ltr" autoComplete="new-password" value={password} placeholder={kept ? t.keep : ''} hint={stored && !kept ? t.mailPasswordAgain : undefined} onChange={(e) => setPassword(e.target.value)} />
          <TextField label={t.mailFrom} hint={t.mailFromHint} dir="ltr" autoComplete="off" required={!!host.trim()} value={from} placeholder="ChatTower <chat@example.com>" onChange={(e) => setFrom(e.target.value)} />
          <TextField label={t.mailSite} hint={t.mailSiteHint} type="url" dir="ltr" autoComplete="off" required={!!host.trim()} value={site} placeholder="https://chat.example.com" onChange={(e) => setSite(e.target.value)} />
          <Submit work={work} label={t.save} saved>
            <Button type="button" variant="outline" disabled={test.busy || work.busy || !savedHost} onClick={send}>{test.busy && <Spinner data-icon="inline-start" />}{t.mailTest}</Button>
            {sent && <span role="status" className="text-sm text-muted-foreground">{t.mailSent.replace('{email}', () => email)}</span>}
          </Submit>
          <ErrorText error={test.error} />
        </FieldGroup>
      </form>
    </Section>
  )
}
