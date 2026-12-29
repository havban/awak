// The "awak for Teams" Chrome extension against a real awak (e2e/extension.sh
// starts it): a fake Teams page stands in for teams.microsoft.com.
import { chromium } from 'playwright'
import { spawn, spawnSync } from 'node:child_process'
import { readFileSync, writeFileSync } from 'node:fs'
const [ext, data, bin] = process.argv.slice(2)
const html = readFileSync(new URL('./fake-teams.html', import.meta.url), 'utf8')
const token = readFileSync(`${data}/web-token`, 'utf8').trim()
// teams.microsoft.com is a local HTTPS server here (Chrome told so), for
// every tab and reload the extension makes.
spawnSync('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1', '-subj', '/CN=teams.microsoft.com', '-keyout', `${data}/key.pem`, '-out', `${data}/cert.pem`], { stdio: 'ignore' })
// Teams stuck on its loading screen for this many page loads.
let splash = 0
// Stuck on "Almost there…" for good (its sign-in in storage, as Teams').
let almost = false
// "bearer": current Teams (ic3 Bearer alone; a skypetoken is refused).
// "skype": the older scheme.
let scheme: 'bearer' | 'skype' = 'bearer'
// Bearer calls refused once (as if the token were renewed meanwhile).
let reject = 0
let loads = 0
// Times a Teams link reached the desktop-app launcher.
let launched = 0
const posts: { path: string; auth: string; body: any }[] = []
const reads: { path: string; auth: string }[] = []
// Where Teams keeps its sign-in (stand-ins): MSAL's ic3 access token, the
// skypetoken and where its message service is.
const auth = () => {
  loads++
  const skype = `localStorage.setItem('tmp.auth.v1.u1.Discover.SKYPE-TOKEN', JSON.stringify({ item: { skypeToken: 'eyJfake.token.sig', regionGtms: { chatService: location.origin + '/api/chatsvc/emea' } } }));`
  const key = 'msal.2|u1.t1|login.microsoftonline.com|accesstoken|app1|t1|https://ic3.teams.office.com//teams.accessasuser.all'
  const msal = scheme === 'bearer' ? `localStorage.setItem(${JSON.stringify(key)}, JSON.stringify({ secret: 'ic3-${loads}', expiresOn: String(Math.floor(Date.now() / 1000) + 3600) }));` : `localStorage.removeItem(${JSON.stringify(key)});`
  // Microsoft Graph, which Teams also signs in to (the directory, teams).
  const gkey = 'msal.2|u1.t1|login.microsoftonline.com|accesstoken|app1|t1|https://graph.microsoft.com//user.readbasic.all'
  const graphTok = `localStorage.setItem(${JSON.stringify(gkey)}, JSON.stringify({ secret: 'graph-1', expiresOn: String(Math.floor(Date.now() / 1000) + 3600) }));`
  return skype + msal + graphTok
}
const page = (body: string) => new Response(body.replace('/*AUTH*/', auth()), { headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' } })
let graphDown = false
const graphCalls: string[] = []
const teams = Bun.serve({
  port: 0,
  hostname: '127.0.0.1',
  tls: { cert: readFileSync(`${data}/cert.pem`, 'utf8'), key: readFileSync(`${data}/key.pem`, 'utf8') },
  async fetch(req) {
    const u = new URL(req.url)
    if (u.pathname === '/favicon.ico') return new Response('', { status: 404 })
    // Microsoft Graph (mapped here too): the directory and a team's General channel.
    if (u.hostname === 'graph.microsoft.com') {
      const cors = { 'access-control-allow-origin': '*', 'access-control-allow-headers': 'authorization, consistencylevel', 'access-control-allow-methods': 'GET' }
      if (req.method === 'OPTIONS') return new Response(null, { status: 204, headers: cors })
      graphCalls.push(u.pathname + u.search)
      if (graphDown || req.headers.get('authorization') !== 'Bearer graph-1') return new Response('no', { status: 403, headers: cors })
      const q = decodeURIComponent(u.searchParams.get('$search') ?? '')
      if (u.pathname === '/v1.0/users') {
        const value = q.includes('Ronny Lee') ? [{ id: 'ronny-id', displayName: 'Ronny Lee' }, { id: 'ronny2-id', displayName: 'Ronny Leeson' }]
          : q.includes('Sam Park') ? [{ id: 'sam1', displayName: 'Sam Park' }, { id: 'sam2', displayName: 'Sam Park' }] : []
        return Response.json({ value }, { headers: cors })
      }
      if (u.pathname === '/v1.0/teams/g-quiet/primaryChannel') return Response.json({ id: '19:quietteam@thread.tacv2' }, { headers: cors })
      return new Response('not found', { status: 404, headers: cors })
    }
    // Teams' message service: Bearer alone for current Teams, a skypetoken
    // for the older one; anything else 401.
    if (u.pathname.includes('/api/chatsvc/')) {
      const bearer = req.headers.get('authorization') ?? ''
      const skype = req.headers.get('authentication') ?? ''
      const ok = scheme === 'bearer' ? /^Bearer ic3-\d+$/.test(bearer) && !skype : skype === 'skypetoken=eyJfake.token.sig' && !bearer
      if (!ok) return new Response('no', { status: 401 })
      if (scheme === 'bearer' && reject > 0) {
        reject--
        return new Response('no', { status: 401 })
      }
      const path = decodeURIComponent(u.pathname)
      if (req.method === 'GET' && path.includes('notifications')) {
        const activity = { activityType: 'mention', sourceThreadId: '19:ci@thread.tacv2', sourceMessageId: '1796300000001', sourceReplyChainId: '1796300000000', sourceUserImDisplayName: 'Lee', sourceThreadTopic: 'ci-builds', messagePreview: 'can you review PR 241?', activityTimestamp: '2026-12-04T11:19:00Z' }
        return Response.json({ messages: [{ properties: { activity: JSON.stringify(activity) } }] })
      }
      if (req.method === 'GET') {
        reads.push({ path, auth: bearer || skype })
        // Where a post that got a 502 was stored all the same.
        if (path.includes('flaky')) return Response.json({ messages: posts.filter((p) => p.path === path).map((p) => ({ id: '1796300000099', clientmessageid: p.body.clientmessageid, messagetype: 'RichText/Html', content: p.body.content })) })
        const m = (id: string, who: string, text: string) => ({ id, messagetype: 'RichText/Html', content: `<p>${text}</p>`, imdisplayname: who, from: `https://emea.ng.msg.teams.microsoft.com/v1/users/ME/contacts/8:orgid:${who.toLowerCase()}-id`, originalarrivaltime: `2026-12-04T11:${id.slice(-2)}:00Z`, rootMessageId: '1796300000000' })
        // A thread: its replies (newest first, as the service sends them); its root on its own.
        if (path.endsWith('/conversations/19:ci@thread.tacv2;messageid=1796300000000/messages')) return Response.json({ messages: [m('1796300000012', 'Kim', 'Second reply'), m('1796300000011', 'Budi', 'First reply')] })
        if (path.endsWith('/conversations/19:ci@thread.tacv2/messages/1796300000000')) return Response.json(m('1796300000000', 'Lee', 'Root post: please review PR 241'))
        // The channel itself: its name and its team.
        if (path.endsWith('/conversations/19:ci@thread.tacv2')) return Response.json({ id: '19:ci@thread.tacv2', threadProperties: { topic: 'ci-builds', spaceThreadTopic: 'Platform', spaceId: '19:team@thread.tacv2' } })
        // A channel whose details Teams refuses: its name comes from the link.
        if (path.endsWith('/conversations/19:quiet@thread.tacv2')) return new Response('no', { status: 403 })
        // A channel Teams gives no name of its own.
        if (path.endsWith('/conversations/19:plain@thread.tacv2')) return Response.json({ id: '19:plain@thread.tacv2', threadProperties: { spaceThreadTopic: 'Platform', spaceId: '19:team@thread.tacv2' } })
        return new Response('not found', { status: 404 })
      }
      if (u.pathname.includes('nodirect')) return new Response('no', { status: 400 })
      if (u.pathname.includes('forbidden')) return new Response('no', { status: 403 })
      posts.push({ path, auth: bearer || skype, body: await req.json() })
      // Stored, but the answer is a 502 (once).
      if (path.includes('flaky') && posts.filter((p) => p.path === path).length === 1) return new Response('bad gateway', { status: 502 })
      return Response.json({ OriginalArrivalTime: '1796300000000' }, { status: 201 })
    }
    // Teams' links first go to its "open the desktop app" launcher, whose
    // "Use the web app instead" goes on to the web address it carries.
    if (u.pathname.startsWith('/l/') || u.searchParams.has('desktop')) {
      launched++
      return Response.redirect(`${u.origin}/dl/launcher/launcher.html?url=${encodeURIComponent(u.searchParams.has('desktop') ? '/v2/' : '/_#' + u.pathname + u.search)}&type=message`, 302)
    }
    if (u.pathname.startsWith('/dl/launcher/')) {
      return new Response(`<html><body><h1>Stay better connected with the Teams desktop app</h1><button onclick="location.href=new URLSearchParams(location.search).get('url')">Use the web app instead</button></body></html>`, { headers: { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' } })
    }
    if (almost) return page("<html><body><p>Almost there…</p><p>Thanks for hanging in there!</p><script>/*AUTH*/</script></body></html>")
    if (splash > 0) {
      splash--
      return page("<html><body>We're setting things up for you…<script>/*AUTH*/</script></body></html>")
    }
    return page(html)
  },
})
const ctx = await chromium.launchPersistentContext(`${data}/chrome`, {
  executablePath: process.env.AWAK_E2E_CHROME,
  headless: false,
  ignoreHTTPSErrors: true,
  args: ['--headless=new', `--disable-extensions-except=${ext}`, `--load-extension=${ext}`, `--host-resolver-rules=MAP teams.microsoft.com 127.0.0.1:${teams.port}, MAP graph.microsoft.com 127.0.0.1:${teams.port}`, '--ignore-certificate-errors'],
})
const teamsTab = () => ctx.pages().find((p) => p.url().startsWith('https://teams.microsoft.com'))!
let sw = ctx.serviceWorkers()[0] ?? (await ctx.waitForEvent('serviceworker'))
await sw.evaluate(([t]) => chrome.storage.local.set({ token: t, port: 3219 }), [token])
// MCP, as an agent uses it.
const mcp = spawn(bin, ['mcp'], { env: { ...process.env, AWAK_SOCKET: `${data}/awak.sock` }, stdio: ['pipe', 'pipe', 'inherit'] })
let buf = '', id = 0
const waiting = new Map<number, (v: any) => void>()
mcp.stdout.on('data', (d) => { buf += d; let i; while ((i = buf.indexOf('\n')) >= 0) { const l = buf.slice(0, i); buf = buf.slice(i + 1); try { const m = JSON.parse(l); waiting.get(m.id)?.(m) } catch {} } })
const rpc = (method: string, params: any) => new Promise<any>((res) => { id++; waiting.set(id, res); mcp.stdin.write(JSON.stringify({ jsonrpc: '2.0', id, method, params }) + '\n') })
const tool = async (name: string, args: any) => { const r = await rpc('tools/call', { name, arguments: args }); return (r.result?.isError ? 'ERROR ' : '') + (r.result?.content?.[0]?.text ?? JSON.stringify(r)) }
await rpc('initialize', { protocolVersion: '2024-11-05', capabilities: {}, clientInfo: { name: 't', version: '1' } })
const list = await rpc('tools/list', {})
const check = (ok: boolean, what: string) => { console.log(`${ok ? 'ok  ' : 'FAIL'} ${what}`); if (!ok) process.exitCode = 1 }
check(list.result.tools.some((t: any) => t.name === 'browser_click'), 'browser_click is offered')
await new Promise((r) => setTimeout(r, 1500))

const read = await tool('browser_open', { url: 'https://teams.microsoft.com/v2/', wait_seconds: 5 })
check(read.includes('nine review findings') && !read.includes('Lee mentioned you'), 'browser_open reads the main part')
const tabs = ctx.pages().filter((p) => p.url().startsWith('https://teams.microsoft.com'))
check(tabs.length === 1, `one Teams tab of its own (${tabs.length})`)
check((await tool('browser_run', { js: '1' })).startsWith('ERROR') , 'browser_run says to use browser_click')
const c = await tool('browser_click', { target: 'Reply' })
check(c.startsWith('Clicked "Reply"'), 'browser_click')
const t = await tool('browser_type', { text: 'Approved, thanks!\n🤖 Posted by Claude on my behalf', send: true })
check(t.startsWith('Typed and sent') && t.includes('Me: Approved, thanks!'), 'browser_type types and sends: ' + t.slice(0, 80))
const again = await tool('browser_open', { url: 'https://teams.microsoft.com/v2/', wait_seconds: 5 })
check(ctx.pages().filter((p) => p.url().startsWith('https://teams.microsoft.com')).length === 1, 'the same tab is reused')
// Stuck on the loading screen: reloaded by itself, then read.
splash = 1
const stuck = await tool('browser_open', { url: 'https://teams.microsoft.com/l/message/123', wait_seconds: 5 })
check(stuck.includes('nine review findings'), 'stuck loading: reloaded, then read: ' + stuck.slice(0, 160))
// Still stuck after the reload: its cache cleared and reloaded, then read.
splash = 2
const stuck2 = await tool('browser_open', { url: 'https://teams.microsoft.com/l/message/124', wait_seconds: 5 })
check(stuck2.includes('nine review findings'), 'stuck through a reload: cache cleared, then read: ' + stuck2.slice(0, 160))
check(ctx.pages().filter((p) => p.url().startsWith('https://teams.microsoft.com')).length === 1, 'still one Teams tab after recovering')
// A Teams link read from the page: its web address, never the desktop-app launcher.
const viaPage = await tool('browser_open', { url: 'https://teams.microsoft.com/l/message/125', wait_seconds: 5 })
check(viaPage.includes('nine review findings') && !viaPage.includes('Stay better connected') && launched === 0, `a Teams link opens in the web app, not the desktop launcher (launcher hits ${launched}): ` + viaPage.slice(0, 120))
// Landed on the launcher anyway (Teams sent it there): on to the web app by itself.
await teamsTab().goto('https://teams.microsoft.com/l/message/126')
const escaped = await tool('browser_open', { url: 'https://teams.microsoft.com/v2/?desktop=1', wait_seconds: 5 })
check(escaped.includes('nine review findings') && !teamsTab().url().includes('/dl/launcher/'), 'from the desktop launcher on to the web app: ' + escaped.slice(0, 100) + ' at ' + teamsTab().url().slice(0, 60))
// A send that does not arrive: said so, not "sent".
await tool('browser_click', { target: 'Reply' })
const lost = await tool('browser_type', { text: 'DROPME please', send: true })
check(lost.startsWith('ERROR') && lost.includes('Do not send it again'), 'a send that does not show is reported')
// A file to the reply box.
writeFileSync(`${data}/gcp-cost-dashboard.json`, '{"daily": 6.7}')
await tool('browser_open', { url: 'https://teams.microsoft.com/v2/', wait_seconds: 5 })
await tool('browser_click', { target: 'Reply' })
const att = await tool('browser_attach', { path: `${data}/gcp-cost-dashboard.json` })
check(att.startsWith('Attached gcp-cost-dashboard.json') && att.includes('14 bytes'), 'browser_attach: the file in the reply box: ' + att.slice(0, 120))
// An editor that takes only a paste: the text still goes in, and is sent.
await tool('browser_open', { url: 'https://teams.microsoft.com/l/message/paste-only', wait_seconds: 5 })
await tool('browser_click', { target: 'Reply' })
const pasted = await tool('browser_type', { text: 'Pasted reply', send: true })
check(pasted.startsWith('Typed and sent') && pasted.includes('Me: Pasted reply'), 'an editor that takes only a paste: ' + pasted.slice(0, 80))
// Posting: one call to Teams' message service, into the thread the link points to.
const thread = 'https://teams.microsoft.com/l/message/19:abc@thread.skype/1796293294966?tenantId=t&parentMessageId=1796293294966&channelName=ci'
const posted = await tool('browser_post', { url: thread, text: 'Review: changes requested.\n🤖 Posted by Claude on my behalf' })
const p0 = posts.at(-1)
check(posted.startsWith('Posted (posted directly)') && !!p0 && p0.path.endsWith('/v1/users/ME/conversations/19:abc@thread.skype;messageid=1796293294966/messages') && /^Bearer ic3-\d+$/.test(p0.auth) && p0.body.content.includes('<p>Review: changes requested.</p>'), 'browser_post: posted directly into the thread: ' + posted.slice(0, 80) + ' ' + JSON.stringify(p0 ?? {}).slice(0, 160))
// A channel's link: a new post in that channel.
const newPost = await tool('browser_post', { url: 'https://teams.microsoft.com/l/channel/19%3Aabc%40thread.tacv2/ci-builds?groupId=g&tenantId=t', text: 'Review request: PR 241' })
check(newPost.includes('new post in the channel') && posts.at(-1)!.path.endsWith('/conversations/19:abc@thread.tacv2/messages'), 'browser_post: a new post from a channel link: ' + newPost.slice(0, 90))
const newId = newPost.match(/\(message (\d+)\)/)?.[1]
check(!!newId && newPost.includes(`Its link: https://teams.microsoft.com/l/message/19%3Aabc%40thread.tacv2/${newId}?tenantId=t&groupId=g&parentMessageId=${newId}`), 'browser_post: the new post\'s own link: ' + newPost.slice(-190))
// The service says no: typed in the page instead, and still sent.
const typedPost = await tool('browser_post', { url: 'https://teams.microsoft.com/l/message/19:nodirect@thread.skype/5?parentMessageId=5', text: 'Fallback reply' })
check(typedPost.startsWith('Posted (typed and sent in the page)'), 'browser_post: typed when the direct call fails: ' + typedPost.slice(0, 100))
// Stored, but answered 502: found in the conversation, posted once, never typed.
const flaky = await tool('browser_post', { url: 'https://teams.microsoft.com/l/message/19:flaky@thread.skype/7?parentMessageId=7', text: 'Once only' })
const flakyPosts = posts.filter((p) => p.path.includes('flaky'))
check(flaky.startsWith('Posted (posted directly)') && flakyPosts.length === 1, `a 502 for a stored post: exactly one message (${flakyPosts.length}): ` + flaky.slice(0, 90))
// 403: not allowed there; an error, not typed in the page.
const forbidden = await tool('browser_post', { url: 'https://teams.microsoft.com/l/message/19:forbidden@thread.skype/8?parentMessageId=8', text: 'Should not go' })
check(forbidden.startsWith('ERROR') && forbidden.includes('not allowed') && !forbidden.includes('typed'), 'a 403 on a post: an error, never typed: ' + forbidden.slice(0, 120))
// An editor that takes only real keystrokes, opened by a "link" the page's
// code does not list: both done for real (Chrome's DevTools protocol).
await tool('browser_open', { url: 'https://teams.microsoft.com/l/message/keys-only', wait_seconds: 5 })
const opened = await tool('browser_click', { target: 'Start a post' })
check(opened.startsWith('Clicked'), 'a real click by accessible name: ' + opened.slice(0, 80))
const keys = await tool('browser_type', { text: 'Real keys reply', send: true })
check(keys.startsWith('Typed and sent') && keys.includes('Me: Real keys reply'), 'real keystrokes when the page way fails: ' + keys.slice(0, 100))
// Not in the page's code by that name: found by its accessible name, a real click.
await tool('browser_open', { url: 'https://teams.microsoft.com/v2/', wait_seconds: 5 })
const shot = await tool('browser_screenshot', {})
const shotPath = shot.match(/: (\S+\.png)/)?.[1] ?? ''
check(shotPath !== '' && readFileSync(shotPath).subarray(1, 4).toString() === 'PNG', 'browser_screenshot: a PNG of the Teams tab: ' + shot.slice(0, 90))
// Its Teams tab closed meanwhile (the user closed its window): a fresh one.
for (const pg of ctx.pages().filter((p) => p.url().startsWith('https://teams.microsoft.com'))) await pg.close()
const reopened = await tool('browser_open', { url: 'https://teams.microsoft.com/v2/', wait_seconds: 5 })
check(reopened.includes('nine review findings'), 'a closed Teams tab: a fresh one, no "No tab with id": ' + reopened.slice(0, 80))
// Reconnect: a new tab, loaded; still one.
const re = await tool('browser_reset', {})
check(re.includes('Teams reconnected') && ctx.pages().filter((p) => p.url().startsWith('https://teams.microsoft.com')).length === 1, 'browser_reset: one new Teams tab: ' + re.slice(0, 160) + ' tabs=' + ctx.pages().length)
// A thread through Teams' message service: its root post, then the replies, oldest first.
const threadLink = 'https://teams.microsoft.com/l/message/19:ci@thread.tacv2/1796300000001?parentMessageId=1796300000000'
const th = await tool('browser_open', { url: threadLink, wait_seconds: 5 })
check(/Root post[\s\S]*First reply[\s\S]*Second reply/.test(th) && th.includes("from Teams' message service"), 'a thread read through the message service, root first: ' + th.slice(0, 200))
// A real @mention of someone in the thread, and clickable links; a name not there stays plain.
const mention = await tool('browser_post', { url: threadLink, text: '@[Kim] please review https://github.com/acme/api/pull/7. See [the build](https://ci.example.com/job/7). Thanks @[Nobody Here]' })
const pm = posts.at(-1)!
const mentions = JSON.parse(pm.body.properties?.mentions ?? '[]')
check(mention.includes('Mentioned Kim') && mention.includes('plain names (no ping): Nobody Here')
  && pm.body.content.includes('itemtype="http://schema.skype.com/Mention" itemid="0">Kim</span>') && mentions[0]?.mri === '8:orgid:kim-id'
  && pm.body.content.includes('<a href="https://github.com/acme/api/pull/7" title="https://github.com/acme/api/pull/7">https://github.com/acme/api/pull/7</a>.')
  && pm.body.content.includes('<a href="https://ci.example.com/job/7" title="https://ci.example.com/job/7">the build</a>') && pm.body.content.includes('@Nobody Here'),
  'browser_post: a real @mention and clickable links: ' + mention.slice(0, 140) + ' ' + pm.body.content.slice(0, 200))
// The channel and its team mentioned by name.
const chan = await tool('browser_post', { url: threadLink, text: 'Hi @[channel] and @[Platform], please look.' })
const cm = JSON.parse(posts.at(-1)!.body.properties?.mentions ?? '[]')
check(cm.length === 2 && cm[0]?.mentionType === 'channel' && cm[0]?.mri === '19:ci@thread.tacv2' && cm[0]?.displayName === 'ci-builds' && posts.at(-1)!.body.content.includes('itemid="0">ci-builds</span>')
  && cm[1]?.mentionType === 'team' && cm[1]?.mri === '19:team@thread.tacv2',
  'browser_post: a channel and its team mentioned: ' + chan.slice(0, 100) + ' ' + JSON.stringify(cm))
// A channel whose details are refused: mentioned by the name in its link,
// and the answer says why another name was not found.
const quiet = await tool('browser_post', { url: 'https://teams.microsoft.com/l/channel/19%3Aquiet%40thread.tacv2/release-notes?groupId=g', text: 'Hi @[release-notes] and @[Nobody Here], please look.' })
const qm = JSON.parse(posts.at(-1)!.body.properties?.mentions ?? '[]')
check(qm.length === 1 && qm[0]?.mentionType === 'channel' && qm[0]?.mri === '19:quiet@thread.tacv2' && qm[0]?.displayName === 'release-notes'
  && quiet.includes('plain names (no ping): Nobody Here') && quiet.includes('could not be loaded (HTTP 403)'),
  'browser_post: a channel named by its link when its details are refused: ' + quiet.slice(0, 260) + ' ' + JSON.stringify(qm))
// Someone who has not written there, found in the directory by their exact
// name; the team mentioned without its details (Graph, from the link's groupId);
// two people of one name stay plain, and say so.
const dir = await tool('browser_post', { url: 'https://teams.microsoft.com/l/channel/19%3Aquiet%40thread.tacv2/release-notes?groupId=g-quiet&teamName=Release', text: '@[Ronny Lee] and @[Release], please look. cc @[Sam Park]' })
const dm = JSON.parse(posts.at(-1)!.body.properties?.mentions ?? '[]')
check(dm.length === 2 && dm[0]?.mri === '8:orgid:ronny-id' && dm[0]?.mentionType === 'person' && dm[0]?.displayName === 'Ronny Lee'
  && dm[1]?.mentionType === 'team' && dm[1]?.mri === '19:quietteam@thread.tacv2' && dm[1]?.displayName === 'Release'
  && dir.includes('plain names (no ping): Sam Park') && dir.includes('More than one person in the directory is named Sam Park'),
  'browser_post: a person from the directory, the team via Graph, one name shared by two: ' + dir.slice(0, 300) + ' ' + JSON.stringify(dm))
// The directory refused: said, with its status.
graphDown = true
const noDir = await tool('browser_post', { url: threadLink, text: 'Hi @[Ronny Lee].' })
graphDown = false
check(noDir.includes('plain names (no ping): Ronny Lee') && noDir.includes('The directory lookup did not work (HTTP 403)'),
  'browser_post: the directory refused, and said: ' + noDir.slice(0, 260))
// A message link's channelName names the channel too, besides its real name.
const byName = await tool('browser_post', { url: threadLink + '&channelName=ci-builds-old&teamName=Platform', text: 'Hi @[ci-builds-old] and @[Nobody], please look.' })
const bn = JSON.parse(posts.at(-1)!.body.properties?.mentions ?? '[]')
check(bn.length === 1 && bn[0]?.mentionType === 'channel' && bn[0]?.displayName === 'ci-builds' && byName.includes('This channel is named "ci-builds" in Teams.'),
  'browser_post: the link\'s channelName, and the channel\'s real name said: ' + byName.slice(0, 260) + ' ' + JSON.stringify(bn))
// No name of its own: the link's name is used, and the answer says Teams gave none.
const plainCh = await tool('browser_post', { url: 'https://teams.microsoft.com/l/channel/19%3Aplain%40thread.tacv2/shr-team-x?groupId=g', text: 'Hi @[shr-team-x] and @[Nobody].' })
const pc = JSON.parse(posts.at(-1)!.body.properties?.mentions ?? '[]')
check(pc.length === 1 && pc[0]?.displayName === 'shr-team-x' && plainCh.includes('no name of its own'),
  'browser_post: a channel with no name of its own, named by its link: ' + plainCh.slice(0, 260) + ' ' + JSON.stringify(pc))
// A Bearer refused once: read again and tried again, no reload.
let before = loads
reject = 1
const re401 = await tool('browser_open', { url: threadLink, wait_seconds: 5 })
check(re401.includes('Second reply') && reject === 0 && loads === before, `401, then 200 after reading the sign-in again (loads ${loads - before}): ` + re401.slice(0, 100))
// The token expired: the tab reloaded once for a fresh one, then read.
await teamsTab().evaluate(() => { for (const k of Object.keys(localStorage)) if (k.includes('accesstoken')) { const v = JSON.parse(localStorage.getItem(k)!); v.expiresOn = '1000'; localStorage.setItem(k, JSON.stringify(v)) } })
before = loads
const expired = await tool('browser_open', { url: threadLink, wait_seconds: 5 })
check(expired.includes('Second reply') && loads === before + 1, `an expired token: one reload, then read (loads ${loads - before}): ` + expired.slice(0, 100))
// Older Teams (only a skypetoken): still posts directly.
scheme = 'skype'
await teamsTab().reload()
const old = await tool('browser_post', { url: thread, text: 'Old scheme reply' })
check(old.startsWith('Posted (posted directly)') && posts.at(-1)!.auth === 'skypetoken=eyJfake.token.sig', 'the skypetoken scheme as a fallback: ' + old.slice(0, 80) + ' ' + posts.at(-1)!.auth)
scheme = 'bearer'
// Teams stuck on "Almost there…": posting and reading through the message
// service still work (the page is not needed), with no new window.
almost = true
await teamsTab().reload()
const windows = ctx.pages().length
const stuckPost = await tool('browser_post', { url: thread, text: 'Posted while the page loads' })
check(stuckPost.startsWith('Posted (posted directly)') && posts.at(-1)!.body.content.includes('Posted while the page loads'), 'a post while the page is stuck on its splash: ' + stuckPost.slice(0, 80))
const stuckRead = await tool('browser_open', { url: threadLink, wait_seconds: 5 })
check(stuckRead.includes('Second reply') && ctx.pages().length === windows, 'a thread read while the page is stuck on its splash, no new window: ' + stuckRead.slice(0, 80))
// A link Teams never gave: refused, the tab left alone.
const madeUp = await tool('browser_open', { url: 'https://teams.microsoft.com/v2/#chat=release-team/msg=lee-1201', wait_seconds: 5 })
check(madeUp.startsWith('ERROR') && madeUp.includes('Never build a link yourself'), 'a made-up Teams link is refused: ' + madeUp.slice(0, 100))
const api = (path: string) => fetch(`http://127.0.0.1:3399${path}`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: '{}' }).then((r) => r.json())
const conns = await api('/api/browser/connections')
check(conns[0]?.name === 'Teams' && conns[0]?.ok === true, 'Test (no AI): Teams connected ' + JSON.stringify(conns))
// The Teams Activity watch (auto review), read by awak without AI.
let w: any
// The test's own tool calls hold the Teams tab (as a chat's turn would) for 90 s after the last one.
for (let i = 0; i < 60 && !w?.last; i++) { await new Promise((r) => setTimeout(r, 3000)); w = (await api('/api/state')).watches?.find((x: any) => x.name === 'Teams Activity') }
check(!!w?.last && !w.problem && w.started, 'Activity watch looked, no problem: ' + JSON.stringify({ last: w?.last, problem: w?.problem, started: w?.started }))
const seenLink = (w?.seen ?? []).some((l: string) => l.includes('— link: https://teams.microsoft.com/l/message/19%3Aci%40thread.tacv2/1796300000001?parentMessageId=1796300000000'))
check(seenLink, 'Activity from the message service, each item with its real link: ' + JSON.stringify(w?.seen ?? []).slice(0, 200))
mcp.kill(); await ctx.close(); teams.stop(true)
