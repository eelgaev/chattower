/** Browsers offer the clipboard only over HTTPS, but many home servers are plain HTTP. */
export async function copy(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    const box = document.createElement('textarea')
    box.value = text
    box.style.position = 'fixed'
    box.style.opacity = '0'
    document.body.append(box)
    box.select()
    const ok = document.execCommand('copy')
    box.remove()
    return ok
  }
}

/** Copies formatted text, with plain text for where formatting can't go. */
export async function copyRich(text: string, html: string): Promise<boolean> {
  const page = `<meta charset="utf-8"><div>${html}</div>`
  try {
    await navigator.clipboard.write([new ClipboardItem({ 'text/plain': new Blob([text], { type: 'text/plain' }), 'text/html': new Blob([page], { type: 'text/html' }) })])
    return true
  } catch {
    // Without HTTPS, the browser still lets a copy that the user started say what it copies.
    let done = false
    const put = (e: ClipboardEvent) => {
      if (!e.clipboardData) return
      e.clipboardData.setData('text/plain', text)
      e.clipboardData.setData('text/html', page)
      e.preventDefault()
      done = true
    }
    document.addEventListener('copy', put)
    try {
      if (document.execCommand('copy') && done) return true
    } finally {
      document.removeEventListener('copy', put)
    }
    return copy(text)
  }
}
