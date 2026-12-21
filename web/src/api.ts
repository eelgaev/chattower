export type User = { /** Can sign in with a password. */ password: boolean; /** The services they can sign in with. */ connected: number[]; id: number; email: string; admin: boolean; may: string[]; /** Largest file for a project in bytes, or 0 if they can't store any. */ files: number; /** Can have git repositories in projects. */ git: boolean; banners: Banner[]; /** Who can open the links to chats that they make; empty if they may not make any. */ share: '' | 'users' | 'public'; /** An LLM writes titles and follow-up questions. */ titles: boolean; follow_ups: boolean; /** They can speak instead of type. */ speech: boolean; /** Like Asia/Jerusalem; empty until a browser says it. */ zone: string; /** Needs a code from an authenticator app after the password. */ two_factor: boolean; /** Unused backup codes left. */ backup_codes: number }
export type Banner = { kind: 'info' | 'warning'; text: string }
/** Only skills have a description, which tells models when to use them. */
export type Prompt = { id: number; name: string; everyone: boolean; description: string | null }
export type Memory = { id: number; text: string }
/** A key for the API. Only its beginning and end are known: `hint`. `email` is whose it is, for admins. Times are in seconds. */
export type ApiKey = { id: number; name: string; hint: string; created: number; used: number | null; email?: string }
/** `due` is a day like 2026-12-31. */
export type Task = { id: number; title: string; notes: string; due: string | null; done: boolean }
/** `account` is null for a calendar that is only here, which may have no name. */
export type OneCalendar = { id: number; account: number | null; name: string; color: string; writable: boolean; hidden: boolean }
/** `server` is a name, `error` a code or empty. */
export type CalendarAccount = { id: number; server: string; username: string; error: string }
/** One time of an event. Whole days are like 2026-12-31, with `end` as the last one; other times are in seconds. */
export type CalendarEvent = { id: number; calendar: number; at: { key: string; start: string | number; end: string | number; title: string; place: string; repeats: boolean } }
/** `large` counts events of other servers that are too large to be kept. */
export type CalendarMonth = { zone: string; calendars: OneCalendar[]; accounts: CalendarAccount[]; servers: { id: number; name: string }[]; events: CalendarEvent[]; next: string | null; large: number }
/** Times are like 2026-12-31T10:00 here, in the user's time zone. The app can't change a rule that is `other`. */
export type EventDetails = { key: string; title: string; place: string; notes: string; start: string; end: string; repeats: boolean; repeat: 'never' | 'day' | 'week' | 'month' | 'year' | 'other'; interval: number; days: string[]; until: string | number | null; guests: string[] }
export type CalendarServer = { id: number; name: string; url: string }
export type Status = { setup: boolean; sign_up: boolean; /** A password can be reset by email. */ forgot: boolean; /** Services to sign in with. */ sso: Sso[]; user: User | null }
export type SsoKind = 'google' | 'microsoft' | 'oidc' | 'github' | 'discord' | 'facebook' | 'apple' | 'saml'
export type Sso = { id: number; name: string; kind: SsoKind }
/** `used` is 0 if never; times in seconds. */
export type Passkey = { id: number; name: string; created: number; used: number }
/** Everything after `name` is only there for admins. */
export type Server = { id: number; name: string; kind?: string; base_url?: string; has_key?: boolean; default_model?: string | null; /** Where everyone brings their own key: whether this user has. */ own_key?: boolean; /** Where the program is on the server. */ program?: string }
export type Fixed = { context: number | null; vision: boolean | null; audio: boolean | null; video: boolean | null; tools: boolean | null }
export type Model = { name: string; context: number | null; vision: boolean | null; audio: boolean | null; video: boolean | null; tools: boolean | null; thinking: boolean | null; /** Takes a wish for how much to think. */ effort: boolean; fixed: Fixed | null }
export type Project = {
  id: number; name: string
  /** Whose it is, if it is someone else's. */ owner: string | null
  /** What new chats begin with. */ server_id: number | null; model: string | null
  /** The only knowledge bases that its chats look into; `null` means all. */ bases: number[] | null
}
/** A person or group that works in a project. `changes` means they may also change it. */
export type Member = { id: number; name: string; changes: boolean }
/** A PDF counts without the text that was read from it. */
export type ProjectFile = { id: string; name: string; mime: string; size: number }
/** Documents that models can search. `groups` may use them. */
export type Base = { id: number; name: string; description: string; groups: number[]; count: number }
/** The group that everyone is in. */
export const EVERYONE = 1
/** `at` is a full name like refs/heads/main, or empty until it was loaded for the first time. `loading` is how many bytes have arrived so far. `error` begins with a code. */
export type Repo = { id: string; name: string; url: string; at: string; head: string; dated: number; synced: number; size: number; error: string; has_secret: boolean; loading?: number }
export type WholeProject = { id: number; name: string; instructions: string; files: ProjectFile[]; /** The memory of the project. */ notes: Memory[]; /** The user is its owner. */ mine: boolean; /** The user may change it. */ changes: boolean; /** Others work in it too. */ shared: boolean }
/** In bytes on the server, so other scripts than Latin may get an error earlier. */
export const MAX_INSTRUCTIONS = 8000
export const MAX_MEMORY = 600
export type Chat = { id: number; title: string; project_id: number | null; server_id: number | null; model: string | null; tools_off: string; effort: Effort; temporary: boolean; /** It has its final title. */ titled: boolean; /** In mixed mode, who writes the final text. */ writer_server: number | null; writer_model: string | null; language: string }
/** How much a model thinks; empty leaves it to the model. */
export type Effort = '' | 'off' | 'low' | 'medium' | 'high' | 'max'
/** A link to a chat. `newer` is whether the chat has messages that it doesn't show. */
export type Share = { id: string; public: boolean; newer: boolean; comments: number }
/** What somebody who opens a link gets to know about the chat. */
export type Shared = { title: string; by: string | null; mine: boolean }
export type Comment = { id: number; message: number; by: string; text: string; /** In seconds. */ at: number; can_delete: boolean }
export type Hit = { chat_id: number; title: string; text: string }
export type Block = { kind: string; meta: Record<string, unknown>; body: string }
/** A message that was just written may not know its id yet. */
export type Message = { id?: number; /** A summary that models get in place of the messages before it. */ role: 'user' | 'assistant' | 'summary'; server_id: number | null; model: string | null; /** Tokens, and the milliseconds it took to write them. */ speed?: [number, number]; /** How many tokens of the model's context the chat filled after this reply. */ context?: number | null; blocks: Block[]; /** The second model, while it writes. */ writer?: Record<string, unknown> }
export type Choice = { server_id: number | null; model: string | null }
/** Who writes the final text, and in which language. Empty is that of the message. */
export type Mixed = Choice & { language: string }
export type Account = { id: number; email: string; admin: boolean; disabled: boolean; two_factor: boolean; token_limit: number | null; used: number; groups: number[] }
/** Something to switch on and off in a chat: a part of the app, or a tool server with its name. */
export type Usable = { what: string; name?: string }
export type ToolServer = { id: number; name: string; url: string; has_key: boolean; error: string | null; ask: Ask }
/** When users are asked before a tool runs. */
export type Ask = 'never' | 'changes' | 'always'
/** An admin's rule for one tool: ask users every time, or never. `null` does what the server or the app does by itself. */
export type Rule = 'ask' | 'allow' | null
/** A tool with the admin's rule for it, and whether it asks without one. */
export type RuledTool = { name: string; description?: string; rule: Rule; asks: boolean }
/** A tool that the user allows to run without asking them. `server` is missing for tools of the app itself. */
export type AllowedTool = { id: number; server: string | null; name: string }
/** A web page, or a file of the project with the beginning of what was read. */
export type Source = { n: number; title: string; url: string; text?: string; /** A file in a git repository. Its title begins with the name of the repository. */ code?: boolean }
export type Group = { id: number; name: string; grants: string[] }

/** How many entries the server sends at once. */
export const PAGE = 100

/** Servers explain their errors as "401: {"error": {"message": "..."}}". Only the message is for people. */
function plain(detail: string): string {
  const [, status, json] = /^(\d+: )?\s*(\{[\s\S]*\})\s*$/.exec(detail) ?? []
  if (!json) return detail
  try {
    const e = JSON.parse(json)
    const said = e.error?.message ?? e.message ?? e.error ?? e.detail
    return typeof said === 'string' && said ? (status ?? '') + said : detail
  } catch { return detail }
}

export class ApiError extends Error {
  code: string
  detail?: string
  /** Seconds until it is worth trying again, if the server said. */
  wait?: number
  constructor(code: string, detail?: string, wait?: number) {
    super(code)
    this.code = code
    this.detail = detail && plain(detail)
    this.wait = wait
  }
}

const open = (method: string, path: string, body?: unknown, signal?: AbortSignal) =>
  sent(method, path, body === undefined ? { signal } : { signal, headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) })

/** Sends something to the server. Its errors are thrown. */
export async function sent(method: string, path: string, { signal, ...init }: RequestInit): Promise<Response> {
  let r: Response
  try {
    r = await fetch('/api/' + path, { method, signal, ...init })
  } catch (e) {
    if (signal?.aborted) throw e
    throw new ApiError('offline')
  }
  if (!r.ok) {
    const e = await r.json().catch(() => ({}))
    const wait = Number(r.headers.get('retry-after')) || undefined
    throw new ApiError(e.error ?? 'internal', e.detail ?? undefined, wait)
  }
  return r
}

export async function call<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  return (await open(method, path, body, signal)).json()
}

export type ReplyEvent = {
  waiting?: boolean; loading?: boolean; model?: string; server_id?: number; shortened?: boolean; tools_cut?: boolean; no_tools?: boolean; no_files?: boolean; no_effort?: boolean; unread?: boolean; gone?: boolean
  /** The model needs these files of the chat: id, and whether only the text. */
  need?: { name: string; files: [number, boolean][] }
  /** The call that just began to run is for the folder that is open here. The answer may have so many bytes. */
  do?: { name: string; call: string; room: number }
  call?: Record<string, unknown>; args?: string; result?: Record<string, unknown>; output?: string; ended?: Record<string, unknown>
  /** A call waits for the user, or has the answer now. */
  ask?: Record<string, unknown>; asked?: Record<string, unknown>
  /** The next part of a picture or video, or `null` if it starts again from the beginning. */
  piece?: string | null
  progress?: { ahead?: number; part?: number }
  /** A browser that comes back gets what is written so far: the messages after `question`. */
  question?: number; messages?: Message[]; running?: boolean; stopped?: boolean
  /** A message that the user sent while the reply ran. `late` ones wait for the next reply. */
  steered?: { id: number; text: string; files: Record<string, unknown>[]; late?: boolean }
  speed?: [number, number]; /** How full the model's context is now. */ context?: number; /** The words of the first of two models, and who comes after it. */ draft?: string; writer?: Record<string, unknown>; text?: string; think?: string; cut?: boolean; id?: number; done?: boolean; error?: string; detail?: string
  /** The next words of a summary of the chat, and at the end how many tokens it takes. */
  summary?: string; tokens?: number
}

/** The user's answer to one question of a model: the numbers of the chosen answers, and their own words. */
export type Said = { chosen: number[]; text: string }
/** The user's answer about a tool call that waits. `always` allows the tool from now on; `answers` answer the questions of a model. */
export type Answer = { call: string; allow: boolean | 'always'; answers?: Said[] }
/** Most questions a model asks at once, and most of the user's own words for each. */
export const QUESTIONS = { most: 4, text: 2000 }

/** Streams a reply, or the rest of one that waited for an answer. `has` are the files of the chat that are still in this page, and `folder` is the name of the folder that is open next to it. */
export async function streamReply(chat: number, has: number[], signal: AbortSignal, on: (e: ReplyEvent) => void, answer?: Answer, folder?: string) {
  const allow = answer?.allow === 'always' ? 'always' : answer?.allow ? 'yes' : 'no'
  const path = `chats/${chat}/reply` + (answer ? `?call=${answer.call}&allow=${allow}` : '')
  await stream(path, { has, folder, answers: answer?.answers }, signal, on)
}

/** Follows the reply that runs in a chat, from where it is. It ends at once if none runs. */
export async function followReply(chat: number, has: number[], signal: AbortSignal, on: (e: ReplyEvent) => void, folder?: string) {
  await stream(`chats/${chat}/live`, { has, folder }, signal, on)
}

/** Follows something that takes a while until it is done. If even the waiting line is full, it keeps asking until there is room. */
export async function stream(path: string, body: unknown, signal: AbortSignal, on: (e: ReplyEvent) => void) {
  let r = await open('POST', path, body, signal)
  while (r.status === 202) {
    on({ waiting: true })
    await new Promise((ok) => setTimeout(ok, 1000 + Math.random() * 1000))
    r = await open('POST', path, body, signal)
  }
  const reader = r.body!.pipeThrough(new TextDecoderStream()).getReader()
  let buffer = ''
  for (;;) {
    const { value, done } = await reader.read().catch((e) => { if (signal.aborted) throw e; throw new ApiError('offline') })
    if (done) throw new ApiError('offline')
    buffer += value
    const lines = buffer.split('\n')
    buffer = lines.pop()!
    for (const line of lines) {
      if (!line.startsWith('data: ')) continue
      const e: ReplyEvent = JSON.parse(line.slice(6))
      if (e.error) throw new ApiError(e.error, e.detail)
      on(e)
      if (e.done) return
    }
  }
}
