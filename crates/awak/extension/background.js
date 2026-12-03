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
        const r = await fetch(`http://127.0.0.1:${port}/ext/next`, { headers: { 'X-Awak-Token': token } })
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
      let result
      try {
        result = await run(job)
      } catch (e) {
        result = { ok: false, error: String(e && e.message ? e.message : e) }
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

async function inTab(tabId, func, args = []) {
  const [r] = await chrome.scripting.executeScript({ target: { tabId }, func, args })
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

async function run(job) {
  const tab = await teamsTab()
  if (job.kind === 'read') {
    // Go there (unless there already), and for Activity open it. Teams
    // moves its home to another address (teams.cloud.microsoft): for the
    // home, any Teams page will do; reloading it each look would be slow.
    const home = (u) => /^https:\/\/[^/]+\/(v2\/?)?(\?.*)?$/.test(u)
    const teams = (u) => /^https:\/\/(teams\.microsoft\.com|teams\.cloud\.microsoft|teams\.live\.com)\//.test(u || '')
    const there = (tab.url || '').startsWith(job.url) || (home(job.url) && teams(tab.url) && !/login|oauth/i.test(tab.url))
    if (job.url && !there) await chrome.tabs.update(tab.id, { url: job.url })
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
    const r = await inTab(
      tab.id,
      (text, send) => {
        // The reply box: what has focus, else the last visible editor.
        let box = document.activeElement
        const editable = (e) => e && (e.isContentEditable || /^(INPUT|TEXTAREA)$/.test(e.tagName))
        if (!editable(box)) {
          const all = [...document.querySelectorAll('[contenteditable="true"][role="textbox"], [data-tid="ckeditor"] [contenteditable="true"], [contenteditable="true"]')]
          box = all.filter((e) => e.offsetParent !== null).pop()
        }
        if (!box) return { ok: false, error: 'no reply box: click Reply first (browser_click)' }
        box.focus()
        text.split('\n').forEach((line, i) => {
          if (i) document.execCommand('insertLineBreak')
          if (line) document.execCommand('insertText', false, line)
        })
        if (send) {
          const b = document.querySelector('[data-tid="newMessageCommands-send"], button[aria-label^="Send" i], button[title^="Send" i]')
          if (!b) return { ok: false, error: 'typed, but no Send button found' }
          b.click()
        }
        return { ok: true }
      },
      [job.text || '', !!job.send],
    )
    const p = await settled(tab.id, false, 4)
    return { ...(r || { ok: false, error: 'the Teams tab did not answer' }), ...p }
  }
  if (job.kind === 'click') {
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
    const p = await settled(tab.id, false, 6)
    return { ...(r || { ok: false, error: 'the Teams tab did not answer' }), ...p }
  }
  return { ok: false, error: `unknown job ${job.kind}` }
}
