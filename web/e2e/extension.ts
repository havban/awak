// The "awak for Teams" Chrome extension against a real awak (e2e/extension.sh
// starts it): a fake Teams page stands in for teams.microsoft.com.
import { chromium } from 'playwright'
import { spawn } from 'node:child_process'
import { readFileSync } from 'node:fs'
const [ext, data, bin] = process.argv.slice(2)
const html = readFileSync(new URL('./fake-teams.html', import.meta.url), 'utf8')
const token = readFileSync(`${data}/web-token`, 'utf8').trim()
const ctx = await chromium.launchPersistentContext(`${data}/chrome`, { executablePath: process.env.AWAK_E2E_CHROME, headless: false, args: ['--headless=new', `--disable-extensions-except=${ext}`, `--load-extension=${ext}`] })
await ctx.route('https://teams.microsoft.com/**', (r) => r.fulfill({ contentType: 'text/html', body: html }))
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
const api = (path: string) => fetch(`http://127.0.0.1:3399${path}`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: '{}' }).then((r) => r.json())
const conns = await api('/api/browser/connections')
check(conns[0]?.name === 'Teams' && conns[0]?.ok === true, 'Test (no AI): Teams connected ' + JSON.stringify(conns))
// The Teams Activity watch (auto review), read by awak without AI.
let w: any
for (let i = 0; i < 30 && !w?.last; i++) { await new Promise((r) => setTimeout(r, 3000)); w = (await api('/api/state')).watches?.find((x: any) => x.name === 'Teams Activity') }
check(!!w?.last && !w.problem && w.started, 'Activity watch looked, no problem: ' + JSON.stringify({ last: w?.last, problem: w?.problem, started: w?.started }))
mcp.kill(); await ctx.close()
