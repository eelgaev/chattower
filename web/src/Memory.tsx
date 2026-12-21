import { useCallback, useEffect, useState } from 'react'
import { call, MAX_MEMORY, type Memory } from './api'
import { Button } from './components/ui/button'
import { FieldGroup } from './components/ui/field'
import { Skeleton } from './components/ui/skeleton'
import { ErrorText } from './ErrorText'
import { Add, AreaField, Delete, Row, Rows, Section, Submit, Sure, SwitchField, useWork } from './forms'
import { t } from './i18n'

/** What models remember about this user in all chats. */
export function Memories() {
  const [on, setOn] = useState(false)
  const [list, setList] = useState<Memory[]>()
  const [error, setError] = useState<unknown>()
  const [all, setAll] = useState(false)
  const load = useCallback(() => call<{ on: boolean; list: Memory[] }>('GET', 'memories').then((m) => { setOn(m.on); setList(m.list) }, setError), [])
  useEffect(() => void load(), [load])
  const flip = (next: boolean) => {
    setOn(next)
    setError(undefined)
    call('POST', 'memories/switch', { on: next }).catch((e) => { setOn(!next); setError(e) })
  }
  if (!list) return error ? <ErrorText error={error} /> : <Skeleton className="h-48" />
  return (
    <>
      <Section title={t.memory}>
        <SwitchField label={t.useMemory} hint={t.useMemoryHint} checked={on} onChange={flip} />
        <ErrorText error={error} />
      </Section>
      <Section title={t.memories} hint={t.memoriesHint} action={<Add title={t.addMemory}>{(close) => <MemoryForm path="memories" onDone={() => { close(); void load() }} />}</Add>}>
        {!list.length ? <p className="text-sm text-muted-foreground">{t.noMemories}</p> : (
          <>
            <Rows>
              {list.map((m) => <Row key={m.id} title={<bdi>{m.text}</bdi>}><MemoryForm key={m.text} memory={m} path="memories" onDone={() => void load()} /></Row>)}
            </Rows>
            <Button variant="outline" size="sm" className="mt-6" onClick={() => setAll(true)}>{t.forgetAll}</Button>
          </>
        )}
      </Section>
      <Sure open={all} onOpenChange={setAll} title={t.forgetAllSure} label={t.forgetAll} onDo={async () => { await call('DELETE', 'memories'); await load() }} />
    </>
  )
}

/** `path` says whose memory it is. */
export function MemoryForm({ memory, path, hint = t.memoryTextHint, onDone }: { memory?: Memory; path: string; hint?: string; onDone: () => void }) {
  const [text, setText] = useState(memory?.text ?? '')
  const work = useWork()
  const save = work.submit(async () => {
    await call('POST', memory ? `${path}/${memory.id}` : path, { text })
    onDone()
  })
  return (
    <form onSubmit={save}>
      <FieldGroup>
        <AreaField label={t.memoryText} hint={memory ? undefined : hint} required maxLength={MAX_MEMORY} autoFocus={!memory} value={text} onChange={(e) => setText(e.target.value)} />
        <Submit work={work} label={memory ? t.save : t.addMemory}>
          {memory && <Delete name={memory.text} className="ms-auto" onDelete={async () => { await call('DELETE', `${path}/${memory.id}`); onDone() }} />}
        </Submit>
      </FieldGroup>
    </form>
  )
}
