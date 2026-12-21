import { ApiError, call } from './api'

// Passkeys (WebAuthn). The server sends and takes bytes as base64url without padding.

export function toB64url(bytes: ArrayBuffer | ArrayBufferView): string {
  const b = bytes instanceof ArrayBuffer ? new Uint8Array(bytes) : new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  let s = ''
  for (const c of b) s += String.fromCharCode(c)
  return btoa(s).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '')
}

export function fromB64url(text: string): ArrayBuffer {
  const s = atob(text.replaceAll('-', '+').replaceAll('_', '/') + '='.repeat((4 - (text.length % 4)) % 4))
  const b = new Uint8Array(s.length)
  for (let i = 0; i < s.length; i++) b[i] = s.charCodeAt(i)
  return b.buffer
}

/** The browser can use passkeys. Browsers only offer them over HTTPS, or on localhost. */
export const canPasskey = () => typeof window.PublicKeyCredential === 'function' && !!navigator.credentials

type Ids = { id: string }[] | undefined
const ids = (list: Ids) => list?.map((c) => ({ ...c, id: fromB64url(c.id) }))

/** What the browser says when a passkey was used. */
export type Assertion = { id: string; clientDataJSON: string; authenticatorData: string; signature: string; userHandle: string | null }

/** A failure of the browser as an error of the app. `null` when the person cancelled, which needs no message. */
function failed(e: unknown): null {
  const name = e instanceof DOMException ? e.name : ''
  if (name === 'NotAllowedError' || name === 'AbortError') return null
  if (name === 'InvalidStateError') throw new ApiError('passkey_here')
  if (name === 'SecurityError') throw new ApiError('passkey_secure')
  throw new ApiError('passkey_failed', e instanceof Error ? e.message : undefined)
}

/** Asks for a passkey with the options of the server. `null` if the person cancelled. */
export async function askPasskey(publicKey: Record<string, unknown> & { challenge: string; allowCredentials?: Ids }): Promise<Assertion | null> {
  let c: Credential | null
  try {
    c = await navigator.credentials.get({ publicKey: { ...publicKey, challenge: fromB64url(publicKey.challenge), allowCredentials: ids(publicKey.allowCredentials) } as PublicKeyCredentialRequestOptions })
  } catch (e) {
    return failed(e)
  }
  if (!c) return null
  const p = c as PublicKeyCredential
  const r = p.response as AuthenticatorAssertionResponse
  return { id: toB64url(p.rawId), clientDataJSON: toB64url(r.clientDataJSON), authenticatorData: toB64url(r.authenticatorData), signature: toB64url(r.signature), userHandle: r.userHandle ? toB64url(r.userHandle) : null }
}

/** Makes a new passkey with the options of the server. `null` if the person cancelled. */
export async function makePasskey(publicKey: Record<string, unknown> & { challenge: string; user: { id: string }; excludeCredentials?: Ids }): Promise<{ clientDataJSON: string; attestationObject: string } | null> {
  let c: Credential | null
  try {
    c = await navigator.credentials.create({ publicKey: { ...publicKey, challenge: fromB64url(publicKey.challenge), user: { ...publicKey.user, id: fromB64url(publicKey.user.id) }, excludeCredentials: ids(publicKey.excludeCredentials) } as PublicKeyCredentialCreationOptions })
  } catch (e) {
    return failed(e)
  }
  if (!c) return null
  const r = (c as PublicKeyCredential).response as AuthenticatorAttestationResponse
  return { clientDataJSON: toB64url(r.clientDataJSON), attestationObject: toB64url(r.attestationObject) }
}

type Options<T> = { publicKey: T }
/** Asks the server for a challenge, and lets the person use a passkey for it. */
export async function passkeyFor(path: string, body: unknown) {
  const { publicKey } = await call<Options<Parameters<typeof askPasskey>[0]>>('POST', path, body)
  return askPasskey(publicKey)
}
