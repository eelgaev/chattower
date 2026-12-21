import { call, type Chat, type Message, type Source } from './api'
import { t } from './i18n'
import { toPlain } from './rich'
import { sourcesOf } from './Thread'
import { settled } from './useThread'

export type Format = 'md' | 'json' | 'txt' | 'png'

/** Saves a chat as a file on the user's device. */
export async function exportChat(chat: Chat, format: Format) {
  const messages = await call<Message[]>('GET', `chats/${chat.id}/messages`)
  const title = chat.title || t.untitled
  const { picture, save } = await import('./picture')
  const shown = messages.filter((m) => m.role !== 'summary')
  if (format === 'png') return save(await picture(shown, sourcesOf(shown), title), title, 'png')
  const text = format === 'json'
    ? JSON.stringify({ title, messages: messages.map(({ role, model, blocks }) => ({ role, model: model ?? undefined, blocks })) }, null, 2)
    : format === 'txt' ? `${title}\n\n` + messages.filter((m) => m.role !== 'summary').map(plain).join('\n\n\n') + '\n'
    : `# ${title}\n\n` + messages.filter((m) => m.role !== 'summary').map(markdown).join('\n\n') + '\n'
  save(new Blob([text], { type: format === 'json' ? 'application/json' : format === 'txt' ? 'text/plain' : 'text/markdown' }), title, format)
}

/** What each part of a message says, with the names of files and the web pages it cites. */
function parts(m: Message, file: (name: string) => string, text: (s: string) => string, source: (s: Source) => string): string[] {
  const texts = settled(m.blocks).filter((b) => b.kind === 'text' || b.kind === 'file').map((b) => (b.kind === 'file' ? file(b.body) : text(b.body.trim()))).filter(Boolean)
  const made = m.blocks.flatMap((b) => (b.kind === 'result' && b.meta.made ? [file((b.meta.made as { name: string }).name)] : []))
  const sources = m.blocks.flatMap((b) => (b.kind === 'result' && (b.meta.sources as Source[])) || []).map(source)
  return [...texts, ...made, ...(sources.length ? [sources.join('\n')] : [])]
}

const who = (m: Message) => (m.role === 'user' ? t.you : m.model ?? t.model)

function markdown(m: Message): string {
  return [`## ${who(m)}`, ...parts(m, (name) => `*${name}*`, (s) => s, (s) => { const title = s.title.replace(/[[\]]/g, ''); return s.url.startsWith('/') ? `${s.n}. ${title}` : `${s.n}. [${title}](${s.url})` })].join('\n\n')
}

function plain(m: Message): string {
  // People write plain text; models write Markdown.
  return [`${who(m)}:`, ...parts(m, (name) => `[${name}]`, (s) => (m.role === 'user' ? s : toPlain(s)), (s) => (s.url.startsWith('/') ? `${s.n}. ${s.title}` : `${s.n}. ${s.title} (${s.url})`))].join('\n\n')
}
