import { BookOpenIcon, BotIcon, BrainIcon, CalendarIcon, ChevronRightIcon, CircleAlertIcon, CircleCheckIcon, CircleDotIcon, CircleIcon, EraserIcon, FileCodeIcon, FilePenIcon, FileSearchIcon, FileTextIcon, FileXIcon, FolderIcon, GitBranchIcon, GitCompareIcon, GlobeIcon, ImageIcon, ImagesIcon, LayersIcon, ListTodoIcon, MessageCircleQuestionIcon, NotebookPenIcon, PackageSearchIcon, PencilLineIcon, RouteIcon, SquareTerminalIcon, VideoIcon, WrenchIcon } from 'lucide-react'
import { useState, type ReactNode } from 'react'
import { QUESTIONS, type Answer, type Block, type Said, type Source } from './api'
import { Citation } from './Citations'
import { Button } from './components/ui/button'
import { Checkbox } from './components/ui/checkbox'
import { CodeBlock, CodeBlockActions, CodeBlockContent, CodeBlockCopyButton, CodeBlockHeader, CodeBlockTitle } from './components/ui/code-block'
import { Input } from './components/ui/input'
import { Item, ItemActions, ItemContent, ItemDescription, ItemFooter, ItemMedia, ItemTitle } from './components/ui/item'
import { RadioGroup, RadioGroupItem } from './components/ui/radio-group'
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle, SheetTrigger } from './components/ui/sheet'
import { Spinner } from './components/ui/spinner'
import { Trace, TraceCollapsible, TraceCollapsibleContent, TraceCollapsibleTrigger, TraceDescription, TraceIcon, TraceLine, TraceTitle } from './components/ui/trace'
import { readHere } from './files'
import { lang, t } from './i18n'
import { Markdown } from './Markdown'
import { parseStack } from './stack'

// What a model did before or between its words: thinking, web searches, tools and plans.

type Step = { key: number; think: Block } | { key: number; draft: Block } | { key: number; call: Block; result?: Block; /** The user never answered if it may run. */ skipped: boolean }
type Plan = { title: string; description?: string; steps: { title: string; status: string }[] }

/** Puts a text into a sentence that has a place for it, keeping its own direction. */
export function Fill({ text, children }: { text: string; children: ReactNode }) {
  const [before, after] = text.split('{q}')
  return after === undefined ? before : <>{before}<bdi>{children}</bdi>{after}</>
}

/** Results come in the order of their calls. Some servers use the same id again, so the order counts too. */
export function resultOf(blocks: Block[], at: number): Block | undefined {
  const same = (b: Block) => b.meta.id === blocks[at]!.meta.id
  const before = blocks.slice(0, at).filter((b) => b.kind === 'call' && same(b)).length
  return blocks.filter((b) => b.kind === 'result' && same(b))[before]
}

function readPlan(b: Block): Plan | undefined {
  try {
    const p = JSON.parse(b.body)
    return typeof p.title === 'string' && p.steps.length && p.steps.every((s: Plan['steps'][number]) => typeof s.title === 'string') ? p : undefined
  } catch { return undefined } // still arriving, or broken
}

/** The blocks `from` up to `to` of a message, which are all no text. `live` while the model is still at it. */
export function Steps({ blocks, from, to, live, writing, onAllow }: { blocks: Block[]; from: number; to: number; live: boolean; /** The message isn't finished. */ writing: boolean; /** Answers the question about the call that waits, if it can still be answered. */ onAllow?: (answer: Answer) => void }) {
  const [open, setOpen] = useState<boolean>()
  const plans = blocks.map((b, i) => ({ i, plan: b.kind === 'call' && b.meta.name === 'plan' })).filter((x) => x.plan).map((x) => x.i)
  // Nothing after a call that waits for the user has run.
  const asked = blocks.findIndex((b) => b.kind === 'call' && b.meta.ask)
  const waiting = !writing && onAllow && asked >= from && asked < to ? blocks[asked]! : undefined
  const steps: Step[] = []
  for (let i = from; i < to; i++) {
    const b = blocks[i]!
    if (b.kind === 'think' && b.body.trim()) steps.push({ key: i, think: b })
    if (b.kind === 'draft' && b.body.trim()) steps.push({ key: i, draft: b })
    if (b.kind !== 'call' || plans.includes(i)) continue
    const result = resultOf(blocks, i)
    const skipped = !writing && !result && asked >= 0 && i >= asked
    if (!(waiting && skipped)) steps.push({ key: i, call: b, result, skipped })
  }
  // A plan stays where it was made first, and always shows its newest state.
  const first = plans[0]
  const plan = first !== undefined && first >= from && first < to ? plans.map((i) => readPlan(blocks[i]!)).findLast((p) => p) ?? null : undefined
  const list = steps.map((s) => <StepLine key={s.key} step={s} live={live && !('call' in s) ? s.key === to - 1 : live} />)
  const failed = steps.filter((s) => 'call' in s && !s.skipped && failedOf(s.result, live)).length
  const answer = (allow: Answer['allow'], answers?: Said[]) => onAllow!({ call: String(waiting!.meta.ask), allow, answers })
  const question = waiting && (waiting.meta.name === 'ask_user' ? <Questions call={waiting} onAnswer={answer} /> : <Question call={waiting} onAnswer={answer} />)
  if (!list.length && plan === undefined) return question
  const trace = (
    <Trace>
      {plan && <PlanLine plan={plan} writing={writing} asking={!writing && asked >= 0 && !!onAllow} />}
      {plan === null && writing && <TraceLine status="running"><TraceIcon><RouteIcon /></TraceIcon><TraceTitle>{t.planning}</TraceTitle></TraceLine>}
      {list.length < 2 ? list : (
        <TraceCollapsible open={open ?? live} onOpenChange={setOpen}>
          <TraceCollapsibleTrigger>
            <TraceLine status={live ? 'running' : failed ? 'error' : undefined}>
              <TraceIcon>{live ? <Spinner /> : failed ? <CircleAlertIcon /> : <CircleCheckIcon />}</TraceIcon>
              <TraceTitle>{live ? t.stepsNow : t.steps(list.length, failed)}</TraceTitle>
            </TraceLine>
          </TraceCollapsibleTrigger>
          <TraceCollapsibleContent keepMounted><Trace>{list}</Trace></TraceCollapsibleContent>
        </TraceCollapsible>
      )}
    </Trace>
  )
  return <>{trace}{question}</>
}

/** Asks the user about a tool. This is no step of the model, so it stands by itself. */
function Question({ call: c, onAnswer }: { call: Block; onAnswer: (allow: Answer['allow']) => void }) {
  const { input, query } = argsOf(c)
  const name = String(c.meta.name)
  // What was read in this chat may have told the model to do this.
  const always = !!c.meta.keep && <Button size="sm" variant="outline" title={t.alwaysAllowHint} onClick={() => onAnswer('always')}>{t.alwaysAllow}</Button>
  const memory = { remember: t.rememberThis, forget: t.forgetThis, remember_for_project: t.rememberForProject, forget_for_project: t.forgetForProject, switch_branch: t.switchForAll }[name]
  if (memory) return (
    <Item variant="outline" size="sm">
      <ItemMedia variant="icon">{own()[name]![0]}</ItemMedia>
      <ItemContent>
        <ItemTitle>{memory}</ItemTitle>
        <p dir="auto" className="text-sm wrap-anywhere">{String(c.meta.about ?? query)}</p>
        <ItemDescription className="line-clamp-none">{t.memoryCheck}</ItemDescription>
      </ItemContent>
      <ItemActions className="flex-wrap">
        <Button size="sm" variant="outline" onClick={() => onAnswer(false)}>{t.deny}</Button>
        {always}
        <Button size="sm" onClick={() => onAnswer(true)}>{t.allow}</Button>
      </ItemActions>
    </Item>
  )
  const mine = { save_task: t.saveThisTask, save_event: t.saveThisEvent, delete_event: t.deleteThisEvent }[name]
  const icon = own()[name]?.[0]
  return (
    <Item variant="outline" size="sm">
      <ItemMedia variant="icon">{icon ?? <WrenchIcon />}</ItemMedia>
      <ItemContent>
        <ItemTitle>{mine ?? <span><Fill text={t.allowTool}>{name}</Fill></span>}</ItemTitle>
        {mine && !!c.meta.about && <p dir="auto" className="text-sm wrap-anywhere">{String(c.meta.about)}</p>}
        <ItemDescription>{input ? t.allowHint : t.allowHintEmpty}</ItemDescription>
      </ItemContent>
      <ItemActions className="flex-wrap">
        <Button size="sm" variant="outline" onClick={() => onAnswer(false)}>{t.deny}</Button>
        {always}
        <Button size="sm" onClick={() => onAnswer(true)}>{t.allow}</Button>
      </ItemActions>
      {input && <ItemFooter><Output title={t.toolInput} text={input} /></ItemFooter>}
    </Item>
  )
}

type Asked = { question: string; header?: string; options: { label: string; description?: string }[]; multiple?: boolean }

/** The questions of a model, if they keep to the rules the server checks too. */
function questionsOf(c: Block): Asked[] | undefined {
  try {
    const q = JSON.parse(c.body).questions as Asked[]
    return Array.isArray(q) && q.length && q.length <= QUESTIONS.most && q.every((x) => typeof x.question === 'string' && Array.isArray(x.options) && x.options.length >= 2 && x.options.length <= QUESTIONS.most && x.options.every((o) => typeof o?.label === 'string')) ? q : undefined
  } catch { return undefined }
}

/** Questions that a model asks the user, each with answers to choose from and room for their own. */
function Questions({ call: c, onAnswer }: { call: Block; onAnswer: (allow: Answer['allow'], answers?: Said[]) => void }) {
  const questions = questionsOf(c) ?? []
  const [said, setSaid] = useState<Said[]>(() => questions.map(() => ({ chosen: [], text: '' })))
  const set = (i: number, s: Partial<Said>) => setSaid(said.map((x, j) => (i === j ? { ...x, ...s } : x)))
  const flip = (i: number, n: number, on: boolean) => set(i, { chosen: on ? [...said[i]!.chosen, n].sort() : said[i]!.chosen.filter((x) => x !== n) })
  const done = said.length > 0 && said.every((s) => s.chosen.length || s.text.trim())
  return (
    <Item variant="outline" size="sm" className="flex-col items-stretch">
      <div className="flex items-start gap-3">
        <ItemMedia variant="icon"><MessageCircleQuestionIcon /></ItemMedia>
        <ItemContent>
          <ItemTitle>{t.questionsTitle}</ItemTitle>
          <ItemDescription>{t.questionsHint}</ItemDescription>
        </ItemContent>
      </div>
      <form className="flex flex-col gap-5" onSubmit={(e) => { e.preventDefault(); onAnswer(true, said) }}>
        {questions.map((q, i) => (
          <fieldset key={i} className="flex flex-col gap-2">
            <legend className="flex flex-col gap-1 text-sm font-medium">
              {q.header && <span dir="auto" className="text-xs text-muted-foreground">{q.header}</span>}
              <span dir="auto" className="wrap-anywhere">{q.question}</span>
            </legend>
            {q.multiple && <span className="text-xs text-muted-foreground">{t.questionsMany}</span>}
            {q.multiple ? (
              q.options.map((o, n) => (
                <label key={n} className="flex cursor-pointer items-start gap-2 text-sm">
                  <Checkbox className="mt-0.5" checked={said[i]?.chosen.includes(n)} onCheckedChange={(on) => flip(i, n, !!on)} />
                  <Choice label={o.label} description={o.description} />
                </label>
              ))
            ) : (
              <RadioGroup value={said[i]?.chosen[0] ?? null} onValueChange={(n) => set(i, { chosen: [n as number] })} className="gap-2">
                {q.options.map((o, n) => (
                  <label key={n} className="flex cursor-pointer items-start gap-2 text-sm">
                    <RadioGroupItem className="mt-0.5" value={n} />
                    <Choice label={o.label} description={o.description} />
                  </label>
                ))}
              </RadioGroup>
            )}
            <Input dir="auto" aria-label={t.questionsOther} placeholder={t.questionsOther} maxLength={QUESTIONS.text} value={said[i]?.text ?? ''} onChange={(e) => set(i, { text: e.target.value })} />
          </fieldset>
        ))}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" size="sm" variant="outline" onClick={() => onAnswer(false)}>{t.questionsSkip}</Button>
          <Button type="submit" size="sm" disabled={!done}>{t.questionsSend}</Button>
        </div>
      </form>
    </Item>
  )
}

function Choice({ label, description }: { label: string; description?: string }) {
  return (
    <span className="flex min-w-0 flex-col">
      <span dir="auto" className="wrap-anywhere">{label}</span>
      {description && <span dir="auto" className="text-muted-foreground wrap-anywhere">{description}</span>}
    </span>
  )
}

const failedOf = (result: Block | undefined, live: boolean) => (result ? !!result.meta.error : !live)

function StepLine({ step, live }: { step: Step; live: boolean }) {
  if ('think' in step) return <Thought text={step.think.body} live={live} />
  if ('draft' in step) return <Thought draft text={step.draft.body} live={live} />
  const { call: c, result, skipped } = step
  if (skipped || c.meta.allowed === false) {
    const mine = own()[String(c.meta.name)]
    return (
      <TraceLine>
        <TraceIcon>{mine ? mine[0] : <WrenchIcon />}</TraceIcon>
        <TraceTitle>{mine ? <Fill text={mine[3]}>{String(c.meta.about ?? argsOf(c).query)}</Fill> : <Fill text={skipped ? t.unanswered : t.denied}>{String(c.meta.name)}</Fill>}</TraceTitle>
      </TraceLine>
    )
  }
  return <ToolLine call={c} result={result} live={live} />
}

/** Open while the model thinks, unless the reader decides otherwise. */
/** Words that aren't the answer: thoughts, or in mixed mode, the draft for the second model. */
function Thought({ text, live, draft }: { text: string; live: boolean; draft?: boolean }) {
  const [open, setOpen] = useState<boolean>()
  return (
    <TraceCollapsible open={open ?? live} onOpenChange={setOpen}>
      <TraceCollapsibleTrigger>
        <TraceLine status={live ? 'running' : undefined}>
          <TraceIcon>{draft ? <PencilLineIcon /> : <BrainIcon />}</TraceIcon>
          <TraceTitle>{draft ? (live ? t.draftingNow : t.draft) : live ? t.thinkingNow : t.thought}</TraceTitle>
        </TraceLine>
      </TraceCollapsibleTrigger>
      <TraceCollapsibleContent className="text-sm"><Markdown text={text} className="gap-2" /></TraceCollapsibleContent>
    </TraceCollapsible>
  )
}

/** What a tool was called with, easy to read. */
function argsOf(c: Block): { input: string; query: string } {
  try {
    const args = JSON.parse(c.body)
    // Where it looked: a repository, and a branch or tag if it isn't the current one.
    const place = [args.repo, args.branch && `@${args.branch}`].filter(Boolean).join(' ')
    if (c.meta.name === 'ask_user') return { query: (questionsOf(c) ?? []).map((q) => q.header || q.question).join(', '), input: '' }
    if (c.meta.name === 'compare_branches') return { query: [`${args.from} … ${args.to}`, args.repo, args.path].filter(Boolean).join(', '), input: '' }
    if (c.meta.name === 'switch_branch') return { query: [args.repo, args.to].filter(Boolean).join(': '), input: '' }
    if (c.meta.name === 'list_folder') return { query: [args.name, args.path].filter(Boolean).join(', ') || '/', input: '' }
    if (c.meta.name === 'search_folder') return { query: [args.query, args.path].filter(Boolean).join(', '), input: '' }
    if (/repo/.test(String(c.meta.name))) return { query: [args.query ?? args.file ?? args.name ?? args.path, place].filter(Boolean).join(', '), input: '' }
    return { query: String(args.query ?? args.file ?? args.text ?? args.name ?? args.title ?? ''), input: Object.keys(args).length ? JSON.stringify(args, null, 2) : '' }
  } catch { return { input: c.body, query: '' } } // still arriving, or broken: shown as it is
}

function codeOf(c: Block): string { try { return String(JSON.parse(c.body).code ?? '') } catch { return '' } }

/** Longer results open next to the chat. */
const LONG = { letters: 1500, lines: 20 }

const program = (l: string): [ReactNode, string, string, string] => [<SquareTerminalIcon />, t.codeRunning.replace('{l}', l), t.codeRan.replace('{l}', l), t.codeFailed.replace('{l}', l)]

/** Tools of the app itself: their icon, and what to say while they run, after it, and if it failed. */
const own = (): Record<string, [icon: ReactNode, now: string, done: string, failed: string] | undefined> => ({
  web_search: [<GlobeIcon />, t.searching, t.searched, t.searchFailed],
  read_file: [<FileTextIcon />, t.reading, t.read, t.readFailed],
  search_files: [<FileSearchIcon />, t.searchingFiles, t.searchedFiles, t.searchFilesFailed],
  search_repos: [<FileSearchIcon />, t.searchingCode, t.searchedCode, t.searchCodeFailed],
  read_repo_file: [<FileCodeIcon />, t.reading, t.read, t.readFailed],
  repo_files: [<FolderIcon />, t.listingFiles, t.listedFiles, t.listFailed],
  repo_branches: [<GitBranchIcon />, t.readingBranches, t.readBranches, t.branchesFailed],
  switch_branch: [<GitBranchIcon />, t.switching, t.switched, t.switchFailed],
  compare_branches: [<GitCompareIcon />, t.comparing, t.compared, t.compareFailed],
  list_folder: [<FolderIcon />, t.listingFiles, t.listedFiles, t.listFailed],
  search_folder: [<FileSearchIcon />, t.findingInFolder, t.foundInFolder, t.findInFolderFailed],
  read_folder_file: [<FileCodeIcon />, t.reading, t.read, t.readFailed],
  edit_folder_file: [<FilePenIcon />, t.editingFile, t.editedFile, t.editFileFailed],
  write_folder_file: [<FilePenIcon />, t.writingFile, t.wroteFile, t.writeFileFailed],
  delete_folder_file: [<FileXIcon />, t.deletingFile, t.deletedFile, t.deleteFileFailed],
  remember: [<NotebookPenIcon />, t.remembering, t.remembered, t.rememberFailed],
  forget: [<EraserIcon />, t.forgetting, t.forgotten, t.forgetFailed],
  remember_for_project: [<NotebookPenIcon />, t.noting, t.noted, t.noteFailed],
  forget_for_project: [<EraserIcon />, t.forgetting, t.noteGone, t.forgetFailed],
  skill: [<BookOpenIcon />, t.readingSkill, t.readSkill, t.skillFailed],
  tasks: [<ListTodoIcon />, t.readingTasks, t.readTasks, t.tasksFailed],
  save_task: [<ListTodoIcon />, t.savingTask, t.savedTask, t.taskFailed],
  events: [<CalendarIcon />, t.readingEvents, t.readEvents, t.eventsFailed],
  save_event: [<CalendarIcon />, t.savingEvent, t.savedEvent, t.eventFailed],
  delete_event: [<CalendarIcon />, t.deletingEvent, t.deletedEvent, t.deleteEventFailed],
  agent: [<BotIcon />, t.helping, t.helped, t.helpFailed],
  make_image: [<ImageIcon />, t.makingImage, t.madeImage, t.imageFailed],
  edit_image: [<ImagesIcon />, t.editingImage, t.editedImage, t.editFailed],
  run_python: program('Python'),
  run_javascript: program('JavaScript'),
  run_lua: program('Lua'),
  make_video: [<VideoIcon />, t.makingVideo, t.madeVideo, t.videoFailed],
  ask_user: [<MessageCircleQuestionIcon />, t.askingUser, t.askedUser, t.askUserFailed],
  tool_search: [<PackageSearchIcon />, t.findingTools, t.foundTools, t.findToolsFailed],
})
/** These have nothing more to show than their line. */
const PLAIN = ['remember', 'forget', 'remember_for_project', 'forget_for_project', 'save_task', 'save_event', 'delete_event', 'make_image', 'edit_image', 'make_video', 'edit_folder_file', 'write_folder_file', 'delete_folder_file']

function ToolLine({ call: c, result, live }: { call: Block; result?: Block; live: boolean }) {
  const name = String(c.meta.name)
  const mine = own()[name]
  const search = ['web_search', 'search_files', 'search_repos'].includes(name)
  const { input, query } = argsOf(c)
  const running = live && (!result || !!result.meta.running)
  const failed = !running && failedOf(result, live)
  const [icon, now, after, broken] = mine ?? [<WrenchIcon />, t.running, t.ran, t.runFailed]
  const text = running ? now : failed ? broken : after
  const about = mine ? String(result?.meta.about ?? c.meta.about ?? (query || '…')) : name
  // What was read on this computer is only in this page.
  const body = result?.meta.held ? readHere(result.meta) ?? t.notKept : result?.body ?? ''
  const stack = failed && result ? parseStack(body) : undefined
  const found = (result?.meta.sources as Source[] | undefined) ?? []
  const code = mine && name.startsWith('run_') ? codeOf(c) : ''
  const given = code ? <Output title={t.program} text={code} code /> : !mine && input && <Output title={t.toolInput} text={input} />
  const long = !!result && !stack && !(search && found.length) && (body.length > LONG.letters || body.split('\n').length > LONG.lines)
  const line = (
    <TraceLine status={running ? 'running' : failed ? 'error' : undefined}>
      <TraceIcon>{icon}</TraceIcon>
      <TraceTitle><Fill text={text}>{about}</Fill></TraceTitle>
      {long && !running && <TraceIcon><ChevronRightIcon className="rtl:rotate-180" /></TraceIcon>}
    </TraceLine>
  )
  if (!result || running || (PLAIN.includes(name) && !failed)) return line
  const report = name === 'agent' && !failed && <Markdown text={body} sources={new Map(found.map((s) => [s.n, s]))} className="text-sm" />
  if (long) return (
    <Sheet>
      <SheetTrigger>{line}</SheetTrigger>
      <SheetContent side={lang === 'he' ? 'left' : 'right'} className="overflow-y-auto data-[side=left]:sm:max-w-2xl data-[side=right]:sm:max-w-2xl">
        <SheetHeader>
          <SheetTitle className="pe-8"><Fill text={text}>{about}</Fill></SheetTitle>
          <SheetDescription className="sr-only">{t.toolOutput}</SheetDescription>
        </SheetHeader>
        <div className="flex flex-col gap-4 px-4 pb-4">
          {given}
          {report || <Output title={t.toolOutput} text={body} failed={failed} whole />}
        </div>
      </SheetContent>
    </Sheet>
  )
  return (
    <TraceCollapsible>
      <TraceCollapsibleTrigger>{line}</TraceCollapsibleTrigger>
      <TraceCollapsibleContent className="flex flex-col gap-2">
        {search && found.length ? <div className="flex flex-wrap gap-1.5">{found.map((s) => <Citation key={s.n} source={s} />)}</div> : (
          <>
            {given}
            {stack ? <Stack {...stack} /> : report || <Output title={t.toolOutput} text={body} failed={failed} />}
          </>
        )}
      </TraceCollapsibleContent>
    </TraceCollapsible>
  )
}

function Output({ title, text, failed, whole, code }: { title: string; text: string; failed?: boolean; whole?: boolean; /** Always from left to right. */ code?: boolean }) {
  return (
    <CodeBlock size="sm" variant={failed ? 'destructive' : 'default'}>
      <CodeBlockHeader><CodeBlockTitle>{title}</CodeBlockTitle><CodeBlockActions><CodeBlockCopyButton value={text} /></CodeBlockActions></CodeBlockHeader>
      <CodeBlockContent wrap {...(whole ? { lineNumbers: true } : { dir: code ? 'ltr' : 'auto', className: 'max-h-64' })}>{text}</CodeBlockContent>
    </CodeBlock>
  )
}

/** An error with the places it went through. Those inside of libraries are folded. */
function Stack({ error, frames }: NonNullable<ReturnType<typeof parseStack>>) {
  const own = frames.filter((f) => !f.library)
  const library = frames.filter((f) => f.library)
  return (
    <div dir="ltr" className="flex flex-col gap-2">
      <p className="font-mono text-xs wrap-anywhere whitespace-pre-wrap text-destructive">{error}</p>
      <Trace>
        {own.map((f, i) => (
          <TraceLine key={i}><TraceIcon><FileCodeIcon /></TraceIcon><TraceTitle>{f.name ? `${f.name} in ` : ''}{f.place}</TraceTitle></TraceLine>
        ))}
        {library.length > 0 && (
          <TraceCollapsible>
            <TraceCollapsibleTrigger><TraceLine><TraceIcon><LayersIcon /></TraceIcon><TraceTitle>{t.libraryFrames(library.length)}</TraceTitle></TraceLine></TraceCollapsibleTrigger>
            <TraceCollapsibleContent>
              <ol tabIndex={0} className="flex flex-col gap-1 overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs">
                {library.map((f, i) => <li key={i} className="whitespace-nowrap">{f.name ? `${f.name} in ` : ''}{f.place}</li>)}
              </ol>
            </TraceCollapsibleContent>
          </TraceCollapsible>
        )}
      </Trace>
    </div>
  )
}

function PlanLine({ plan, writing, asking }: { plan: Plan; writing: boolean; /** It goes on when the user has answered. */ asking: boolean }) {
  const done = plan.steps.filter((s) => s.status === 'done').length
  return (
    <TraceCollapsible defaultOpen>
      <TraceCollapsibleTrigger>
        <TraceLine status={writing && done < plan.steps.length ? 'running' : undefined}>
          <TraceIcon><RouteIcon /></TraceIcon>
          <TraceTitle><bdi>{plan.title}</bdi></TraceTitle>
          <TraceDescription>{t.planDone(done, plan.steps.length)}</TraceDescription>
        </TraceLine>
      </TraceCollapsibleTrigger>
      <TraceCollapsibleContent className="flex flex-col gap-2">
        {typeof plan.description === 'string' && plan.description && <p dir="auto" className="text-sm text-muted-foreground">{plan.description}</p>}
        <Trace>
          {plan.steps.map((s, i) => (
            <TraceLine key={i} status={s.status === 'pending' ? 'pending' : writing && s.status === 'running' ? 'running' : undefined}>
              <TraceIcon>{s.status === 'done' ? <CircleCheckIcon /> : s.status === 'running' ? (writing || asking ? <CircleDotIcon /> : <CircleAlertIcon />) : <CircleIcon />}</TraceIcon>
              <TraceTitle><bdi>{s.title}</bdi></TraceTitle>
            </TraceLine>
          ))}
        </Trace>
      </TraceCollapsibleContent>
    </TraceCollapsible>
  )
}
