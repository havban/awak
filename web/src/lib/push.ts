// Push notifications on this device (iPad and iPhone: only in the app
// added to the Home Screen, over HTTPS).

import { api, s } from './store.svelte'

function key(b64: string): Uint8Array {
  const pad = '='.repeat((4 - (b64.length % 4)) % 4)
  const raw = atob((b64 + pad).replace(/-/g, '+').replace(/_/g, '/'))
  return Uint8Array.from(raw, (c) => c.charCodeAt(0))
}

export const isIOS = () => /iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1)
export const standalone = () => matchMedia('(display-mode: standalone)').matches || (navigator as any).standalone === true

/** Why push cannot be turned on here, or '' if it can. */
export function blocker(): string {
  if (!window.isSecureContext)
    return 'Notifications need awak to be opened over HTTPS (for example with tailscale serve). See the README.'
  if (isIOS() && !standalone())
    return 'On iPad and iPhone, add awak to the Home Screen first (Share → Add to Home Screen) and open it from there.'
  if (!('serviceWorker' in navigator) || !('PushManager' in window)) return 'This browser does not support push notifications.'
  return ''
}

export async function current(): Promise<PushSubscription | null> {
  if (blocker()) return null
  const reg = await navigator.serviceWorker.ready
  return reg.pushManager.getSubscription()
}

export async function enable(): Promise<void> {
  const perm = await Notification.requestPermission()
  if (perm !== 'granted') throw new Error('Notifications are blocked. Allow them for awak in Settings.')
  const reg = await navigator.serviceWorker.ready
  let sub = await reg.pushManager.getSubscription()
  if (!sub) sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key(s.pushKey) as BufferSource })
  await api('POST', '/api/push', sub.toJSON())
}

export async function disable(): Promise<void> {
  const sub = await current()
  if (!sub) return
  await api('DELETE', '/api/push', { endpoint: sub.endpoint }).catch(() => {})
  await sub.unsubscribe()
}
