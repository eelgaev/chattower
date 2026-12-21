/** What models listen to: 16,000 samples a second. */
const RATE = 16_000

/** Turns any sound that the browser can play into WAV, which every server can read. What comes after `longest` seconds is left out. */
export async function wav(recorded: Blob, longest: number): Promise<{ blob: Blob; seconds: number }> {
  const sound = await new OfflineAudioContext(1, 1, RATE).decodeAudioData(await recorded.arrayBuffer())
  const channels = Array.from({ length: sound.numberOfChannels }, (_, i) => sound.getChannelData(i))
  const length = Math.min(sound.length, longest * RATE)
  const out = new DataView(new ArrayBuffer(44 + length * 2))
  const text = (at: number, s: string) => [...s].forEach((c, i) => out.setUint8(at + i, c.charCodeAt(0)))
  text(0, 'RIFF'); out.setUint32(4, 36 + length * 2, true); text(8, 'WAVEfmt ')
  out.setUint32(16, 16, true); out.setUint16(20, 1, true); out.setUint16(22, 1, true)
  out.setUint32(24, RATE, true); out.setUint32(28, RATE * 2, true); out.setUint16(32, 2, true); out.setUint16(34, 16, true)
  text(36, 'data'); out.setUint32(40, length * 2, true)
  for (let i = 0; i < length; i++) {
    const x = channels.reduce((sum, c) => sum + c[i]!, 0) / channels.length
    out.setInt16(44 + i * 2, Math.max(-1, Math.min(1, x)) * 32767, true)
  }
  return { blob: new Blob([out], { type: 'audio/wav' }), seconds: sound.duration }
}

/** How long a sound or video is, and the sides of a video. Empty if this browser can't play it. */
export function measure(file: Blob, kind: 'audio' | 'video'): Promise<{ seconds?: number; width?: number; height?: number }> {
  const player = document.createElement(kind)
  const url = URL.createObjectURL(file)
  return new Promise<{ seconds?: number; width?: number; height?: number }>((done) => {
    const timer = setTimeout(() => done({}), 5000)
    player.onerror = () => { clearTimeout(timer); done({}) }
    player.onloadedmetadata = () => {
      clearTimeout(timer)
      // What browsers record themselves often doesn't say how long it is.
      const seconds = Number.isFinite(player.duration) ? Math.ceil(player.duration) : undefined
      done(player instanceof HTMLVideoElement && player.videoWidth ? { seconds, width: player.videoWidth, height: player.videoHeight } : { seconds })
    }
    player.preload = 'metadata'
    player.src = url
  }).finally(() => { player.removeAttribute('src'); player.load(); URL.revokeObjectURL(url) })
}
