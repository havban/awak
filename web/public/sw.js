// Service worker: shows push notifications from awak and opens the right
// workspace when one is tapped. No offline caching: awak needs the server.

self.addEventListener('install', () => self.skipWaiting())
self.addEventListener('activate', (e) => e.waitUntil(self.clients.claim()))

self.addEventListener('push', (e) => {
  let m = { title: 'awak', body: '', ws: null }
  try {
    m = { ...m, ...e.data.json() }
  } catch {
    if (e.data) m.body = e.data.text()
  }
  e.waitUntil(
    self.registration.showNotification(m.title, {
      body: m.body,
      tag: m.ws || undefined,
      icon: '/icon-192.png',
      badge: '/icon-192.png',
      data: { ws: m.ws },
    }),
  )
})

self.addEventListener('notificationclick', (e) => {
  e.notification.close()
  const ws = e.notification.data && e.notification.data.ws
  e.waitUntil(
    (async () => {
      const all = await self.clients.matchAll({ type: 'window', includeUncontrolled: true })
      for (const c of all) {
        if ('focus' in c) {
          await c.focus()
          if (ws) c.postMessage({ open: ws })
          return
        }
      }
      await self.clients.openWindow(ws ? `/?ws=${encodeURIComponent(ws)}` : '/')
    })(),
  )
})
