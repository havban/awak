// awak for Teams: awak (on this computer, 127.0.0.1) asks; this does it in
// a pinned Teams tab of its own (not the one you work in) and answers:
// read a Teams page (Activity, a chat, a thread), type into its reply box,
// click something. It sends nothing anywhere else.

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
// A wait that a new token or port cuts short.
let kick = () => {}
const nap = (ms) => new Promise((r) => { kick = r; setTimeout(r, ms) })
const settings = async () => ({ port: 3209, token: '', ...(await chrome.storage.local.get(['port', 'token'])) })
const say = (status, badge = '', color = '#d33') =>
  Promise.all([chrome.storage.local.set({ status, at: Date.now() }), chrome.action.setBadgeText({ text: badge }), chrome.action.setBadgeBackgroundColor({ color })])

// One loop asks awak for the next thing to do (awak holds the request up to
// 20 s). Each turn calls an extension API, which keeps this worker alive;
// an alarm (every 30 s, Chrome's shortest) restarts the loop if Chrome
// stopped the worker anyway.
let looping = false
async function loop() {
  if (looping) return
  looping = true
  try {
    for (;;) {
      const { port, token } = await settings()
      if (!token) {
        await say('Paste the token from awak (Settings → Slack and Teams) in this extension’s options.', '?', '#888')
        await nap(5000)
        continue
      }
      let job
      try {
        const r = await fetch(`http://127.0.0.1:${port}/ext/next`, { headers: { 'X-Awak-Token': token, 'X-Awak-Ext': chrome.runtime.getManifest().version } })
        if (r.status === 401) {
          await say('awak refused the token: paste it again from awak (Settings → Slack and Teams).', '!')
          await nap(10000)
          continue
        }
        job = await r.json()
        await say('Connected to awak.')
      } catch {
        await say(`awak is not running (127.0.0.1:${port}).`, '×')
        await nap(10000)
        continue
      }
      if (!job || !job.id) continue
      // awak has a newer version of this extension on disk (it keeps the
      // folder current): reloading picks it up.
      if (job.kind === 'reload') {
        await fetch(`http://127.0.0.1:${port}/ext/result`, { method: 'POST', headers: { 'X-Awak-Token': token, 'Content-Type': 'application/json' }, body: JSON.stringify({ id: job.id, ok: true }) }).catch(() => {})
        chrome.runtime.reload()
        return
      }
      let result
      try {
        result = await run(job)
      } catch (e) {
        // Its Teams tab went away meanwhile (its window closed): forgotten,
        // and the step done once more in a fresh one.
        if (/No tab with id|No window with id|Tabs cannot be edited/i.test(String(e && e.message))) {
          await chrome.storage.session.remove('tabId')
          try {
            result = await run(job)
          } catch (e2) {
            result = { ok: false, error: String(e2 && e2.message ? e2.message : e2) }
          }
        } else {
          result = { ok: false, error: String(e && e.message ? e.message : e) }
        }
      }
      await fetch(`http://127.0.0.1:${port}/ext/result`, {
        method: 'POST',
        headers: { 'X-Awak-Token': token, 'Content-Type': 'application/json' },
        body: JSON.stringify({ id: job.id, ...result }),
      }).catch(() => {})
    }
  } finally {
    looping = false
  }
}
chrome.alarms.create('wake', { periodInMinutes: 0.5 })
chrome.alarms.onAlarm.addListener(loop)
chrome.runtime.onStartup.addListener(loop)
chrome.runtime.onInstalled.addListener(loop)
chrome.storage.onChanged.addListener((c) => {
  if (c.token || c.port) kick()
  loop()
})
loop()

// awak's own Teams tab: pinned, in the background, kept from being discarded.
async function teamsTab() {
  const { tabId } = await chrome.storage.session.get('tabId')
  if (tabId) {
    try {
      return await chrome.tabs.get(tabId)
    } catch {}
  }
  const t = await chrome.tabs.create({ url: 'https://teams.microsoft.com/v2/', active: false, pinned: true })
  await chrome.tabs.update(t.id, { autoDiscardable: false }).catch(() => {})
  await chrome.storage.session.set({ tabId: t.id })
  return t
}

// A new Teams tab in place of the old one (stuck, or Reconnect).
async function freshTab(url, ownWindow = false) {
  const { tabId } = await chrome.storage.session.get('tabId')
  if (tabId) await chrome.tabs.remove(tabId).catch(() => {})
  let t
  if (ownWindow) {
    // A window of its own, not focused: Chrome slows background tabs down
    // so much that Teams can stall on its loading screen; a shown window is
    // not slowed (keep it open, not minimized).
    const w = await chrome.windows.create({ url: url || 'https://teams.microsoft.com/v2/', focused: false, width: 520, height: 640, type: 'normal' })
    t = w.tabs[0]
  } else {
    t = await chrome.tabs.create({ url: url || 'https://teams.microsoft.com/v2/', active: false, pinned: true })
  }
  await chrome.tabs.update(t.id, { autoDiscardable: false }).catch(() => {})
  await chrome.storage.session.set({ tabId: t.id })
  await navigated(t.id)
  return t
}

// Whether the tab is alone in a window of its own (not a background tab).
async function inOwnWindow(tab) {
  const tabs = await chrome.tabs.query({ windowId: tab.windowId }).catch(() => [])
  return tabs.length === 1
}

// What awak's Teams tab shows, for awak's status line and error messages.
async function status() {
  const { tabId } = await chrome.storage.session.get('tabId')
  const tab = tabId ? await chrome.tabs.get(tabId).catch(() => null) : null
  if (!tab) return { ok: true, tab: 'none' }
  const own = await inOwnWindow(tab)
  const page = await inTab(tab.id, () => {
    const t = document.body ? document.body.innerText : ''
    let auth = false
    for (const st of [localStorage, sessionStorage]) {
      for (let i = 0; i < st.length && !auth; i++) auth = /skype/i.test((st.key(i) || '') + (st.getItem(st.key(i)) || '').slice(0, 300))
    }
    return { url: location.href, title: document.title, visibility: document.visibilityState, splash: /setting things up|loading microsoft teams|getting things ready/i.test(t), textLength: t.length, hook: !!window.__awakChat, hookAuth: !!(window.__awakChat && window.__awakChat.auth), storedAuth: auth }
  }, [], 'MAIN').catch((e) => ({ error: String(e && e.message ? e.message : e) }))
  return { ok: true, tab: own ? 'own window' : 'tab', discarded: !!tab.discarded, status: tab.status, ...page }
}

// Teams' loading screen ("We're setting things up for you…"): not Teams yet.
const SPLASH = /setting things up|loading microsoft teams|getting things ready|we're getting you signed in/i
async function loaded(tabId) {
  const p = (await inTab(tabId, pageText, [true]).catch(() => null)) || { text: '' }
  return !SPLASH.test(p.text) && p.text.trim().length > 300
}

// After a navigation or reload: until the new page is in (a check right
// away would still see the old one).
async function navigated(tabId) {
  await sleep(500)
  const until = Date.now() + 30000
  while (Date.now() < until) {
    const t = await chrome.tabs.get(tabId).catch(() => null)
    if (!t || t.status === 'complete') return
    await sleep(300)
  }
}

// Waits until Teams has loaded (not its loading screen), up to `secs`.
async function waitLoaded(tabId, secs) {
  const until = Date.now() + secs * 1000
  for (;;) {
    if (await loaded(tabId)) return true
    if (Date.now() > until) return false
    await sleep(1000)
  }
}

// Teams' origins: where it starts, and where it moves to.
const TEAMS_ORIGINS = ['https://teams.microsoft.com', 'https://teams.cloud.microsoft', 'https://teams.live.com']

// The Teams page kept active and focused as far as Chrome knows, so it is
// not slowed down or frozen like a hidden window (which can stall Teams on
// its loading screen).
async function wake(tabId) {
  await withDebugger(tabId, async (send) => {
    await send('Page.enable').catch(() => {})
    await send('Page.setWebLifecycleState', { state: 'active' }).catch(() => {})
    await send('Emulation.setFocusEmulationEnabled', { enabled: true }).catch(() => {})
  }).catch(() => {})
}

// Teams' own cache and service worker cleared: the known cure for a
// loading screen that never ends. Its sign-in (cookies, local storage)
// stays, so it does not ask to sign in again.
async function clearTeamsCache(tabId) {
  const tab = await chrome.tabs.get(tabId).catch(() => null)
  const here = tab && tab.url ? [new URL(tab.url).origin] : []
  await withDebugger(tabId, async (send) => {
    for (const origin of new Set([...here, ...TEAMS_ORIGINS])) {
      await send('Storage.clearDataForOrigin', { origin, storageTypes: 'service_workers,cache_storage' }).catch(() => {})
    }
  }).catch(() => {})
}

async function reloaded(tabId) {
  await chrome.tabs.reload(tabId, { bypassCache: true })
  await navigated(tabId)
  await wake(tabId)
}

// Teams stuck on its loading screen, step by step: kept active in a window
// of its own and reloaded; its cache and service worker cleared; a new
// window; that window shown if it was minimized. Throws if Teams is still
// stuck after all of them.
async function healthy(tab, url) {
  if (await waitLoaded(tab.id, 15)) return tab
  // A background tab: into a window of its own (not slowed down).
  if (!(await inOwnWindow(tab))) {
    await say('Teams was stuck loading in a background tab: moving it to a window of its own.')
    await chrome.windows.create({ tabId: tab.id, focused: false, width: 520, height: 640, type: 'normal' }).catch(() => {})
  } else {
    await say('Teams was stuck loading: reloading it.')
  }
  await wake(tab.id)
  await reloaded(tab.id)
  if (await waitLoaded(tab.id, 45)) return tab
  await say('Teams was still stuck: clearing its cache (you stay signed in) and reloading.')
  await clearTeamsCache(tab.id)
  await reloaded(tab.id)
  if (await waitLoaded(tab.id, 60)) return tab
  await say('Teams was still stuck: a new Teams window.')
  const t = await freshTab(url, true)
  await wake(t.id)
  if (await waitLoaded(t.id, 60)) return t
  // Minimized: Chrome barely runs it. Shown again (not brought to front).
  const w = await chrome.windows.get(t.windowId).catch(() => null)
  if (w && w.state === 'minimized') {
    await say('Teams\'s window was minimized: showing it again.')
    await chrome.windows.update(t.windowId, { state: 'normal' }).catch(() => {})
    if (await waitLoaded(t.id, 45)) return t
  }
  const s = await status()
  throw new Error(`Teams does not finish loading in awak's Teams window (${s.splash ? 'still on "We\'re setting things up for you"' : `at ${s.url || 'nothing'}`}), even after reloading it, clearing its cache and opening a new window. Look at that window in Chrome: sign in to Teams there if it asks, and keep it open (not minimized); then press Reconnect Teams in awak.`)
}

// As Claude in Chrome works: Chrome's DevTools protocol on awak's Teams
// tab, with real input events (an editor cannot tell them from a person's,
// even in a background tab) and buttons found by their accessible names.
// It stays attached while there is work (Chrome shows its "debugging" bar
// then) and lets go IDLE after the last step.
const IDLE = 90000
let attached = null // { tabId, timer }
chrome.debugger.onDetach.addListener((source) => {
  if (attached && source.tabId === attached.tabId) {
    clearTimeout(attached.timer)
    attached = null
  }
})
async function withDebugger(tabId, fn) {
  const target = { tabId }
  if (!attached || attached.tabId !== tabId) {
    if (attached) await chrome.debugger.detach({ tabId: attached.tabId }).catch(() => {})
    await chrome.debugger.attach(target, '1.3')
    attached = { tabId, timer: 0 }
  }
  clearTimeout(attached.timer)
  attached.timer = setTimeout(() => {
    chrome.debugger.detach(target).catch(() => {})
    attached = null
  }, IDLE)
  const send = (method, params = {}) => chrome.debugger.sendCommand(target, method, params)
  return await fn(send)
}

// A real click at the middle of an element found by its accessible name.
async function realClick(tabId, name) {
  return withDebugger(tabId, async (send) => {
    await send('DOM.enable')
    await send('Accessibility.enable')
    const doc = await send('DOM.getDocument', { depth: 0 })
    let nodes = []
    for (const role of ['button', 'tab', 'menuitem', 'link', 'treeitem', 'option', 'listitem']) {
      const r = await send('Accessibility.queryAXTree', { backendNodeId: doc.root.backendNodeId, accessibleName: name, role }).catch(() => ({ nodes: [] }))
      nodes = nodes.concat(r.nodes || [])
      if (nodes.length) break
    }
    const node = nodes.find((n) => n.backendDOMNodeId)
    if (!node) return { ok: false, error: `nothing to click named "${name}"` }
    await send('DOM.scrollIntoViewIfNeeded', { backendNodeId: node.backendDOMNodeId }).catch(() => {})
    const box = await send('DOM.getBoxModel', { backendNodeId: node.backendDOMNodeId })
    const q = box.model.content
    const x = (q[0] + q[2] + q[4] + q[6]) / 4
    const y = (q[1] + q[3] + q[5] + q[7]) / 4
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
      await send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 })
    }
    return { ok: true, how: 'real click' }
  })
}

// Real keystrokes into the reply box (focused in the page first); new lines
// as Shift+Enter. Then, if asked, Enter or the Send button.
async function realType(tabId, text, send) {
  return withDebugger(tabId, async (cdp) => {
    await cdp('Runtime.evaluate', {
      expression: `(() => { let b = document.activeElement; const ed = (e) => e && (e.isContentEditable || /^(INPUT|TEXTAREA)$/.test(e.tagName)); if (!ed(b)) { b = [...document.querySelectorAll('[contenteditable="true"][role="textbox"], [contenteditable="true"]')].filter((e) => e.offsetParent !== null).pop() } if (b) b.focus(); return !!b })()`,
      returnByValue: true,
    })
    const lines = text.split('\n')
    for (let i = 0; i < lines.length; i++) {
      if (i) {
        await cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, modifiers: 8 })
        await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, modifiers: 8 })
      }
      if (lines[i]) await cdp('Input.insertText', { text: lines[i] })
    }
    if (send) {
      await new Promise((r) => setTimeout(r, 300))
      const clicked = await cdp('Runtime.evaluate', {
        expression: `(() => { const b = document.querySelector('[data-tid="newMessageCommands-send"], button[aria-label^="Send" i], button[title^="Send" i]'); if (b) b.click(); return !!b })()`,
        returnByValue: true,
      })
      if (!clicked.result || clicked.result.value !== true) {
        await cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' })
        await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 })
      }
    }
    return { ok: true, how: 'real keystrokes' }
  })
}

// A picture of awak's Teams tab (shown or not), as a PNG in base64.
async function screenshot(tabId) {
  return withDebugger(tabId, async (send) => {
    const r = await send('Page.captureScreenshot', { format: 'png' })
    return { ok: true, png: r.data }
  })
}

async function inTab(tabId, func, args = [], world = 'ISOLATED') {
  const [r] = await chrome.scripting.executeScript({ target: { tabId }, func, args, world })
  return r ? r.result : undefined
}

// The page's text: the main part, or all of it (Activity is in a side list).
function pageText(all) {
  const m = all ? document.body : document.querySelector('[role="main"]') || document.body
  return { title: document.title, url: location.href, text: m ? m.innerText : '' }
}

// Waits until Teams has drawn something of its own (its splash has little
// text), or `wait` seconds.
async function settled(tabId, all, wait) {
  const start = Date.now()
  let last = ''
  let same = 0
  for (;;) {
    await sleep(1000)
    const p = (await inTab(tabId, pageText, [all])) || { text: '' }
    const enough = p.text.trim().length > 300
    same = p.text === last && enough ? same + 1 : 0
    last = p.text
    if (same >= 2 || Date.now() - start > wait * 1000) return p
  }
}

// Where a Teams link posts: a channel post's thread, or a chat. Links look
// like /l/message/<conversation>/<message>?…&parentMessageId=<root>.
function target(link) {
  let u
  try {
    u = new URL(link)
  } catch {
    return null
  }
  // A channel's link: a new post in that channel.
  const ch = u.pathname.match(/\/l\/channel\/([^/]+)/)
  if (ch) return { kind: 'channel', conversation: decodeURIComponent(ch[1]) }
  const m = u.pathname.match(/\/l\/(?:message|chat)\/([^/]+)(?:\/([^/?]+))?/)
  if (!m) return null
  const conv = decodeURIComponent(m[1])
  const msg = m[2] && /^\d+$/.test(m[2]) ? m[2] : ''
  const root = u.searchParams.get('parentMessageId') || msg
  // Channels: @thread.tacv2 / @thread.skype; a reply goes under its root.
  if (/@thread\.(tacv2|skype)$/i.test(conv) && root && root !== '0') return { kind: 'thread', conversation: `${conv};messageid=${root}` }
  return { kind: 'chat', conversation: conv }
}

// In the Teams page: Teams' own message service, signed in the way Teams
// is (seen by hook.js, else found in the page's storage). One function (it
// runs in the page, on its own): op "post" posts `text` to `conversation`,
// returning {ok, id}; op "activity" reads the activity feed, returning
// {ok, text}: one line per item, ending with the message's real link.
async function chatsvc(op, conversation, text) {
  const seen = window.__awakChat || {}
  let auth = seen.auth || ''
  let bases = seen.base ? [seen.base] : []
  for (const st of [localStorage, sessionStorage]) {
    for (let i = 0; i < st.length; i++) {
      const k = st.key(i) || ''
      const v = st.getItem(k) || ''
      if (!auth && /skype/i.test(k + v.slice(0, 200))) {
        const t = v.match(/"skypeToken"\s*:\s*"([^"]+)"/i) || v.match(/"skypetoken"\s*:\s*"([^"]+)"/i) || v.match(/^(eyJ[\w-]+\.[\w-]+\.[\w-]+)$/)
        if (t) auth = `skypetoken=${t[1]}`
      }
      for (const b of v.match(/https:\/\/[^"\s]+\/api\/chatsvc\/[a-z0-9-]+|https:\/\/[a-z0-9-]+\.ng\.msg\.teams\.microsoft\.com/gi) || []) if (!bases.includes(b)) bases.push(b)
    }
  }
  if (!auth) return { ok: false, error: 'no Teams sign-in found in the page' }
  if (!bases.length) bases = ['amer', 'emea', 'apac'].map((r) => `${location.origin}/api/chatsvc/${r}`)
  const headers = { 'content-type': 'application/json', authentication: auth.startsWith('skypetoken=') ? auth : `skypetoken=${auth}` }
  let last = ''
  for (const base of bases) {
    try {
      if (op === 'activity') {
        const r = await fetch(`${base}/v1/users/ME/conversations/48%3Anotifications/messages?view=msnp24Equivalent&pageSize=40`, { credentials: 'include', headers })
        if (!r.ok) {
          last = `${base}: HTTP ${r.status}`
          if (r.status === 401 || r.status === 403) break
          continue
        }
        const j = await r.json()
        const strip = (h) => String(h || '').replace(/<[^>]+>/g, ' ').replace(/&nbsp;/g, ' ').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&').replace(/\s+/g, ' ').trim()
        const lines = []
        for (const m of j.messages || []) {
          let a = (m.properties && m.properties.activity) || null
          if (typeof a === 'string') {
            try {
              a = JSON.parse(a)
            } catch {
              a = null
            }
          }
          if (!a || !a.sourceThreadId) continue
          const msg = a.sourceMessageId || a.sourceReplyChainId || ''
          const root = a.sourceReplyChainId || msg
          const link = msg ? `https://teams.microsoft.com/l/message/${encodeURIComponent(a.sourceThreadId)}/${msg}?parentMessageId=${root}` : `https://teams.microsoft.com/l/chat/${encodeURIComponent(a.sourceThreadId)}/0`
          const who = a.sourceUserImDisplayName || ''
          const where = a.sourceThreadTopic || a.sourceThreadRosterNonBotMemberCount ? (a.sourceThreadTopic || '') : ''
          const kind = [a.activityType, a.activitySubtype].filter(Boolean).join('/')
          lines.push(`${a.activityTimestamp || m.originalarrivaltime || ''} ${who} (${kind})${where ? ` in ${where}` : ''}: ${strip(a.messagePreview || m.content).slice(0, 300)} — link: ${link}`)
        }
        return { ok: true, text: lines.join('\n') }
      }
      const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
      const content = text.split('\n').map((l) => `<p>${esc(l) || '&nbsp;'}</p>`).join('')
      const body = JSON.stringify({ content, messagetype: 'RichText/Html', contenttype: 'text', clientmessageid: String(Date.now()) + String(Math.floor(Math.random() * 1000)), imdisplayname: '' })
      const r = await fetch(`${base}/v1/users/ME/conversations/${encodeURIComponent(conversation)}/messages`, { method: 'POST', credentials: 'include', headers, body })
      if (r.ok) {
        const j = await r.json().catch(() => ({}))
        return { ok: true, id: j.OriginalArrivalTime || j.id || '' }
      }
      last = `${base}: HTTP ${r.status}`
      if (r.status === 401 || r.status === 403) break
    } catch (e) {
      last = `${base}: ${e && e.message ? e.message : e}`
    }
  }
  return { ok: false, error: last || 'Teams did not take it' }
}

async function run(job) {
  let tab = await teamsTab()
  if (job.kind === 'status') return await status()
  if (job.kind === 'reset') {
    // A window of its own from the start (a pinned background tab can stall).
    tab = await freshTab('https://teams.microsoft.com/v2/', true)
    tab = await healthy(tab, 'https://teams.microsoft.com/v2/')
    return { ok: true, ...(await settled(tab.id, false, 5)) }
  }
  if (job.kind === 'read') {
    // Go there (unless there already), and for Activity open it. Teams
    // moves its home to another address (teams.cloud.microsoft): for the
    // home, any Teams page will do; reloading it each look would be slow.
    const home = (u) => /^https:\/\/[^/]+\/(v2\/?)?(\?.*)?$/.test(u)
    const teams = (u) => /^https:\/\/(teams\.microsoft\.com|teams\.cloud\.microsoft|teams\.live\.com)\//.test(u || '')
    const there = (tab.url || '').startsWith(job.url) || (home(job.url) && teams(tab.url) && !/login|oauth/i.test(tab.url))
    if (job.url && !there) {
      await chrome.tabs.update(tab.id, { url: job.url })
      await navigated(tab.id)
    }
    await waitLoaded(tab.id, 30)
    tab = await healthy(tab, job.url || tab.url)
    // The activity feed from Teams' message service: each item with its
    // real link (the page shows none). The page only if that fails.
    if (job.activity) {
      const a = await inTab(tab.id, chatsvc, ['activity', '', ''], 'MAIN').catch(() => null)
      if (a && a.ok && a.text) return { ok: true, title: 'Activity', url: job.url || tab.url, text: `Activity (from Teams' message service)\n${a.text}` }
    }
    await settled(tab.id, false, 45)
    if (job.activity) {
      await inTab(tab.id, () => {
        const a = document.querySelector('[aria-label^="Activity"]')
        if (a) a.click()
        return !!a
      })
    }
    const p = await settled(tab.id, !!job.activity, 20)
    return { ok: true, ...p }
  }
  if (job.kind === 'type') {
    tab = await healthy(tab, tab.url)
    // Real keystrokes first (as Claude in Chrome); the page's own ways only
    // if Chrome does not let the extension attach (DevTools open there, or
    // its bar dismissed).
    let real = null
    if (job.text) {
      real = await realType(tab.id, job.text, false).catch(() => null)
    }
    // In the page's own world: Teams' editor then sees a paste as its own.
    const r = await inTab(
      tab.id,
      async (text, send) => {
        // The reply box: what has focus, else the last visible editor.
        let box = document.activeElement
        const editable = (e) => e && (e.isContentEditable || /^(INPUT|TEXTAREA)$/.test(e.tagName))
        if (!editable(box)) {
          const all = [...document.querySelectorAll('[contenteditable="true"][role="textbox"], [data-tid="ckeditor"] [contenteditable="true"], [contenteditable="true"]')]
          box = all.filter((e) => e.offsetParent !== null).pop()
        }
        if (!box) return { ok: false, error: 'no reply box: click Reply first (browser_click)' }
        const bit = (text.split('\n').map((l) => l.trim()).find((l) => l) || '').slice(0, 40)
        const has = () => !bit || (box.innerText || box.value || '').includes(bit)
        // A background tab gets no keyboard focus, so typing may not reach
        // the editor: each way is tried until the text is in the box.
        const caret = () => {
          box.focus()
          const range = document.createRange()
          range.selectNodeContents(box)
          range.collapse(false)
          const sel = getSelection()
          sel.removeAllRanges()
          sel.addRange(range)
        }
        const ways = [
          () => text.split('\n').forEach((line, i) => {
            if (i) document.execCommand('insertLineBreak')
            if (line) document.execCommand('insertText', false, line)
          }),
          () => {
            const dt = new DataTransfer()
            dt.setData('text/plain', text)
            box.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true }))
          },
          () => box.dispatchEvent(new InputEvent('beforeinput', { inputType: 'insertText', data: text, bubbles: true, cancelable: true })),
        ]
        for (const way of ways) {
          if (has()) break
          caret()
          way()
          await new Promise((r) => setTimeout(r, 400))
        }
        if (!has()) return { ok: false, fallback: true, error: "could not put the text into Teams' reply box; nothing was sent" }
        if (send) {
          const b = document.querySelector('[data-tid="newMessageCommands-send"], button[aria-label^="Send" i], button[title^="Send" i]')
          if (!b) return { ok: false, error: 'typed, but no Send button found; nothing was sent' }
          b.click()
        }
        return { ok: true }
      },
      [job.text || '', !!job.send],
      'MAIN',
    )
    // Neither reached the editor: real keystrokes once more (the box may have
    // needed the page's focus first).
    let r2 = r
    if (r && r.fallback && real) {
      await say('Typing did not reach Teams\' editor: using real keystrokes.')
      r2 = await realType(tab.id, job.text || '', !!job.send).catch((e) => ({ ok: false, error: `real keystrokes failed too: ${e && e.message ? e.message : e}` }))
    }
    const p = await settled(tab.id, false, 4)
    if (r2 && r2.ok && job.send) {
      // Sent: it must show in the chat, else say so (and not to send again).
      const line = (job.text || '').split('\n').map((l) => l.trim()).find((l) => l.length > 0) || ''
      const bit = line.slice(0, 40)
      // In the chat, and no longer in the reply box (unsent text stays there).
      const shows = (bit) => {
        const boxes = [...document.querySelectorAll('[contenteditable="true"]')]
        if (boxes.some((b) => b.innerText.includes(bit))) return false
        return document.body.innerText.includes(bit)
      }
      for (let i = 0; i < 8 && bit; i++) {
        if (await inTab(tab.id, shows, [bit])) return { ok: true, ...p }
        await sleep(1000)
      }
      // Still in the box: Send did nothing. A real Enter, as a person would.
      await say('Send did not go: pressing Enter for real.')
      await withDebugger(tab.id, async (cdp) => {
        await cdp('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13, text: '\r' })
        await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Enter', code: 'Enter', windowsVirtualKeyCode: 13 })
      }).catch(() => {})
      for (let i = 0; i < 6 && bit; i++) {
        if (await inTab(tab.id, shows, [bit])) return { ok: true, ...p }
        await sleep(1000)
      }
      if (bit) return { ok: false, error: 'Send was clicked, but the message does not show in the chat. Do not send it again: read the chat (browser_open) to see whether it arrived, and tell the user if it did not.' }
    }
    return { ...(r2 || { ok: false, error: 'the Teams tab did not answer' }), ...p }
  }
  if (job.kind === 'post') {
    // One call to Teams' message service from inside the Teams page, as
    // Teams posts; if that does not work, the page as a person would.
    const where = target(job.link || '')
    if (where && !job.ui) {
      tab = await healthy(tab, tab.url)
      const r = await inTab(tab.id, chatsvc, ['post', where.conversation, job.text || ''], 'MAIN')
      if (r && r.ok) return { ok: true, how: 'direct', title: '', url: job.link, text: `Posted ${where.kind === 'thread' ? 'in the thread' : where.kind === 'channel' ? 'as a new post in the channel' : 'in the chat'} (message ${r.id || ''}).` }
      await say(`Direct post did not work (${(r && r.error) || 'no answer'}); typing it instead.`)
    }
    await run({ kind: 'read', url: job.link })
    if (!where || where.kind === 'thread') await run({ kind: 'click', target: 'Reply' }).catch(() => {})
    if (where && where.kind === 'channel') {
      for (const t of ['Start a post', 'New post', 'Post in channel', 'New conversation']) {
        const r = await run({ kind: 'click', target: t }).catch(() => null)
        if (r && r.ok) break
      }
    }
    const typed = await run({ kind: 'type', text: job.text || '', send: true })
    return { ...typed, how: 'typed' }
  }
  if (job.kind === 'attach') {
    tab = await healthy(tab, tab.url)
    // A file into the open reply box: Teams' own file input, else as a
    // paste, else dropped on the box; then it must show as attached.
    const r = await inTab(
      tab.id,
      async (name, mime, b64) => {
        const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0))
        const file = new File([bytes], name, { type: mime })
        const shown = () => {
          const boxes = [...document.querySelectorAll('[contenteditable="true"]')]
          const area = boxes.length ? boxes[boxes.length - 1].closest('form, [role="group"], [data-tid*="compose" i], [data-tid*="message" i]') || document.body : document.body
          return area.innerText.includes(name) || document.body.innerText.includes(name)
        }
        const before = document.body.innerText.split(name).length
        const added = () => document.body.innerText.split(name).length > before
        const dt = () => {
          const d = new DataTransfer()
          d.items.add(file)
          return d
        }
        const boxes = [...document.querySelectorAll('[contenteditable="true"][role="textbox"], [contenteditable="true"]')].filter((e) => e.offsetParent !== null)
        const box = boxes.pop()
        const inputs = [...document.querySelectorAll('input[type="file"]')]
        const ways = [
          () => {
            const input = inputs.pop()
            if (!input) return
            input.files = dt().files
            input.dispatchEvent(new Event('input', { bubbles: true }))
            input.dispatchEvent(new Event('change', { bubbles: true }))
          },
          () => box && box.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt(), bubbles: true, cancelable: true })),
          () => {
            if (!box) return
            const d = dt()
            for (const t of ['dragenter', 'dragover', 'drop']) box.dispatchEvent(new DragEvent(t, { dataTransfer: d, bubbles: true, cancelable: true }))
          },
        ]
        for (const way of ways) {
          way()
          for (let i = 0; i < 10; i++) {
            await new Promise((r) => setTimeout(r, 500))
            if (added() && shown()) return { ok: true }
          }
        }
        return { ok: false, error: `could not attach ${name}: Teams did not take it (click Reply first, so the reply box is open)` }
      },
      [job.name, job.mime || 'application/octet-stream', job.data],
      'MAIN',
    )
    const p = await settled(tab.id, false, 3)
    return { ...(r || { ok: false, error: 'the Teams tab did not answer' }), ...p }
  }
  if (job.kind === 'click') {
    tab = await healthy(tab, tab.url)
    // A real click on the element with that accessible name first (as
    // Claude in Chrome); the page's own search and click if that fails.
    const real = await realClick(tab.id, job.target || '').catch(() => null)
    if (real && real.ok) return { ...real, ...(await settled(tab.id, false, 6)) }
    const r = await inTab(
      tab.id,
      (what) => {
        const want = what.trim().toLowerCase()
        const all = [...document.querySelectorAll('button, a, [role="button"], [role="tab"], [role="treeitem"], [role="menuitem"], [role="option"], [role="listitem"]')]
        const named = (e) => ((e.getAttribute('aria-label') || '') + ' ' + (e.innerText || '')).trim().toLowerCase()
        const hit = all.find((e) => named(e) === want) || all.find((e) => named(e).includes(want))
        if (!hit) return { ok: false, error: `nothing to click named "${what}"` }
        hit.scrollIntoView({ block: 'center' })
        hit.click()
        return { ok: true }
      },
      [job.target || ''],
    )
    const r2 = r
    const p = await settled(tab.id, false, 6)
    return { ...(r2 || { ok: false, error: 'the Teams tab did not answer' }), ...p }
  }
  if (job.kind === 'screenshot') {
    return await screenshot(tab.id)
  }
  return { ok: false, error: `unknown job ${job.kind}` }
}
