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
  const page = await inTab(tab.id, (splash) => {
    const t = document.body ? document.body.innerText : ''
    let auth = false
    let bearer = false
    for (const st of [localStorage, sessionStorage]) {
      for (let i = 0; i < st.length; i++) {
        const k = st.key(i) || ''
        if (/^msal\.2\|.*\|accesstoken\|.*https:\/\/ic3\.teams\.office\.com\//i.test(k)) bearer = true
        if (!auth) auth = /skype/i.test(k + (st.getItem(k) || '').slice(0, 300))
      }
    }
    return { url: location.href, title: document.title, visibility: document.visibilityState, splash: splash.test(t), textLength: t.length, hook: !!window.__awakChat, hookAuth: !!(window.__awakChat && (window.__awakChat.auth || window.__awakChat.authz)), storedAuth: auth, bearer }
  }, [SPLASH], 'MAIN').catch((e) => ({ error: String(e && e.message ? e.message : e) }))
  return { ok: true, tab: own ? 'own window' : 'tab', discarded: !!tab.discarded, status: tab.status, ...page }
}

// Teams' loading screen ("We're setting things up for you…", "Almost
// there…"): not Teams yet.
const SPLASH = /setting things up|loading microsoft teams|getting things ready|we're getting you signed in|almost there|hanging in there/i
async function loaded(tabId) {
  const p = (await inTab(tabId, () => ({
    text: document.body ? document.body.innerText : '',
    // Teams' own frame (a reply box, its main area or app bar): drawn, even
    // when a quiet chat has little text.
    app: !!document.querySelector('[role="main"], [contenteditable="true"], [data-tid="app-bar"], nav[role="navigation"]'),
  })).catch(() => null)) || { text: '' }
  return !SPLASH.test(p.text) && (p.text.trim().length > 300 || (p.app && p.text.trim().length > 40))
}

// After a navigation or reload: until the new page is in (a check right
// away would still see the old one).
async function navigated(tabId) {
  await sleep(500)
  const until = Date.now() + 30000
  while (Date.now() < until) {
    const t = await chrome.tabs.get(tabId).catch(() => null)
    if (!t) return
    if (t.status === 'complete') {
      // Teams' "open the desktop app" page (and Chrome's "Open Microsoft
      // Teams?" dialog over it): on to the web app, as its "Use the web app
      // instead" does; leaving the page closes the dialog too.
      if (launcher(t.url)) {
        await toWebApp(tabId, t.url)
        continue
      }
      return
    }
    await sleep(300)
  }
}

// Teams' desktop-app launcher page.
function launcher(u) {
  return /^https:\/\/[^/]+\/dl\/launcher\//.test(u || '')
}

// From the launcher to the web app: its "Use the web app instead" button,
// else the web address the launcher carries (its `url`), else Teams' home.
async function toWebApp(tabId, u) {
  const clicked = await inTab(tabId, () => {
    const b = [...document.querySelectorAll('button, a, [role="button"]')].find((e) => /use the web app|use the web app instead|continue on this browser|view in (the )?web/i.test(e.innerText || e.getAttribute('aria-label') || ''))
    if (b) b.click()
    return !!b
  }).catch(() => false)
  await sleep(1500)
  const t = await chrome.tabs.get(tabId).catch(() => null)
  if (clicked && t && !launcher(t.url)) return
  let to = 'https://teams.microsoft.com/v2/'
  try {
    const at = new URL(u)
    const inner = at.searchParams.get('url')
    if (inner && inner.startsWith('/')) to = at.origin + inner
  } catch {}
  await chrome.tabs.update(tabId, { url: to }).catch(() => {})
  await sleep(500)
}

// A Teams link (/l/message/…, /l/chat/…) opened as the web app's own
// address, so Teams does not first offer its desktop app.
function pageUrl(u) {
  try {
    const at = new URL(u)
    if (TEAMS_ORIGINS.includes(at.origin) && at.pathname.startsWith('/l/')) return `${at.origin}/_#${at.pathname}${at.search}`
  } catch {}
  return u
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

// Whether Teams' message service answers this tab's sign-in: then Teams
// is signed in, and only its page may be slow.
async function signedIn(tabId) {
  const r = await inTab(tabId, chatsvc, ['activity', '', ''], 'MAIN').catch(() => null)
  return !!(r && r.ok)
}

// The tab at a Teams address with a sign-in in its storage, up to `secs`:
// all Teams' message service needs (not its page drawn).
async function apiReady(tabId, secs) {
  const until = Date.now() + secs * 1000
  for (;;) {
    const t = await chrome.tabs.get(tabId).catch(() => null)
    if (t && TEAMS_ORIGINS.some((o) => (t.url || '').startsWith(o + '/'))) {
      const p = await inTab(tabId, chatsvc, ['probe', '', ''], 'MAIN').catch(() => null)
      if (p && p.ok) return true
    }
    if (Date.now() > until) return false
    await sleep(1000)
  }
}

// Teams stuck on its loading screen, step by step, each only if it is still
// stuck right then: kept active in a window of its own and reloaded; its
// cache and service worker cleared; a new window (only when Teams is not
// signed in: a signed-in Teams is only slow, and a new window would not
// help). About 150 s at most, so awak gets this error, not a time-out.
async function healthy(tab, url) {
  if (await waitLoaded(tab.id, 15)) return tab
  if (await loaded(tab.id)) return tab
  // A background tab: into a window of its own (not slowed down).
  if (!(await inOwnWindow(tab))) {
    await say('Teams was stuck loading in a background tab: moving it to a window of its own.')
    await chrome.windows.create({ tabId: tab.id, focused: false, width: 520, height: 640, type: 'normal' }).catch(() => {})
  } else {
    await say('Teams was stuck loading: reloading it.')
  }
  await wake(tab.id)
  if (await loaded(tab.id)) return tab
  await reloaded(tab.id)
  if (await waitLoaded(tab.id, 40)) return tab
  if (await loaded(tab.id)) return tab
  await say('Teams was still stuck: clearing its cache (you stay signed in) and reloading.')
  await clearTeamsCache(tab.id)
  await reloaded(tab.id)
  if (await waitLoaded(tab.id, 40)) return tab
  if (await loaded(tab.id)) return tab
  if (await signedIn(tab.id)) {
    throw new Error('Teams is signed in, but its page is still loading in awak\'s Teams window. Reading and posting through Teams\' message service work; this step needs the page. Try again in a minute, or look at that window in Chrome (keep it open, not minimized).')
  }
  await say('Teams was still stuck: a new Teams window.')
  const t = await freshTab(url, true)
  // Minimized: Chrome barely runs it. Shown again (not brought to front).
  const w = await chrome.windows.get(t.windowId).catch(() => null)
  if (w && w.state === 'minimized') await chrome.windows.update(t.windowId, { state: 'normal' }).catch(() => {})
  await wake(t.id)
  if (await waitLoaded(t.id, 35)) return t
  const s = await status()
  throw new Error(`Teams does not finish loading in awak's Teams window (${s.splash ? 'still on its loading screen' : `at ${s.url || 'nothing'}`}), even after reloading it, clearing its cache and opening a new window. Look at that window in Chrome: sign in to Teams there if it asks, and keep it open (not minimized); then press Reconnect Teams in awak.`)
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
  // A command Chrome does not answer fails in 10 s (it held a click for the
  // whole idle time, 90 s), and the debugger lets go, so the next step
  // starts fresh; the caller's fallback then runs at once.
  const send = (method, params = {}) => {
    let t
    const late = new Promise((_, no) => {
      t = setTimeout(() => {
        chrome.debugger.detach(target).catch(() => {})
        if (attached && attached.tabId === tabId) attached = null
        no(new Error(`${method} did not answer in 10 s`))
      }, 10000)
    })
    return Promise.race([chrome.debugger.sendCommand(target, method, params), late]).finally(() => clearTimeout(t))
  }
  try {
    return await fn(send)
  } finally {
    // Let go IDLE after the step ends (not after it starts).
    if (attached && attached.tabId === tabId) {
      clearTimeout(attached.timer)
      attached.timer = setTimeout(() => {
        chrome.debugger.detach(target).catch(() => {})
        attached = null
      }, IDLE)
    }
  }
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
  // The channel's and team's names, when the link has them (a channel
  // link's last part; a message link's channelName and teamName): mentions
  // by name work even when Teams does not give the channel's details.
  const dec = (v) => {
    try {
      return decodeURIComponent(v || '').trim()
    } catch {
      return ''
    }
  }
  const names = { channel: u.searchParams.get('channelName') || '', team: u.searchParams.get('teamName') || '', groupId: u.searchParams.get('groupId') || '' }
  // A channel's link: a new post in that channel.
  const ch = u.pathname.match(/\/l\/channel\/([^/]+)(?:\/([^/?]+))?/)
  if (ch) return { kind: 'channel', conversation: decodeURIComponent(ch[1]), names: { ...names, channel: dec(ch[2]) || names.channel } }
  const m = u.pathname.match(/\/l\/(?:message|chat)\/([^/]+)(?:\/([^/?]+))?/)
  if (!m) return null
  const conv = decodeURIComponent(m[1])
  const msg = m[2] && /^\d+$/.test(m[2]) ? m[2] : ''
  const root = u.searchParams.get('parentMessageId') || msg
  // Channels: @thread.tacv2 / @thread.skype; a reply goes under its root.
  if (/@thread\.(tacv2|skype)$/i.test(conv) && root && root !== '0') return { kind: 'thread', conversation: `${conv};messageid=${root}`, names }
  return { kind: 'chat', conversation: conv, names }
}

// In the Teams page: Teams' own message service, signed in the way Teams
// is. One function (it runs in the page, on its own). op "probe" says
// whether a current sign-in is there ({ok}); "activity" reads the activity
// feed ({ok, text}: one line per item, oldest first, built only from the
// service's fields and ending with its real link, so the same item always
// gives the same line); "read" reads `conversation`'s messages ({ok, text}:
// oldest first; a channel thread with its root post); "post" posts `text`
// to `conversation` ({ok, id}). Credentials, in order: the ic3 access token
// current Teams keeps in its MSAL cache (Bearer, alone); one hook.js saw;
// the older skypetoken. A 401 moves on to the next one; when all are
// refused they are read again once (Teams may have renewed them). Results
// say {refused} or {transient} (busy, unreachable) on failure, and the
// address that worked as {base}. A post carries `cmid` (one per job): after
// an answer that does not say whether it was stored (5xx, no answer) the
// conversation is read for it; {ambiguous} if that cannot tell. 403 is
// {forbidden}: not allowed there, whatever the sign-in. Tokens never leave the page, and are
// never returned or logged.
async function chatsvc(op, conversation, text, prefer, cmid, names) {
  const fetch = window.__awakFetch || window.fetch
  const now = Date.now() / 1000
  const look = () => {
    const seen = window.__awakChat || {}
    const creds = []
    const bases = []
    let msal = 0
    let skype = seen.auth || ''
    for (const st of [localStorage, sessionStorage]) {
      for (let i = 0; i < st.length; i++) {
        const k = st.key(i) || ''
        const v = st.getItem(k) || ''
        // Current Teams: MSAL's access token for ic3 (its message service).
        if (/^msal\.2\|.*\|accesstoken\|.*https:\/\/ic3\.teams\.office\.com\//i.test(k)) {
          msal++
          try {
            const t = JSON.parse(v)
            if (t && t.secret && !(Number(t.expiresOn) && Number(t.expiresOn) < now + 60)) creds.push({ authorization: `Bearer ${t.secret}` })
          } catch {}
        }
        if (!skype && /skype/i.test(k + v.slice(0, 200))) {
          const t = v.match(/"skypeToken"\s*:\s*"([^"]+)"/i) || v.match(/"skypetoken"\s*:\s*"([^"]+)"/i) || v.match(/^(eyJ[\w-]+\.[\w-]+\.[\w-]+)$/)
          if (t) skype = t[1]
        }
        // Where its message service is (e.g. the Discover item's regionGtms).
        for (const b of v.match(/https:\/\/[^"\s\\]+\/api\/chatsvc\/[a-z0-9-]+|https:\/\/[a-z0-9-]+\.ng\.msg\.teams\.microsoft\.com/gi) || []) if (!bases.includes(b)) bases.push(b)
      }
    }
    if (seen.authz) creds.push({ authorization: seen.authz })
    if (skype) creds.push({ authentication: skype.startsWith('skypetoken=') ? skype : `skypetoken=${skype}` })
    // MSAL entries, all expired: no current sign-in (the old one would be refused).
    const current = creds.some((c) => c.authorization) || (msal === 0 && creds.length > 0)
    return { creds, bases, current }
  }
  let found = look()
  if (op === 'probe') return { ok: found.current }
  if (!found.current) return { ok: false, refused: true, error: 'no current Teams sign-in in the page' }
  const bases = []
  for (const b of [prefer, window.__awakChat && window.__awakChat.base, ...found.bases, ...['apac', 'emea', 'amer'].map((r) => `${location.origin}/api/chatsvc/${r}`)]) if (b && !bases.includes(b)) bases.push(b)
  const strip = (h) => String(h || '').replace(/<[^>]+>/g, ' ').replace(/&nbsp;/g, ' ').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&amp;/g, '&').replace(/\s+/g, ' ').trim()
  const byId = (x, y) => {
    const a = String(x.id || ''), b = String(y.id || '')
    return a.length - b.length || a.localeCompare(b)
  }
  const line = (m) => `${m.originalarrivaltime || m.composetime || ''} ${m.imdisplayname || ''}: ${strip(m.content).slice(0, 2000)}`
  // A post's HTML: lines as paragraphs, links clickable ([text](url) or a
  // bare URL), `@[Full Name]` a real mention of the person of that name in
  // the conversation (else plain "@Name", reported as missing).
  let written = null
  const esc = (v) => String(v).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')
  const rich = (body, who) => {
    const mentions = []
    const missing = []
    const re = /@\[([^\]\n]+)\]|\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)|(https?:\/\/[^\s<>"']+)/g
    const one = (l) => {
      let out = ''
      let at = 0
      for (const m of l.matchAll(re)) {
        out += esc(l.slice(at, m.index))
        at = m.index + m[0].length
        if (m[1]) {
          const typed = m[1].trim()
          const hit = who.get(typed.toLowerCase())
          if (hit) {
            // Its own name ("General", not "channel"), as Teams shows it.
            const name = hit.name || typed
            const id = String(mentions.length)
            mentions.push({ '@type': 'http://schema.skype.com/Mention', itemid: id, mri: hit.mri, mentionType: hit.type, displayName: name })
            out += `<span itemscope="" itemtype="http://schema.skype.com/Mention" itemid="${id}">${esc(name)}</span>`
          } else {
            missing.push(typed)
            out += esc('@' + typed)
          }
        } else if (m[2]) {
          out += `<a href="${esc(m[3])}" title="${esc(m[3])}">${esc(m[2])}</a>`
        } else {
          const tail = (m[4].match(/[.,;:!?)\]]+$/) || [''])[0]
          const u = tail ? m[4].slice(0, -tail.length) : m[4]
          out += `<a href="${esc(u)}" title="${esc(u)}">${esc(u)}</a>${esc(tail)}`
        }
      }
      return out + esc(l.slice(at))
    }
    return { content: body.split('\n').map((l) => `<p>${one(l) || '&nbsp;'}</p>`).join(''), mentions, missing, about }
  }
  // Who can be mentioned, by name: the people who wrote in the
  // conversation (and in its channel, and in the activity feed), with their
  // Teams ids; and the channel and its team, by their names (or
  // "channel" and "team").
  // `about`: why a channel or team name may not be found (its details not
  // loaded, and the HTTP status), and the channel's name as Teams has it.
  const about = { details: '', channel: '', unnamed: false, lookup: '', ambiguous: [] }
  // An access token Teams holds for another service (`aud`, e.g. Microsoft
  // Graph), from its MSAL cache; '' when none is current. Never leaves the page.
  const tokenFor = (aud) => {
    for (const st of [localStorage, sessionStorage]) {
      for (let i = 0; i < st.length; i++) {
        const k = st.key(i) || ''
        if (!/\|accesstoken\|/i.test(k) || !k.toLowerCase().includes(aud)) continue
        try {
          const t = JSON.parse(st.getItem(k) || '')
          if (t && t.secret && !(Number(t.expiresOn) && Number(t.expiresOn) < now + 60)) return t.secret
        } catch {}
      }
    }
    return ''
  }
  // Microsoft Graph with Teams' own sign-in: {j} or {err} ("HTTP 403", ...).
  const graph = async (path) => {
    const t = tokenFor('https://graph.microsoft.com')
    if (!t) return { err: 'no Microsoft Graph sign-in in the Teams page' }
    const r = await fetch(`https://graph.microsoft.com/v1.0${path}`, { headers: { authorization: `Bearer ${t}`, consistencylevel: 'eventual' } }).catch(() => null)
    if (!r) return { err: 'no answer' }
    if (!r.ok) return { err: `HTTP ${r.status}` }
    const j = await r.json().catch(() => null)
    return j ? { j } : { err: 'an answer awak could not read' }
  }
  // Names typed as @[Name] in the text.
  const wanted = [...String(text).matchAll(/@\[([^\]\n]+)\]/g)].map((m) => m[1].trim())
  const people = async (base, headers) => {
    const who = new Map()
    const add = (name, mri) => {
      if (name && mri && /^8:/.test(mri) && !who.has(name.toLowerCase())) who.set(name.toLowerCase(), { mri, type: 'person' })
    }
    const named = (n, v) => {
      if (n && !who.has(n.toLowerCase())) who.set(n.toLowerCase(), v)
    }
    const [conv] = conversation.split(';messageid=')
    if (/@thread\.(tacv2|skype)$/.test(conv)) {
      const r = await fetch(`${base}/v1/users/ME/conversations/${encodeURIComponent(conv)}?view=msnp24Equivalent`, { credentials: 'include', headers }).catch(() => null)
      const j = r && r.ok ? await r.json().catch(() => null) : null
      // Its details loaded: a channel without a name of its own is General.
      if (j && j.threadProperties) {
        const tp = j.threadProperties
        const channel = tp.topicThreadTopic || tp.topic || 'General'
        about.channel = channel
        about.unnamed = !(tp.topicThreadTopic || tp.topic)
        for (const n of [channel, 'channel']) named(n, { mri: conv, type: 'channel', name: channel })
        if (tp.spaceId) {
          for (const n of [tp.spaceThreadTopic, 'team', names && names.team]) named(n, { mri: tp.spaceId, type: 'team', name: tp.spaceThreadTopic || (names && names.team) || 'team' })
        }
      } else {
        about.details = r ? (r.ok ? 'an answer awak could not read' : `HTTP ${r.status}`) : 'no answer'
      }
      // The names in the link, as well (its own name, if the details had none).
      if (names && names.channel) {
        const name = about.channel && !about.unnamed ? about.channel : names.channel
        for (const n of [names.channel, 'channel']) named(n, { mri: conv, type: 'channel', name })
      }
      // The team, without its details: its thread is its General channel's,
      // which Graph gives from the link's groupId.
      const wantsTeam = wanted.some((n) => n.toLowerCase() === 'team' || (names && names.team && n.toLowerCase() === names.team.toLowerCase()))
      if (wantsTeam && !who.has('team') && names && names.groupId) {
        const g = await graph(`/teams/${encodeURIComponent(names.groupId)}/primaryChannel?$select=id`)
        if (g.j && g.j.id) {
          const name = names.team || 'team'
          for (const n of [names.team, 'team']) named(n, { mri: g.j.id, type: 'team', name })
        } else about.lookup = `The team lookup did not work (${g.err || 'no team'})`
      }
    }
    for (const c of [conversation, conv, '48:notifications']) {
      const r = await fetch(`${base}/v1/users/ME/conversations/${encodeURIComponent(c)}/messages?view=msnp24Equivalent&pageSize=200`, { credentials: 'include', headers }).catch(() => null)
      const j = r && r.ok ? await r.json().catch(() => null) : null
      for (const m of (j && j.messages) || []) {
        add(m.imdisplayname, String(m.from || '').split('/contacts/').pop())
        let a = m.properties && m.properties.activity
        if (typeof a === 'string') {
          try {
            a = JSON.parse(a)
          } catch {
            a = null
          }
        }
        if (a) add(a.sourceUserImDisplayName, a.sourceUserId)
      }
    }
    // People who have not written there lately: looked up in the
    // organisation's directory by their exact name (one match only).
    for (const n of wanted.filter((n) => !who.has(n.toLowerCase())).slice(0, 8)) {
      if (['channel', 'team'].includes(n.toLowerCase())) continue
      const q = n.replace(/"/g, '')
      const g = await graph(`/users?$search=${encodeURIComponent(`"displayName:${q}"`)}&$select=id,displayName&$top=10`)
      if (g.err) {
        about.lookup = `The directory lookup did not work (${g.err})`
        break
      }
      const hits = ((g.j && g.j.value) || []).filter((u) => String(u.displayName || '').toLowerCase() === n.toLowerCase())
      if (hits.length === 1) who.set(n.toLowerCase(), { mri: `8:orgid:${hits[0].id}`, type: 'person', name: hits[0].displayName })
      else if (hits.length > 1) about.ambiguous.push(n)
    }
    return who
  }
  let last = ''
  let transient = false
  for (let pass = 0; pass < 2; pass++) {
    for (const cred of found.creds) {
      const headers = { 'content-type': 'application/json', ...cred }
      let refused = false
      for (const base of bases) {
        try {
          let r
          if (op === 'activity' || op === 'read') {
            const conv = op === 'activity' ? '48%3Anotifications' : encodeURIComponent(conversation)
            r = await fetch(`${base}/v1/users/ME/conversations/${conv}/messages?view=msnp24Equivalent&pageSize=${op === 'activity' ? 40 : 50}`, { credentials: 'include', headers })
          } else {
            if (!written) written = rich(text, /@\[/.test(text) ? await people(base, headers) : new Map())
            const props = written.mentions.length ? { mentions: JSON.stringify(written.mentions) } : undefined
            const body = JSON.stringify({ content: written.content, messagetype: 'RichText/Html', contenttype: 'text', clientmessageid: cmid, imdisplayname: '', ...(props ? { properties: props } : {}) })
            r = await fetch(`${base}/v1/users/ME/conversations/${encodeURIComponent(conversation)}/messages`, { method: 'POST', credentials: 'include', headers, body }).catch(() => null)
            // No answer, or a server error: it may have been stored all the
            // same. Looked for in the conversation; posted again only when
            // it is surely not there.
            if (!r || r.status >= 500) {
              last = r ? `HTTP ${r.status}` : `${base}: no answer`
              const g = await fetch(`${base}/v1/users/ME/conversations/${encodeURIComponent(conversation)}/messages?view=msnp24Equivalent&pageSize=50`, { credentials: 'include', headers }).catch(() => null)
              const j = g && g.ok ? await g.json().catch(() => null) : null
              if (!j) return { ok: false, ambiguous: true, error: `${last}, and whether it was posted cannot be told` }
              const m = (j.messages || []).find((x) => String(x.clientmessageid || '') === cmid)
              if (m) return { ok: true, base, id: m.id || '', mentioned: written.mentions.map((x) => (x.mentionType === 'person' ? x.displayName : `${x.mentionType} ${x.displayName}`)), missing: written.missing, about: written.about }
              transient = true
              continue
            }
          }
          if (!r.ok) {
            last = `HTTP ${r.status}`
            // Not this credential: the next one, not the next address.
            if (r.status === 401) {
              refused = true
              break
            }
            if (r.status === 403) return { ok: false, forbidden: true, error: 'not allowed in that conversation (HTTP 403)' }
            if (r.status === 429 || r.status >= 500) transient = true
            continue
          }
          if (op === 'post') {
            const j = await r.json().catch(() => ({}))
            return { ok: true, base, id: j.OriginalArrivalTime || j.id || '', mentioned: written.mentions.map((x) => (x.mentionType === 'person' ? x.displayName : `${x.mentionType} ${x.displayName}`)), missing: written.missing, about: written.about }
          }
          const j = await r.json()
          if (op === 'read') {
            const msgs = (j.messages || []).filter((m) => /^(RichText|Text)/i.test(m.messagetype || '') && m.content)
            // A channel thread: its replies; the root post comes on its own.
            const [conv, root] = conversation.split(';messageid=')
            if (root && !msgs.some((m) => String(m.id) === root)) {
              const rr = await fetch(`${base}/v1/users/ME/conversations/${encodeURIComponent(conv)}/messages/${root}`, { credentials: 'include', headers }).catch(() => null)
              const m = rr && rr.ok ? await rr.json().catch(() => null) : null
              if (m && m.content) msgs.push(m)
            }
            msgs.sort(byId)
            return { ok: true, base, text: msgs.map(line).join('\n') }
          }
          const items = []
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
            const when = a.activityTimestamp || m.originalarrivaltime || ''
            const kind = [a.activityType, a.activitySubtype].filter(Boolean).join('/')
            const where = a.sourceThreadTopic || ''
            items.push({ when, text: `${when} ${a.sourceUserImDisplayName || ''} (${kind})${where ? ` in ${where}` : ''}: ${strip(a.messagePreview).slice(0, 300)} — link: ${link}` })
          }
          items.sort((x, y) => x.when.localeCompare(y.when) || x.text.localeCompare(y.text))
          return { ok: true, base, text: items.map((i) => i.text).join('\n') }
        } catch (e) {
          last = `${base}: ${e && e.message ? e.message : e}`
          transient = true
        }
      }
      if (!refused) return { ok: false, transient, error: last || 'Teams did not take it' }
    }
    // All refused: read again and tried once more, in case Teams renewed
    // its sign-in (or the service was briefly wrong).
    const again = look()
    if (!again.current) break
    found = again
  }
  return { ok: false, refused: true, error: last || 'refused' }
}

// Teams' message service from awak's Teams tab, which only lends its
// sign-in: never waits for Teams' page. No current sign-in, or refused:
// the tab reloaded once, then its storage (not its page) watched up to
// 60 s for a fresh one. Busy or unreachable: tried again after 2, 5 and
// 15 s. All within `secs`.
async function api(tab, op, conversation, text, secs = 150, names = null) {
  // One id for this post, whatever is retried: Teams stores it once.
  const cmid = String(Date.now()) + String(Math.floor(Math.random() * 1000))
  const until = Date.now() + secs * 1000
  const left = () => (until - Date.now()) / 1000
  let fresh = false
  const renew = async () => {
    fresh = true
    await say('Teams has no current sign-in in its tab: reloading it once for a fresh one.')
    await chrome.tabs.reload(tab.id).catch(() => {})
    await navigated(tab.id)
    return apiReady(tab.id, Math.min(60, left()))
  }
  const waits = [2, 5, 15]
  for (;;) {
    if (!(await apiReady(tab.id, Math.max(1, Math.min(30, left()))))) {
      if (!fresh && left() > 10 && (await renew())) continue
      return { ok: false, error: "no current Teams sign-in in awak's Teams tab: sign in to Teams there" }
    }
    const { chatBase } = await chrome.storage.session.get('chatBase')
    // The tab not answering: for a post, whether it went is not known.
    const lost = (error) => (op === 'post' ? { ok: false, ambiguous: true, error } : { ok: false, transient: true, error })
    const r = (await inTab(tab.id, chatsvc, [op, conversation || '', text || '', chatBase || '', cmid, names], 'MAIN').catch((e) => lost(String(e && e.message ? e.message : e)))) || lost('the Teams tab did not answer')
    if (r.ok) {
      if (r.base && r.base !== chatBase) await chrome.storage.session.set({ chatBase: r.base })
      return r
    }
    if (r.forbidden) return { ok: false, final: true, error: `Teams says ${r.error}: awak's sign-in may not read or post there` }
    if (r.ambiguous) return { ok: false, final: true, error: `Teams' message service ${r.error}. Do not post it again: read the conversation (browser_open) to see whether it arrived, and tell the user if it did not.` }
    if (r.refused) {
      if (!fresh && left() > 10) {
        await renew()
        continue
      }
      return { ok: false, error: `Teams' message service refused the sign-in in awak's Teams tab (${r.error}): sign in to Teams there` }
    }
    if (r.transient && waits.length && left() > waits[0] + 5) {
      await sleep(waits.shift() * 1000)
      continue
    }
    return { ok: false, error: `Teams' message service: ${r.error}` }
  }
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
    const signin = (u) => /login|oauth/i.test(u || '')
    // Teams' message service first, as soon as the tab is at Teams with a
    // sign-in (not when its page is drawn): the activity feed, each item
    // with its real link (the page shows none), or a thread or chat.
    const where = job.activity ? null : target(job.url || '')
    if (job.activity || where) {
      if (!teams(tab.url) || signin(tab.url)) {
        await chrome.tabs.update(tab.id, { url: job.activity && job.url ? job.url : 'https://teams.microsoft.com/v2/' })
        await navigated(tab.id)
      }
      const name = job.activity ? 'Activity' : where.kind === 'thread' ? 'Thread' : where.kind === 'channel' ? 'Channel' : 'Chat'
      const r = await api(tab, job.activity ? 'activity' : 'read', where ? where.conversation : '')
      if (r.ok) return { ok: true, title: name, url: job.url || tab.url, text: `${name} (from Teams' message service${job.activity ? '' : ', oldest first'})\n${r.text || '(nothing there)'}` }
      // awak's checks: the message service or a failure, never the page
      // (its text has no links, and its loading screen is not news).
      if (job.activity || job.check) return { ok: false, error: r.error }
      tab = await chrome.tabs.get(tab.id).catch(() => tab)
    }
    const there = (tab.url || '').startsWith(job.url) || (tab.url || '').startsWith(pageUrl(job.url)) || (home(job.url) && teams(tab.url) && !signin(tab.url) && !launcher(tab.url))
    if (job.url && !there) {
      await chrome.tabs.update(tab.id, { url: pageUrl(job.url) })
      await navigated(tab.id)
    }
    tab = await healthy(tab, job.url || tab.url)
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
      // Needs Teams' sign-in, not its page: no waiting for the page.
      if (!TEAMS_ORIGINS.some((o) => (tab.url || '').startsWith(o + '/')) || /login|oauth/i.test(tab.url || '')) {
        await chrome.tabs.update(tab.id, { url: 'https://teams.microsoft.com/v2/' })
        await navigated(tab.id)
      }
      const r = await api(tab, 'post', where.conversation, job.text || '', 120, where.names || null)
      if (r && r.ok) {
        const named = (r.mentioned || []).length ? ` Mentioned ${r.mentioned.join(', ')}.` : ''
        // Why not: the channel's details not loaded, or its name differs.
        const a = r.about || {}
        const why = (a.ambiguous || []).length ? ` More than one person in the directory is named ${a.ambiguous.join(', ')}: use the full name as Teams shows it.` : a.lookup ? ` ${a.lookup}, so only people who wrote there recently can be mentioned.` : a.details ? ` The channel's details could not be loaded (${a.details}), so only people who wrote there recently, and the channel's name from the link, can be mentioned.` : a.unnamed ? ' Teams gives this channel no name of its own (General, or a name only in its link).' : a.channel ? ` This channel is named "${a.channel}" in Teams.` : ''
        const plain = (r.missing || []).length ? ` Not found in that conversation, so written as plain names (no ping): ${r.missing.join(', ')}.${why}` : ''
        return { ok: true, how: 'direct', title: '', url: job.link, text: `Posted ${where.kind === 'thread' ? 'in the thread' : where.kind === 'channel' ? 'as a new post in the channel' : 'in the chat'} (message ${r.id || ''}).${named}${plain}` }
      }
      // Not allowed there, or perhaps posted already: never typed as well.
      if (r && r.final) return { ok: false, error: r.error }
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
    // Typed: mentions as plain names, links as they are.
    const typed = await run({ kind: 'type', text: (job.text || '').replace(/@\[([^\]\n]+)\]/g, '@$1').replace(/\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g, '$1 ($2)'), send: true })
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
