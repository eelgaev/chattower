// Looks for a pattern in files. It runs apart from the page, because some patterns take for ever; then the page ends it.

export type Job = { pattern: string; files: { path: string; text: string }[]; /** Lines in all. */ most: number }
export type Found = { path: string; lines: [number: number, text: string][] }[]

onmessage = ({ data: { pattern, files, most } }: MessageEvent<Job>) => {
  const is = new RegExp(pattern, 'iu')
  const found: Found = []
  let left = most
  for (const { path, text } of files) {
    const lines: [number, string][] = []
    const all = text.split('\n')
    for (let i = 0; i < all.length && left > 0; i++) if (is.test(all[i]!)) { lines.push([i + 1, all[i]!.trimEnd().slice(0, 240)]); left-- }
    if (lines.length) found.push({ path, lines })
  }
  postMessage(found)
}
