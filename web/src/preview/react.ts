// Runs inside the sandbox of public/preview.html, never in the app: turns a React component that a model wrote into
// a page. Vite builds it as one script with everything in it, which Preview.tsx puts into the page.

import '@tailwindcss/browser'
import * as React from 'react'
import * as ReactDOM from 'react-dom'
import * as client from 'react-dom/client'
import * as jsx from 'react/jsx-runtime'
import { transform } from 'sucrase'

/** Texts in the language of the app. `{m}` is the name of a module. */
export type Words = { error: string; module: string; component: string }

const modules: Record<string, unknown> = { react: React, 'react-dom': ReactDOM, 'react-dom/client': client, 'react/jsx-runtime': jsx, 'react/jsx-dev-runtime': jsx }
// For code that uses it without importing it, and for the icons, which come in a script of their own when the code wants them. See icons.ts.
Object.assign(self, { React })

/** Icons, where one that doesn't exist says so, instead of an error about an invalid element somewhere in React. */
function icons(lucide: object) {
  return new Proxy(lucide, { get: (all, name) => {
    if (typeof name !== 'string' || name in all || name === '__esModule' || name === 'then') return (all as Record<string | symbol, unknown>)[name]
    throw new Error(`lucide-react has no icon ${name}`)
  } })
}

let box: HTMLElement | undefined
let words: Words = { error: 'Error', module: '{m} is not available here.', component: 'The code has no component as its default export.' }

/** Shows an error over the page. The newest few stay. */
function show(e: unknown, where = '') {
  if (!box) {
    box = document.createElement('div')
    box.setAttribute('role', 'alert')
    box.style.cssText = 'position:fixed;inset:auto 0 0 0;max-height:60%;overflow:auto;margin:0;padding:8px 12px;background:#fef2f2;color:#991b1b;border-top:1px solid #fca5a5;font:12px/1.5 ui-monospace,monospace;white-space:pre-wrap;z-index:2147483647;direction:ltr;text-align:left'
    document.body.append(box)
  }
  const item = document.createElement('div')
  const title = document.createElement('strong')
  title.textContent = words.error + ' '
  item.append(title, (e instanceof Error ? `${e.name === 'Error' ? '' : e.name + ': '}${e.message}` : String(e)) + where.replace(/\n\s*\n/g, '\n').trimEnd())
  box.append(item)
  while (box.childElementCount > 5) box.firstElementChild!.remove()
}
addEventListener('error', (e) => show(e.error ?? e.message))
addEventListener('unhandledrejection', (e) => show(e.reason))

function require(name: string): unknown {
  if (name in modules) return modules[name]
  const lucide = (self as { lucide?: object }).lucide
  if (name === 'lucide-react' && lucide) return modules[name] = icons(lucide)
  throw new Error(words.module.replace('{m}', name))
}

/** Runs the code and draws its default export. */
function preview(code: string, typescript: boolean, given: Words) {
  words = given
  const root = document.getElementById('root')!
  try {
    const file = typescript ? 'component.tsx' : 'component.jsx'
    const js = transform(code, { transforms: typescript ? ['typescript', 'jsx', 'imports'] : ['jsx', 'imports'], jsxRuntime: 'automatic', production: true, filePath: file }).code
    const module = { exports: {} as Record<string, unknown> }
    // On the first line, so that errors name the lines of the code.
    const run = (0, eval)(`(function (require, exports, module) {${js}\n})\n//# sourceURL=${file}`) as (r: typeof require, e: object, m: object) => void
    run(require, module.exports, module)
    const made = module.exports.default ?? module.exports
    // Some draw it themselves.
    if (typeof made !== 'function' && !(made && typeof made === 'object' && '$$typeof' in made)) { if (!root.childElementCount) show(words.component); return }
    client.createRoot(root, { onUncaughtError: (e, info) => show(e, info.componentStack ?? '') }).render(React.createElement(made as React.ComponentType))
  } catch (e) { show(e) }
}
Object.assign(self, { preview })
