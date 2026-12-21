import { useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { t } from './i18n'
import { isDark, onTheme } from './theme'
import type { Words } from './preview/react'

// Shows what a model wrote as HTML, a React component, SVG or a Mermaid diagram. It runs in a sandbox: a page that has
// no access to this app or its cookies, and can't load anything. It can still send what it has, or what is typed into
// it, out by WebRTC in browsers that don't know `webrtc 'block'`; no browser lets us turn that off for sure. So pages
// run only when asked, and say so. See public/preview.html.

function sandbox(): HTMLIFrameElement {
  const f = document.createElement('iframe')
  f.setAttribute('sandbox', 'allow-scripts')
  f.src = '/preview.html'
  return f
}

/** Puts `html` into a frame as soon as it is ready. Returns a function that stops waiting. */
function fill(frame: HTMLIFrameElement, html: string): () => void {
  const on = (e: MessageEvent) => {
    if (e.source !== frame.contentWindow || e.data !== 'ready') return
    stop()
    frame.contentWindow!.postMessage({ html }, '*')
  }
  const stop = () => removeEventListener('message', on)
  addEventListener('message', on)
  return stop
}

/** The text, once it has stopped changing for a moment. */
function useCalm(text: string): string {
  const [calm, setCalm] = useState(text)
  useEffect(() => {
    const timer = setTimeout(() => setCalm(text), 400)
    return () => clearTimeout(timer)
  }, [text])
  return calm
}

export function Page({ html }: { html: string }) {
  const box = useRef<HTMLDivElement>(null)
  const calm = useCalm(html)
  useEffect(() => {
    const frame = sandbox()
    frame.title = t.preview
    frame.className = 'size-full'
    const stop = fill(frame, calm)
    box.current!.replaceChildren(frame)
    return stop
  }, [calm])
  // White, because pages expect it, whatever the theme is.
  return (
    <>
      <p dir="auto" className="px-3 py-1.5 text-xs text-muted-foreground">{t.previewNote}</p>
      <div ref={box} className="h-104 max-h-[75svh] min-h-24 resize-y overflow-hidden bg-white" />
    </>
  )
}

/** A script for inside of a page, with everything it needs. Vite builds it on its own. */
async function script(load: Promise<{ default: string }>): Promise<string> {
  const r = await fetch((await load).default)
  if (!r.ok) throw new Error(r.statusText)
  return (await r.text()).replaceAll('</script', '<\\/script')
}

let reacting: Promise<string> | undefined
let iconing: Promise<string> | undefined

/** A React component, with Tailwind and lucide-react. The page runs it, so the code can't reach this app either. */
export function ReactPage({ code, typescript }: { code: string; typescript: boolean }) {
  const [runtime, setRuntime] = useState<string>()
  const [error, setError] = useState<unknown>()
  const icons = /['"]lucide-react['"]/.test(code)
  useEffect(() => {
    reacting ??= script(import('./preview/react.ts?worker&url'))
    if (icons) iconing ??= script(import('./preview/icons.ts?worker&url'))
    Promise.all([reacting, icons ? iconing : '']).then(([r, i]) => setRuntime(r + `</script><script>${i}`), (e: unknown) => { reacting = iconing = undefined; setError(e) })
  }, [icons])
  if (error) return <p role="alert" className="p-3 text-sm text-destructive">{t.previewBroken}</p>
  if (runtime === undefined) return <div className="h-104 max-h-[75svh] min-h-24 animate-pulse bg-muted" />
  // Text inside of a script can't end it, or start a comment there.
  const json = (v: unknown) => JSON.stringify(v).replaceAll('<', '\\u003c')
  const words: Words = { error: t.previewError, module: t.previewModule, component: t.previewComponent }
  return <Page html={`<!doctype html><html><head><meta charset="utf-8"><script>${runtime}</script></head><body><div id="root"></div><script>preview(${json(code)}, ${typescript}, ${json(words)})</script></body></html>`} />
}

/** A picture in SVG. As an image, it can't run scripts or load anything. While it doesn't work, like while it is still being written, the newest one that did stays. */
export function useSvg(text: string | undefined, done: boolean): { src?: string; broken: boolean } {
  const [src, setSrc] = useState<string>()
  const [broken, setBroken] = useState(false)
  const calm = useCalm(text ?? '')
  useEffect(() => {
    if (!calm.trim()) return
    // Browsers know it without these, but pictures are read as XML.
    let xml = calm.replace(/<svg(?=[\s>])(?![^>]*\sxmlns=)/, '<svg xmlns="http://www.w3.org/2000/svg"')
    if (xml.includes('xlink:')) xml = xml.replace(/<svg(?=[\s>])(?![^>]*\sxmlns:xlink=)/, '<svg xmlns:xlink="http://www.w3.org/1999/xlink"')
    const url = 'data:image/svg+xml,' + encodeURIComponent(xml)
    const image = new Image()
    image.onload = () => { setSrc(url); setBroken(false) }
    image.onerror = () => setBroken(true)
    image.src = url
    return () => { image.onload = image.onerror = null }
  }, [calm])
  return { src, broken: broken && done }
}

type Draw = (text: string, dark: boolean) => Promise<string>
let drawing: Promise<Draw> | undefined

const GLUE = `addEventListener('message', async (e) => {
  if (e.source !== parent) return
  const { id, text, dark } = e.data
  try {
    mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', suppressErrorRendering: true, htmlLabels: false, flowchart: { htmlLabels: false }, fontFamily: 'sans-serif', theme: dark ? 'dark' : 'default' })
    const box = document.createElement('div')
    box.innerHTML = (await mermaid.render('d' + id, text)).svg
    document.body.append(box)
    const svg = box.querySelector('svg'), { width, height } = svg.viewBox.baseVal
    svg.setAttribute('width', width)
    svg.setAttribute('height', height)
    parent.postMessage({ id, svg: new XMLSerializer().serializeToString(svg) }, '*')
    box.remove()
  } catch (e) {
    parent.postMessage({ id, error: String(e.message ?? e) }, '*')
  }
})
parent.postMessage('drawer', '*')`

/** One hidden sandbox draws all diagrams. It is only loaded when the first one appears. */
async function drawer(): Promise<Draw> {
  const code = await script(import('mermaid/dist/mermaid.min.js?url'))
  const frame = sandbox()
  frame.inert = true
  // Texts are measured there, so it needs a size.
  frame.className = 'pointer-events-none fixed -start-[200vw] top-0 h-[1000px] w-[1000px] opacity-0'
  const asked = new Map<number, (r: { svg?: string; error?: string }) => void>()
  const ready = new Promise<void>((ok) => addEventListener('message', (e) => {
    if (e.source !== frame.contentWindow) return
    if (e.data === 'drawer') ok()
    else if (typeof e.data.id === 'number') asked.get(e.data.id)?.(e.data)
  }))
  fill(frame, `<!doctype html><body><script>${code}</script><script>${GLUE}</script>`)
  document.body.append(frame)
  await ready
  let count = 0
  return (text, dark) => new Promise((ok, bad) => {
    const id = count++
    const done = (r: { svg?: string; error?: string }) => { asked.delete(id); clearTimeout(timer); if (r.svg) ok(r.svg); else bad(new Error(r.error)) }
    const timer = setTimeout(() => done({ error: 'timeout' }), 15_000)
    asked.set(id, done)
    frame.contentWindow!.postMessage({ id, text, dark }, '*')
  })
}

/** The picture of a Mermaid diagram. While it can't be drawn, like one that is still being written, the newest picture that worked stays. */
export function useDiagram(text: string | undefined): string | undefined {
  const [svg, setSvg] = useState<string>()
  const dark = useSyncExternalStore(onTheme, isDark)
  const calm = useCalm(text ?? '')
  useEffect(() => {
    if (!calm.trim()) return
    let on = true
    drawing ??= drawer()
    drawing.catch(() => { drawing = undefined }) // the next one tries again
    drawing.then((draw) => draw(calm, dark)).then((s) => { if (on) setSvg(s) }, () => {})
    return () => { on = false }
  }, [calm, dark])
  return svg && 'data:image/svg+xml,' + encodeURIComponent(svg)
}
