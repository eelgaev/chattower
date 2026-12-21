import { ApiError, stream } from './api'
import { handOver } from './files'
import { wav } from './sound'

/** A recording ends by itself after this many seconds. */
export const LONGEST = 600

export type Recording = {
  /** How loud it is right now, from 0 to 1. */
  level: () => number
  /** Ends it and returns what was recorded. */
  stop: () => Promise<Blob>
  cancel: () => void
}

/** Starts to record. The browser may ask the user first. */
export async function record(): Promise<Recording> {
  // Browsers hide the microphone from pages that came without encryption.
  if (!navigator.mediaDevices) throw new ApiError('mic_secure')
  const sound = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } })
    .catch((e: DOMException) => { throw new ApiError(e.name === 'NotAllowedError' ? 'mic_denied' : 'mic_missing') })
  const context = new AudioContext()
  const meter = context.createAnalyser()
  meter.fftSize = 512
  context.createMediaStreamSource(sound).connect(meter)
  const wave = new Float32Array(meter.fftSize)
  const recorder = new MediaRecorder(sound)
  const parts: Blob[] = []
  recorder.ondataavailable = (e) => parts.push(e.data)
  const ended = new Promise<void>((ok) => { recorder.onstop = () => ok() })
  recorder.start()
  const cancel = () => {
    if (recorder.state !== 'inactive') recorder.stop()
    sound.getTracks().forEach((x) => x.stop())
    if (context.state !== 'closed') void context.close()
  }
  return {
    level: () => {
      meter.getFloatTimeDomainData(wave)
      return Math.min(1, Math.sqrt(wave.reduce((sum, x) => sum + x * x, 0) / wave.length) * 6)
    },
    stop: async () => { cancel(); await ended; return new Blob(parts) },
    cancel,
  }
}

/** Returns the words in a recording. */
export async function words(recorded: Blob, signal: AbortSignal): Promise<string> {
  const sound = (await wav(recorded, LONGEST).catch(() => { throw new ApiError('speech_empty') })).blob
  let text = ''
  await stream('speech', { size: sound.size }, signal, (e) => {
    // If this fails, the answer ends with an error that says more.
    if (e.need) void handOver(e.need.name, sound, signal).catch(() => {})
    if (e.text) text = e.text
  })
  if (!text) throw new ApiError('speech_empty')
  return text
}
