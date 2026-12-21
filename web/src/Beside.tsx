import { CheckIcon, XIcon } from 'lucide-react'
import { useEffect, useImperativeHandle, useState, type Ref, type RefObject } from 'react'
import { call, type Chat, type Choice, type Server } from './api'
import { Button } from './components/ui/button'
import { Empty, EmptyDescription } from './components/ui/empty'
import type { Meta } from './files'
import { t } from './i18n'
import { IconButton } from './IconButton'
import { ModelPicker, useModels, type Models } from './ModelPicker'
import { ThreadView } from './Thread'
import { useThread } from './useThread'

/** Who writes a column, and what can be done with it. Without a function, not now. */
export function ColumnHead({ models, choice, onChoose, onKeep, onClose, closes }: { models: Models; choice: Choice; onChoose: (c: Choice) => void; onKeep?: () => void; onClose?: () => void; closes?: boolean }) {
  return (
    <div className="flex items-center gap-1.5 border-b px-3 py-2">
      <span className="me-auto flex min-w-0"><ModelPicker below models={models} choice={choice} onChoose={onChoose} /></span>
      <Button size="sm" variant="ghost" className="shrink-0" disabled={!onKeep} title={t.keepHint} onClick={onKeep}><CheckIcon data-icon="inline-start" />{t.keepThis}</Button>
      {closes && <IconButton label={t.closeBeside} disabled={!onClose} onClick={onClose}><XIcon /></IconButton>}
    </div>
  )
}

/** What the chat view does with a column. */
export type Column = {
  /** The user wrote a message to all. `old` is the one it takes the place of: its id in the first chat, and how many questions were before it. */
  say: (main: number, text: string, files: Meta[], old?: { id?: number; nth: number }) => void
  stop: () => void
}

type Props = {
  ref: Ref<Column>
  id: number | null
  /** The chat that this one is beside. */
  main: RefObject<number | null>
  /** There is something to answer. */
  started: boolean
  /** A message is being saved right now. */
  posting: RefObject<boolean>
  servers: Server[]
  choice: Choice
  onChoose: (c: Choice) => void
  onOpened: (id: number) => void
  onState: (s: { busy: boolean; complete: boolean }) => void
  onChanged: () => void
  onKeep?: () => void
  onClose?: () => void
}

/** Another model that answers the same questions. */
export function Beside({ ref, id, main, started, posting, servers, choice, onChoose, onOpened, onState, onChanged, onKeep, onClose }: Props) {
  const models = useModels(servers, choice)
  const thread = useThread(id, choice, onChanged)
  const [switched, setSwitched] = useState<number>()
  const [sent, setSent] = useState<number>()
  const { messages, phase, complete } = thread
  const busy = phase !== 'idle'
  useEffect(() => { onState({ busy, complete }) }, [busy, complete]) // eslint-disable-line react-hooks/exhaustive-deps -- only when it changes

  /** Opens the chat of this column, which begins with the newest question, and answers it. */
  const open = async (beside: number, c: Choice) => {
    thread.setPhase('working')
    try {
      const made = await call<Chat>('POST', `chats/${beside}/beside`, c)
      thread.id.current = made.id
      onOpened(made.id)
      await thread.load()
    } catch (e) {
      return thread.fail(e)
    }
    await thread.answer()
  }
  const choose = async (c: Choice) => {
    onChoose(c)
    if (thread.id.current === null) {
      // A message that is being saved comes here in a moment.
      if (started && main.current !== null && !busy && !posting.current) await open(main.current, c)
      return
    }
    setSwitched(messages.length)
    try { await call('POST', `chats/${thread.id.current}/model`, c) } catch (e) { onChoose(choice); thread.setError(e) }
  }
  const say = async (beside: number, text: string, files: Meta[], old?: { id?: number; nth: number }) => {
    if (thread.id.current === null) return choice.server_id === null ? undefined : open(beside, choice)
    const questions = messages.flatMap((m, i) => (m.role === 'user' ? [i] : []))
    const at = old && questions[old.nth]
    // What both chats begin with is already gone.
    const made = await thread.post(text, files, at, at !== undefined && messages[at]!.id === old!.id)
    if (made === undefined) return
    setSent(made)
    await thread.answer()
  }
  useImperativeHandle(ref, () => ({ say: (...a) => void say(...a), stop: thread.stop }))

  return (
    <div className="flex min-h-0 min-w-0 snap-start flex-col border-s">
      <ColumnHead closes models={models} choice={choice} onChoose={(c) => void choose(c)} onKeep={onKeep} onClose={onClose} />
      {choice.server_id === null
        ? <Empty><EmptyDescription>{t.pickBeside}</EmptyDescription></Empty>
        : <ThreadView thread={thread} servers={servers} choice={choice} info={models.current?.info} switched={switched} sent={sent} beside />}
    </div>
  )
}
