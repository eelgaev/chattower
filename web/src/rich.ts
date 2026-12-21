import { lexer, type Token, type Tokens } from 'marked'

// Markdown as HTML for the clipboard, so that a mail or a document keeps headings, lists, code and tables, and as plain text.
// Texts of models are untrusted: everything in them is escaped, and only links to web pages and mail addresses are kept.

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`)
/** Turns "&amp;" into "&", as the lexer leaves entities in text. */
function decode(s: string): string {
  if (!s.includes('&')) return s
  const e = document.createElement('textarea')
  e.innerHTML = s.replaceAll('<', '&lt;')
  return e.value
}
const safe = (href: string) => /^(https?:\/\/|mailto:)/i.test(href)

// Styles are written into the elements, because pasted HTML has no style sheet.
const MONO = 'font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace'
const CELL = 'border:1px solid #d0d7de;padding:4px 8px'

const tokens = (text: string) => lexer(text, { gfm: true, breaks: true })

/** Markdown as HTML. */
export function toHtml(text: string): string {
  return tokens(text).map((k) => block(k)).join('')
}

function block(token: Token): string {
  const k = token as Tokens.Generic
  switch (k.type) {
    case 'space': case 'def': return ''
    case 'heading': return `<h${k.depth} dir="auto">${inline(k.tokens)}</h${k.depth}>`
    case 'paragraph': return `<p dir="auto">${inline(k.tokens)}</p>`
    case 'code': return `<pre dir="ltr" style="${MONO};background:#f6f8fa;color:#1f2328;padding:8px 12px;border-radius:6px;white-space:pre-wrap"><code>${esc(k.text)}</code></pre>`
    case 'blockquote': return `<blockquote dir="auto" style="margin:0 0 0 0.5em;padding-inline-start:1em;border-inline-start:3px solid #d0d7de;color:#59636e">${(k.tokens ?? []).map(block).join('')}</blockquote>`
    case 'hr': return '<hr>'
    case 'list': {
      const items = (k as Tokens.List).items.map((item) => {
        const box = item.task ? (item.checked ? '☑ ' : '☐ ') : ''
        return `<li>${box}${item.tokens.map((x) => (x.type === 'text' ? inline((x as Tokens.Text).tokens ?? [x]) : x.type === 'checkbox' ? '' : block(x))).join('')}</li>`
      }).join('')
      return k.ordered ? `<ol dir="auto" start="${Number(k.start) || 1}">${items}</ol>` : `<ul dir="auto">${items}</ul>`
    }
    case 'table': {
      const table = k as Tokens.Table
      const side = (i: number) => (table.align[i] ? `;text-align:${table.align[i]}` : '')
      const head = table.header.map((c, i) => `<th style="${CELL}${side(i)}">${inline(c.tokens)}</th>`).join('')
      const rows = table.rows.map((row) => `<tr>${row.map((c, i) => `<td style="${CELL}${side(i)}">${inline(c.tokens)}</td>`).join('')}</tr>`).join('')
      return `<table dir="auto" style="border-collapse:collapse"><thead><tr>${head}</tr></thead><tbody>${rows}</tbody></table>`
    }
    case 'html': return `<p dir="auto" style="white-space:pre-wrap">${esc(k.raw)}</p>`
    default: return `<p dir="auto">${inline(k.tokens ?? [k])}</p>`
  }
}

function inline(list: Token[] | undefined): string {
  return (list ?? []).map((token) => {
    const k = token as Tokens.Generic
    switch (k.type) {
      case 'strong': return `<strong>${inline(k.tokens)}</strong>`
      case 'em': return `<em>${inline(k.tokens)}</em>`
      case 'del': return `<del>${inline(k.tokens)}</del>`
      case 'br': return '<br>'
      case 'codespan': return `<code style="${MONO}">${esc(k.text)}</code>`
      case 'link': return safe(k.href) ? `<a href="${esc(k.href)}">${inline(k.tokens)}</a>` : inline(k.tokens)
      // A picture from elsewhere would tell its server who reads it.
      case 'image': return safe(k.href) ? `<a href="${esc(k.href)}">${esc(k.text || k.href)}</a>` : esc(k.text)
      case 'text': return k.tokens ? inline(k.tokens) : esc(decode(k.text))
      case 'escape': return esc(k.text)
      default: return esc(k.raw)
    }
  }).join('')
}

/** Markdown as plain text: without its marks, but with the numbers of lists, and the addresses of links. */
export function toPlain(text: string): string {
  return tokens(text).map((k) => plainBlock(k, '')).filter((s) => s !== '').join('\n\n')
}

function plainBlock(token: Token, indent: string): string {
  const k = token as Tokens.Generic
  switch (k.type) {
    case 'space': case 'def': return ''
    case 'code': return k.text
    case 'blockquote': return (k.tokens ?? []).map((x) => plainBlock(x, '')).filter(Boolean).join('\n\n').replace(/^/gm, '> ')
    case 'hr': return '———'
    case 'list': {
      const list = k as Tokens.List
      return list.items.map((item, i) => {
        const mark = (list.ordered ? `${(Number(list.start) || 1) + i}. ` : '• ') + (item.task ? (item.checked ? '☑ ' : '☐ ') : '')
        const inner = item.tokens.map((x) => (x.type === 'text' ? plainInline((x as Tokens.Text).tokens ?? [x]) : x.type === 'checkbox' ? '' : plainBlock(x, indent + '   '))).filter(Boolean).join('\n')
        return indent + mark + inner
      }).join('\n')
    }
    case 'table': {
      const table = k as Tokens.Table
      const row = (cells: Tokens.TableCell[]) => cells.map((c) => plainInline(c.tokens)).join(' | ')
      return [row(table.header), ...table.rows.map(row)].join('\n')
    }
    case 'html': return k.raw.trim()
    default: return plainInline(k.tokens ?? [k])
  }
}

function plainInline(list: Token[] | undefined): string {
  return (list ?? []).map((token) => {
    const k = token as Tokens.Generic
    switch (k.type) {
      case 'strong': case 'em': case 'del': return plainInline(k.tokens)
      case 'br': return '\n'
      case 'codespan': return k.text
      case 'link': { const words = plainInline(k.tokens); return safe(k.href) && words !== k.href && words !== k.href.replace(/^mailto:/i, '') ? `${words} (${k.href})` : words }
      case 'image': return k.text ? `${k.text} (${k.href})` : k.href
      case 'text': return k.tokens ? plainInline(k.tokens) : decode(k.text)
      case 'escape': return k.text
      default: return k.raw
    }
  }).join('')
}
