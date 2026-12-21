// QR codes (ISO/IEC 18004), drawn here so that no secret leaves the page: byte mode, error correction level M.

/** Error correction codewords per block, and the number of blocks, for level M of versions 1 to 40. */
const ECC = [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28]
const BLOCKS = [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49]

/** Modules that carry data or error correction, without the patterns. */
function rawModules(v: number) {
  let n = (16 * v + 128) * v + 64
  if (v >= 2) {
    const align = Math.floor(v / 7) + 2
    n -= (25 * align - 10) * align - 55
    if (v >= 7) n -= 36
  }
  return n
}

const dataCodewords = (v: number) => Math.floor(rawModules(v) / 8) - ECC[v]! * BLOCKS[v]!

/** Multiplies in GF(256) with the polynomial 0x11D. */
function mul(x: number, y: number) {
  let z = 0
  for (let i = 7; i >= 0; i--) {
    z = (z << 1) ^ ((z >>> 7) * 0x11d)
    z ^= ((y >>> i) & 1) * x
  }
  return z
}

/** The Reed-Solomon generator polynomial of this degree, without its leading 1. */
function divisor(degree: number) {
  const d = new Array<number>(degree).fill(0)
  d[degree - 1] = 1
  let root = 1
  for (let i = 0; i < degree; i++) {
    for (let j = 0; j < degree; j++) {
      d[j] = mul(d[j]!, root)
      if (j + 1 < degree) d[j] = d[j]! ^ d[j + 1]!
    }
    root = mul(root, 2)
  }
  return d
}

function remainder(data: number[], d: number[]) {
  const r = new Array<number>(d.length).fill(0)
  for (const b of data) {
    const factor = b ^ r.shift()!
    r.push(0)
    d.forEach((c, i) => (r[i] = r[i]! ^ mul(c, factor)))
  }
  return r
}

/** The centers of alignment patterns in each direction. */
function alignments(v: number) {
  if (v === 1) return []
  const n = Math.floor(v / 7) + 2
  const size = v * 4 + 17
  const step = v === 32 ? 26 : Math.ceil((v * 4 + 4) / (n * 2 - 2)) * 2
  const at = [6]
  for (let p = size - 7; at.length < n; p -= step) at.splice(1, 0, p)
  return at
}

const MASKS: ((x: number, y: number) => boolean)[] = [
  (x, y) => (x + y) % 2 === 0,
  (_, y) => y % 2 === 0,
  (x) => x % 3 === 0,
  (x, y) => (x + y) % 3 === 0,
  (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0,
  (x, y) => ((x * y) % 2) + ((x * y) % 3) === 0,
  (x, y) => (((x * y) % 2) + ((x * y) % 3)) % 2 === 0,
  (x, y) => (((x + y) % 2) + ((x * y) % 3)) % 2 === 0,
]

/** The modules of a QR code for the text, as rows of dark (true) and light ones, without the quiet zone around it. `mask` fixes the mask, for comparing with other encoders. */
export function qr(text: string, mask?: number): boolean[][] {
  const bytes = new TextEncoder().encode(text)
  let v = 1
  // Mode, length and data have to fit.
  while (4 + (v < 10 ? 8 : 16) + bytes.length * 8 > dataCodewords(v) * 8) if (++v > 40) throw new Error('Too long for a QR code')
  const capacity = dataCodewords(v) * 8
  const bits: number[] = []
  const put = (value: number, n: number) => { for (let i = n - 1; i >= 0; i--) bits.push((value >>> i) & 1) }
  put(0b0100, 4)
  put(bytes.length, v < 10 ? 8 : 16)
  for (const b of bytes) put(b, 8)
  put(0, Math.min(4, capacity - bits.length))
  put(0, (8 - (bits.length % 8)) % 8)
  for (let pad = 0xec; bits.length < capacity; pad ^= 0xec ^ 0x11) put(pad, 8)
  const data: number[] = []
  for (let i = 0; i < bits.length; i += 8) data.push(bits.slice(i, i + 8).reduce((a, b) => (a << 1) | b, 0))

  // Splits the data into blocks, adds error correction to each, and interleaves them.
  const blocks = BLOCKS[v]!
  const eccLen = ECC[v]!
  const raw = Math.floor(rawModules(v) / 8)
  const short = blocks - (raw % blocks)
  const shortLen = Math.floor(raw / blocks)
  const d = divisor(eccLen)
  const parts: number[][] = []
  for (let i = 0, k = 0; i < blocks; i++) {
    const dat = data.slice(k, (k += shortLen - eccLen + (i < short ? 0 : 1)))
    const ecc = remainder(dat, d)
    // Short blocks get a gap, so that all have the same length.
    if (i < short) dat.push(0)
    parts.push([...dat, ...ecc])
  }
  const words: number[] = []
  for (let i = 0; i < parts[0]!.length; i++) parts.forEach((p, j) => { if (i !== shortLen - eccLen || j >= short) words.push(p[i]!) })

  const size = v * 4 + 17
  const dark = Array.from({ length: size }, () => new Array<boolean>(size).fill(false))
  const fixed = Array.from({ length: size }, () => new Array<boolean>(size).fill(false))
  const set = (x: number, y: number, on: boolean) => { dark[y]![x] = on; fixed[y]![x] = true }

  for (let i = 0; i < size; i++) { set(6, i, i % 2 === 0); set(i, 6, i % 2 === 0) }
  for (const [cx, cy] of [[3, 3], [size - 4, 3], [3, size - 4]] as const) {
    for (let dy = -4; dy <= 4; dy++) for (let dx = -4; dx <= 4; dx++) {
      const x = cx + dx, y = cy + dy
      const dist = Math.max(Math.abs(dx), Math.abs(dy))
      if (x >= 0 && x < size && y >= 0 && y < size) set(x, y, dist !== 2 && dist !== 4)
    }
  }
  const at = alignments(v)
  at.forEach((cx, i) => at.forEach((cy, j) => {
    // Not over the finder patterns.
    if ((i === 0 && j === 0) || (i === 0 && j === at.length - 1) || (i === at.length - 1 && j === 0)) return
    for (let dy = -2; dy <= 2; dy++) for (let dx = -2; dx <= 2; dx++) set(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1)
  }))
  const format = (mask: number) => {
    // Level M is 00.
    const value = mask
    let r = value
    for (let i = 0; i < 10; i++) r = (r << 1) ^ ((r >>> 9) * 0x537)
    const f = ((value << 10) | r) ^ 0x5412
    const bit = (i: number) => ((f >>> i) & 1) === 1
    for (let i = 0; i <= 5; i++) set(8, i, bit(i))
    set(8, 7, bit(6))
    set(8, 8, bit(7))
    set(7, 8, bit(8))
    for (let i = 9; i < 15; i++) set(14 - i, 8, bit(i))
    for (let i = 0; i < 8; i++) set(size - 1 - i, 8, bit(i))
    for (let i = 8; i < 15; i++) set(8, size - 15 + i, bit(i))
    set(8, size - 8, true)
  }
  format(0)
  if (v >= 7) {
    let r = v
    for (let i = 0; i < 12; i++) r = (r << 1) ^ ((r >>> 11) * 0x1f25)
    const f = (v << 12) | r
    for (let i = 0; i < 18; i++) {
      const on = ((f >>> i) & 1) === 1
      const a = size - 11 + (i % 3), b = Math.floor(i / 3)
      set(a, b, on)
      set(b, a, on)
    }
  }

  // The codewords go up and down in columns of two, from the right, around the patterns.
  let i = 0
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5
    for (let vert = 0; vert < size; vert++) for (let j = 0; j < 2; j++) {
      const x = right - j
      const y = ((right + 1) & 2) === 0 ? size - 1 - vert : vert
      if (fixed[y]![x] || i >= words.length * 8) continue
      dark[y]![x] = ((words[i >>> 3]! >>> (7 - (i & 7))) & 1) === 1
      i++
    }
  }

  const flip = (m: number) => { for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) if (!fixed[y]![x] && MASKS[m]!(x, y)) dark[y]![x] = !dark[y]![x] }
  let best = 0, least = Infinity
  for (let m = 0; m < 8; m++) {
    if (mask !== undefined && m !== mask) continue
    flip(m)
    format(m)
    const p = penalty(dark)
    if (p < least) { least = p; best = m }
    flip(m)
  }
  flip(best)
  format(best)
  return dark
}

/** How hard the code is to read, by the four rules of the standard. Lower is better. */
function penalty(dark: boolean[][]) {
  const size = dark.length
  const at = (x: number, y: number, across: boolean) => (across ? dark[y]![x]! : dark[x]![y]!)
  let p = 0
  for (const across of [true, false]) {
    for (let y = 0; y < size; y++) {
      let run = 0
      for (let x = 0; x < size; x++) {
        run = x > 0 && at(x, y, across) === at(x - 1, y, across) ? run + 1 : 1
        if (run === 5) p += 3
        else if (run > 5) p += 1
        // Something that looks like a finder pattern, with 4 light modules before or after it.
        if (x >= 10) {
          const s = Array.from({ length: 11 }, (_, k) => at(x - 10 + k, y, across))
          const core = s[4] && !s[5] && s[6] && s[7] && s[8] && !s[9] && s[10]
          const core2 = s[0] && !s[1] && s[2] && s[3] && s[4] && !s[5] && s[6]
          if (core && !s[0] && !s[1] && !s[2] && !s[3]) p += 40
          if (core2 && !s[7] && !s[8] && !s[9] && !s[10]) p += 40
        }
      }
    }
  }
  let count = 0
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const c = dark[y]![x]!
    if (c) count++
    if (x + 1 < size && y + 1 < size && c === dark[y]![x + 1] && c === dark[y + 1]![x] && c === dark[y + 1]![x + 1]) p += 3
  }
  const total = size * size
  p += (Math.ceil(Math.abs(count * 20 - total * 10) / total) - 1) * 10
  return p
}

/** An SVG path of the dark modules, in a square of the code's size plus a quiet zone of 4 on each side. */
export function qrPath(text: string): { size: number; path: string } {
  const m = qr(text)
  let path = ''
  m.forEach((row, y) => row.forEach((on, x) => { if (on) path += `M${x + 4} ${y + 4}h1v1h-1z` }))
  return { size: m.length + 8, path }
}
