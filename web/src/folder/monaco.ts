// The editor, with only the parts that make sense here: colors for many languages, searching and comparing.
// It knows nothing about types, because it only sees the open files and would find errors that aren't there.
import * as monaco from 'monaco-editor/editor/editor.api.js'
import EditorWorker from 'monaco-editor/editor/editor.worker.js?worker'
import 'monaco-editor/editor/browser/coreCommands.js'
import 'monaco-editor/editor/browser/widget/codeEditor/codeEditorWidget.js'
import 'monaco-editor/editor/browser/widget/diffEditor/diffEditor.contribution.js'
import 'monaco-editor/editor/common/standaloneStrings.js'
import 'monaco-editor/editor/contrib/bracketMatching/browser/bracketMatching.js'
import 'monaco-editor/editor/contrib/caretOperations/browser/caretOperations.js'
import 'monaco-editor/editor/contrib/clipboard/browser/clipboard.js'
import 'monaco-editor/editor/contrib/comment/browser/comment.js'
import 'monaco-editor/editor/contrib/contextmenu/browser/contextmenu.js'
import 'monaco-editor/editor/contrib/cursorUndo/browser/cursorUndo.js'
import 'monaco-editor/editor/contrib/dnd/browser/dnd.js'
import 'monaco-editor/editor/contrib/find/browser/findController.js'
import 'monaco-editor/editor/contrib/folding/browser/folding.js'
import 'monaco-editor/editor/contrib/hover/browser/hoverContribution.js'
import 'monaco-editor/editor/contrib/indentation/browser/indentation.js'
import 'monaco-editor/editor/contrib/lineSelection/browser/lineSelection.js'
import 'monaco-editor/editor/contrib/linesOperations/browser/linesOperations.js'
import 'monaco-editor/editor/contrib/multicursor/browser/multicursor.js'
import 'monaco-editor/editor/contrib/readOnlyMessage/browser/contribution.js'
import 'monaco-editor/editor/contrib/smartSelect/browser/smartSelect.js'
import 'monaco-editor/editor/contrib/stickyScroll/browser/stickyScrollContribution.js'
import 'monaco-editor/editor/contrib/suggest/browser/suggestController.js'
import 'monaco-editor/editor/contrib/toggleTabFocusMode/browser/toggleTabFocusMode.js'
// Shows letters that only look like others, and those that nobody sees.
import 'monaco-editor/editor/contrib/unicodeHighlighter/browser/unicodeHighlighter.js'
import 'monaco-editor/editor/contrib/wordHighlighter/browser/wordHighlighter.js'
import 'monaco-editor/editor/contrib/wordOperations/browser/wordOperations.js'
import 'monaco-editor/editor/contrib/wordPartOperations/browser/wordPartOperations.js'
import 'monaco-editor/editor/standalone/browser/quickAccess/standaloneGotoLineQuickAccess.js'
import 'monaco-editor/editor/standalone/browser/quickAccess/standaloneCommandsQuickAccess.js'
import 'monaco-editor/features/codicon/register.js'

import 'monaco-editor/languages/definitions/bat/register.js'
import 'monaco-editor/languages/definitions/clojure/register.js'
import 'monaco-editor/languages/definitions/coffee/register.js'
import 'monaco-editor/languages/definitions/cpp/register.js'
import 'monaco-editor/languages/definitions/csharp/register.js'
import 'monaco-editor/languages/definitions/css/register.js'
import 'monaco-editor/languages/definitions/dart/register.js'
import 'monaco-editor/languages/definitions/dockerfile/register.js'
import 'monaco-editor/languages/definitions/elixir/register.js'
import 'monaco-editor/languages/definitions/fsharp/register.js'
import 'monaco-editor/languages/definitions/go/register.js'
import 'monaco-editor/languages/definitions/graphql/register.js'
import 'monaco-editor/languages/definitions/handlebars/register.js'
import 'monaco-editor/languages/definitions/hcl/register.js'
import 'monaco-editor/languages/definitions/html/register.js'
import 'monaco-editor/languages/definitions/ini/register.js'
import 'monaco-editor/languages/definitions/java/register.js'
import 'monaco-editor/languages/definitions/javascript/register.js'
import 'monaco-editor/languages/definitions/julia/register.js'
import 'monaco-editor/languages/definitions/kotlin/register.js'
import 'monaco-editor/languages/definitions/less/register.js'
import 'monaco-editor/languages/definitions/lua/register.js'
import 'monaco-editor/languages/definitions/markdown/register.js'
import 'monaco-editor/languages/definitions/mdx/register.js'
import 'monaco-editor/languages/definitions/objective-c/register.js'
import 'monaco-editor/languages/definitions/pascal/register.js'
import 'monaco-editor/languages/definitions/perl/register.js'
import 'monaco-editor/languages/definitions/php/register.js'
import 'monaco-editor/languages/definitions/powershell/register.js'
import 'monaco-editor/languages/definitions/protobuf/register.js'
import 'monaco-editor/languages/definitions/pug/register.js'
import 'monaco-editor/languages/definitions/python/register.js'
import 'monaco-editor/languages/definitions/r/register.js'
import 'monaco-editor/languages/definitions/razor/register.js'
import 'monaco-editor/languages/definitions/restructuredtext/register.js'
import 'monaco-editor/languages/definitions/ruby/register.js'
import 'monaco-editor/languages/definitions/rust/register.js'
import 'monaco-editor/languages/definitions/scala/register.js'
import 'monaco-editor/languages/definitions/scheme/register.js'
import 'monaco-editor/languages/definitions/scss/register.js'
import 'monaco-editor/languages/definitions/shell/register.js'
import 'monaco-editor/languages/definitions/solidity/register.js'
import 'monaco-editor/languages/definitions/sql/register.js'
import 'monaco-editor/languages/definitions/swift/register.js'
import 'monaco-editor/languages/definitions/systemverilog/register.js'
import 'monaco-editor/languages/definitions/twig/register.js'
import 'monaco-editor/languages/definitions/typescript/register.js'
import 'monaco-editor/languages/definitions/vb/register.js'
import 'monaco-editor/languages/definitions/wgsl/register.js'
import 'monaco-editor/languages/definitions/xml/register.js'
import 'monaco-editor/languages/definitions/yaml/register.js'
import { codeTheme, codeThemes } from '../codeThemes'
import { isDark, onTheme } from '../theme'

declare global { interface Window { MonacoEnvironment?: { getWorker: () => Worker } } }
window.MonacoEnvironment = { getWorker: () => new EditorWorker() }

// The editor brings its colors for JSON only together with a service that checks it.
monaco.languages.register({ id: 'json', extensions: ['.json', '.jsonc', '.json5', '.jsonl', '.webmanifest', '.map'], filenames: ['.prettierrc', '.babelrc', '.eslintrc'] })
monaco.languages.setLanguageConfiguration('json', { comments: { lineComment: '//', blockComment: ['/*', '*/'] }, brackets: [['{', '}'], ['[', ']']], autoClosingPairs: [{ open: '{', close: '}' }, { open: '[', close: ']' }, { open: '"', close: '"', notIn: ['string'] }] })
monaco.languages.setMonarchTokensProvider('json', {
  tokenizer: {
    root: [
      [/"(?:[^"\\]|\\.)*"(?=\s*:)/, 'key'], [/"(?:[^"\\]|\\.)*"?/, 'string'], [/-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?/, 'number'], [/\b(?:true|false|null)\b/, 'keyword'],
      [/\/\/.*$/, 'comment'], [/\/\*/, 'comment', '@comment'], [/[{}[\]]/, '@brackets'], [/[,:]/, 'delimiter'],
    ],
    comment: [[/[^*]+/, 'comment'], [/\*\//, 'comment', '@pop'], [/\*/, 'comment']],
  },
})
// These look enough like others.
monaco.languages.register({ id: 'ini', extensions: ['.toml', '.conf', '.cfg', '.service', '.env'], filenames: ['Cargo.lock', '.editorconfig', '.npmrc', '.env'] })
monaco.languages.register({ id: 'html', extensions: ['.vue', '.svelte', '.astro'] })
monaco.languages.register({ id: 'shell', extensions: ['.zsh', '.fish', '.bashrc'], filenames: ['Makefile', 'PKGBUILD', '.bashrc', '.zshrc', '.gitignore', '.dockerignore'] })

const brush = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!
/** Any color of a stylesheet, as the editor wants it. */
function hex(color: string): string {
  brush.clearRect(0, 0, 1, 1)
  brush.fillStyle = color
  brush.fillRect(0, 0, 1, 1)
  return '#' + [...brush.getImageData(0, 0, 1, 1).data].slice(0, 3).map((n) => n.toString(16).padStart(2, '0')).join('')
}
/** The colors of the app's own theme, which are only in the stylesheet. */
function ofApp() {
  const probe = document.body.appendChild(document.createElement('i'))
  const of = (name: string) => { probe.style.color = `var(--${name})`; return hex(getComputedStyle(probe).color) }
  const code = (name: string) => of('code-' + name)
  const colors = {
    dark: isDark(), page: of('page'), side: of('side'), line: of('line'), text: of('text'), dim: of('dim'), comment: code('comment'), keyword: code('keyword'), string: code('string'), number: code('number'), function: code('function'),
    type: code('type'), tag: code('tag'), operator: code('operator'), builtin: code('builtin'), variable: code('variable'), attr: code('attr'),
  }
  probe.remove()
  return colors
}

/** Gives the editor the same colors as the code in chats. */
export function paint() {
  const chosen = codeTheme()
  const c = chosen === 'theme' ? ofApp() : codeThemes[chosen].colors
  const rule = (color: string, ...tokens: string[]) => tokens.map((token) => ({ token, foreground: color.slice(1) }))
  monaco.editor.defineTheme('code', {
    base: c.dark ? 'vs-dark' : 'vs',
    inherit: true,
    rules: [
      ...rule(c.text, '', 'identifier', 'delimiter', 'source'),
      ...rule(c.comment, 'comment'), ...rule(c.keyword, 'keyword', 'metatag', 'meta'), ...rule(c.string, 'string', 'string.escape', 'regexp', 'attribute.value'), ...rule(c.number, 'number', 'constant', 'attribute.value.number', 'attribute.value.unit'),
      ...rule(c.type, 'type', 'namespace', 'annotation'), ...rule(c.tag, 'tag', 'key', 'type.yaml', 'string.key.json'), ...rule(c.attr, 'attribute.name'), ...rule(c.operator, 'operator', 'keyword.operator'), ...rule(c.builtin, 'predefined', 'support'),
      ...rule(c.variable, 'variable', 'variable.predefined'), ...rule(c.function, 'function', 'strong', 'keyword.md'),
    ],
    colors: {
      'editor.background': c.page, 'editor.foreground': c.text, 'editorLineNumber.foreground': c.dim, 'editorLineNumber.activeForeground': c.text, 'editorCursor.foreground': c.function, 'editorGutter.background': c.page,
      'editor.selectionBackground': c.function + '40', 'editor.inactiveSelectionBackground': c.function + '26', 'editor.lineHighlightBackground': '#00000000', 'editor.lineHighlightBorder': c.line, 'editorIndentGuide.background1': c.line, 'editorIndentGuide.activeBackground1': c.dim,
      'editorWidget.background': c.side, 'editorWidget.foreground': c.text, 'editorWidget.border': c.line, 'editorHoverWidget.background': c.side, 'editorSuggestWidget.background': c.side, 'editorSuggestWidget.selectedBackground': c.line, 'input.background': c.page, 'input.foreground': c.text, 'input.border': c.line, 'focusBorder': c.function,
      'menu.background': c.side, 'menu.foreground': c.text, 'menu.selectionBackground': c.line, 'menu.selectionForeground': c.text, 'quickInput.background': c.side, 'quickInput.foreground': c.text, 'list.hoverBackground': c.line, 'list.focusBackground': c.line, 'list.focusForeground': c.text,
      'editorStickyScroll.background': c.page, 'editorStickyScrollHover.background': c.side, 'scrollbarSlider.background': c.dim + '40', 'scrollbarSlider.hoverBackground': c.dim + '60', 'scrollbarSlider.activeBackground': c.dim + '80', 'scrollbar.shadow': '#00000000',
      'diffEditor.insertedTextBackground': c.dark ? '#3fb95040' : '#2da44e40', 'diffEditor.insertedLineBackground': c.dark ? '#3fb95020' : '#2da44e20', 'diffEditor.removedTextBackground': c.dark ? '#f8514940' : '#cf222e30', 'diffEditor.removedLineBackground': c.dark ? '#f8514920' : '#cf222e18',
    },
  })
  monaco.editor.setTheme('code')
}
paint()
onTheme(paint)

export { monaco }
