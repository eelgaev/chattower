import { useEffect, useRef } from 'react'
import { t } from '../i18n'
import { monaco } from './monaco'
import { type Workspace } from './workspace'

type Model = monaco.editor.ITextModel
type Single = monaco.editor.IStandaloneCodeEditor
const even = (s: string) => s.replaceAll('\r\n', '\n')

let count = 0
/** The open files as the editor holds them, with everything that can be undone. */
export class Models {
  private all = new Map<string, { model: Model; quiet: boolean }>()
  private views = new Map<string, monaco.editor.ICodeEditorViewState | null>()
  private space: Workspace
  constructor(space: Workspace) { this.space = space }

  /** The file itself, or what a model wants to make of it. */
  of(path: string, wanted: boolean, text: string): Model {
    const key = (wanted ? 'wanted ' : 'mine ') + path
    let m = this.all.get(key)
    if (!m) {
      const model = monaco.editor.createModel(text, undefined, monaco.Uri.from({ scheme: 'folder', authority: String(count++), path: '/' + path }))
      const made = m = { model, quiet: false }
      this.all.set(key, made)
      model.onDidChangeContent(() => { if (!made.quiet) this.space.type(path, model.getValue(undefined, true), wanted) })
    } else if (even(m.model.getValue(undefined, true)) !== even(text)) {
      // It was changed somewhere else. This can be undone like everything that is typed.
      m.quiet = true
      m.model.pushEditOperations([], [{ range: m.model.getFullModelRange(), text: text.replace(/^\ufeff/, '') }], () => null)
      m.quiet = false
    }
    return m.model
  }
  view = (path: string) => this.views.get(path)
  leave(path: string, view: monaco.editor.ICodeEditorViewState | null) { this.views.set(path, view) }
  /** Lets go of everything that was closed. */
  tidy() {
    for (const [key, m] of this.all) {
      const [kind, path] = [key.slice(0, key.indexOf(' ')), key.slice(key.indexOf(' ') + 1)]
      const d = this.space.docs.get(path)
      if (d && (kind === 'mine' || typeof d.wanted === 'string')) continue
      m.model.dispose()
      this.all.delete(key)
      if (!d) this.views.delete(path)
    }
  }
  end() { for (const m of this.all.values()) m.model.dispose(); this.all.clear() }
}

const OPTIONS: monaco.editor.IEditorOptions & monaco.editor.IGlobalEditorOptions = {
  theme: 'code', automaticLayout: true, fixedOverflowWidgets: true, minimap: { enabled: false }, scrollBeyondLastLine: false, fontSize: 13, lineHeight: 20, padding: { top: 8, bottom: 8 },
  fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace', smoothScrolling: false, renderLineHighlight: 'line', wordBasedSuggestions: 'currentDocument', quickSuggestions: false, lineNumbersMinChars: 4,
}

/** Follows what is selected, and shows a button next to it. */
function askable(editor: Single, space: Workspace, ask: () => void) {
  const node = document.createElement('button')
  node.type = 'button'
  node.className = 'ask-ai'
  node.textContent = t.askAi
  // The text has to stay selected.
  node.onmousedown = (e) => e.preventDefault()
  node.onclick = ask
  let at: monaco.IPosition | null = null
  const { ABOVE, BELOW } = monaco.editor.ContentWidgetPositionPreference
  let down = true
  const widget: monaco.editor.IContentWidget = { getId: () => 'ask-ai', getDomNode: () => node, allowEditorOverflow: true, getPosition: () => at && { position: at, preference: down ? [BELOW, ABOVE] : [ABOVE, BELOW] } }
  editor.addContentWidget(widget)
  editor.addAction({ id: 'ask-ai', label: t.askAi, keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyL], contextMenuGroupId: '0_ask', contextMenuOrder: 0, run: ask })
  const look = () => {
    const s = editor.getSelection()
    const some = !!s && !s.isEmpty()
    // A line of which nothing is selected doesn't count.
    space.mark(some ? s.startLineNumber : undefined, some ? (s.endColumn === 1 && s.endLineNumber > s.startLineNumber ? s.endLineNumber - 1 : s.endLineNumber) : undefined)
    at = some ? s.getPosition() : null
    down = !s || s.getDirection() === monaco.SelectionDirection.LTR
    editor.layoutContentWidget(widget)
  }
  editor.onDidChangeCursorSelection(look)
  editor.onDidChangeModel(look)
  return look
}

type Props = { space: Workspace; models: Models; path: string; /** The text as the workspace has it. */ mine: string; wanted?: string; onAsk: () => void }

/** One open file. */
export function Plain({ space, models, path, mine, onAsk, still }: Props & { /** Nobody may change it. */ still?: boolean }) {
  const host = useRef<HTMLDivElement>(null)
  const editor = useRef<Single>(null)
  const ask = useRef(onAsk)
  ask.current = onAsk
  useEffect(() => {
    const e = editor.current = monaco.editor.create(host.current!, { ...OPTIONS, model: null })
    askable(e, space, () => ask.current())
    return () => { e.setModel(null); e.dispose(); editor.current = null }
  }, [space])
  useEffect(() => {
    const e = editor.current!
    e.setModel(models.of(path, false, mine))
    e.restoreViewState(models.view(path) ?? null)
    return () => models.leave(path, e.saveViewState())
  }, [space, models, path]) // eslint-disable-line react-hooks/exhaustive-deps -- the text comes below
  useEffect(() => { models.of(path, false, mine) }, [models, path, mine])
  useEffect(() => editor.current!.updateOptions({ readOnly: !!still, ariaLabel: path }), [still, path, space])
  const place = space.place
  useEffect(() => {
    if (place?.path !== path) return
    editor.current!.setSelection(new monaco.Range(place.from, 1, place.to, Number.MAX_SAFE_INTEGER))
    editor.current!.revealLinesInCenter(place.from, place.to)
    space.place = undefined
  }, [place, path, space])
  return <div ref={host} data-editor="file" className="min-h-0 min-w-0 flex-1 overflow-hidden" />
}

/** What a model wants to change in a file. It can still be corrected here. */
export function Changes({ space, models, path, mine, wanted, onAsk }: Props & { wanted: string }) {
  const host = useRef<HTMLDivElement>(null)
  const editor = useRef<monaco.editor.IStandaloneDiffEditor>(null)
  const ask = useRef(onAsk)
  ask.current = onAsk
  useEffect(() => {
    const e = editor.current = monaco.editor.createDiffEditor(host.current!, { ...OPTIONS, originalEditable: false, useInlineViewWhenSpaceIsLimited: true, renderSideBySideInlineBreakpoint: 760, hideUnchangedRegions: { enabled: true }, renderOverviewRuler: false })
    askable(e.getModifiedEditor(), space, () => ask.current())
    return () => { e.setModel(null); e.dispose(); editor.current = null }
  }, [space])
  useEffect(() => {
    editor.current!.setModel({ original: models.of(path, false, mine), modified: models.of(path, true, wanted) })
    editor.current!.getModifiedEditor().updateOptions({ ariaLabel: path })
  }, [space, models, path]) // eslint-disable-line react-hooks/exhaustive-deps -- the texts come below
  useEffect(() => { models.of(path, false, mine); models.of(path, true, wanted) }, [models, path, mine, wanted])
  return <div ref={host} data-editor="changes" className="min-h-0 min-w-0 flex-1 overflow-hidden" />
}
