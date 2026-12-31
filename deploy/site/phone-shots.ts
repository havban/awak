// The phone pictures of the site (img/phone-*.png), from made-up data:
//   bun deploy/site/phone-shots.ts <awak binary> <output folder>
// (see docs/releasing.md for the other pictures).
import { chromium } from '../../web/node_modules/playwright'
import { spawn, spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, writeFileSync, rmSync } from 'node:fs'
import { join } from 'node:path'
const [bin, out] = process.argv.slice(2), port = 20000 + Math.floor(Math.random() * 9000)
const data = mkdtempSync('/tmp/aws-'), base = `http://127.0.0.1:${port}`
const env = { PATH: '/usr/bin:/bin', HOME: data, AWAK_CLAUDE: '/bin/false', AWAK_DATA: data, AWAK_BIND: `127.0.0.1:${port}`, SHELL: '/bin/false', JIRA_URL: 'http://127.0.0.1:1', TZ: 'UTC' }
const now = new Date().toISOString(), ago = (m: number) => new Date(Date.now() - m * 60000).toISOString()
const traits = { verbosity: 5, formality: 5, warmth: 5, directness: 5, humor: 2, updates: 5 }
const crew = (id: string, name: string, gender: string, preset: string, look: number) => ({ id, name, gender, preset, traits, cwd: data, model: null, permission_mode: 'default', desk: 'd' + id, created_at: ago(900), look })
const ws = (id: string, name: string, x: object) => ({ id, name, cwd: data, kind: 'chat', permission_mode: 'default', status: 'idle', created_at: ago(500), updated_at: now, ...x })
const job = (id: string, c: string, title: string, worker: string) => ({ id, crew: c, title, prompt: title, column: 'doing', worker, created_at: ago(80), started_at: ago(60) })
const crews = [crew('c1', 'Rina', 'female', 'Professional', 0), crew('c2', 'Kai', 'male', 'Straight shooter', 0)]
const spaces = [ws('dc1', 'rina', { crew: 'c1' }), ws('dc2', 'kai', { crew: 'c2' }),
  ws('w1', 'rina-tests', { crew: 'c1', job: 'j1', status: 'working', activity: 'Editing tests/cart.rs' }), ws('w2', 'rina-limit', { crew: 'c1', job: 'j2', status: 'working', activity: 'Running cargo test' }),
  ws('w3', 'kai-tz', { crew: 'c2', job: 'j3', status: 'working', activity: 'Reading src/time.rs' }), ws('r1', 'review api#91', { review: true, status: 'working', activity: 'Reading the diff' }),
  ws('in', 'inbox', {})]
const jobs = [job('j1', 'c1', 'Write tests for the discount field', 'w1'), job('j2', 'c1', 'Add rate limiting to the cart API', 'w2'), job('j3', 'c2', 'Fix the flaky timezone test', 'w3')]
const rev = (repo: string, number: number, title: string, author: string, state: string, x: object) => ({ url: `https://github.com/${repo}/pull/${number}`, repo, number, title, author, state, started_at: ago(50), updated_at: ago(5), rounds: [], ...x })
const reviews = [rev('acme/api', 91, 'Bump axum', 'sam', 'reviewing', { workspace: 'r1' }), rev('acme/web-app', 219, 'Add retry to the upload client', 'dana', 'waiting_fix', { blockers: [1, 3] })]
writeFileSync(join(data, 'crews.json'), JSON.stringify(crews)); writeFileSync(join(data, 'workspaces.json'), JSON.stringify([...spaces.slice(0, 2), spaces.at(-1)]))
mkdirSync(join(data, 'logs'), { recursive: true })
const said = `**Needs you (2)**
- Dana asks for a CSV export of the orders page: my draft waits for your OK
- Lee asks why the nightly build failed: my draft waits for your OK

**Running (4)**
- Rina: tests for the discount field, 12m
- Rina: rate limiting for the cart API, 8m
- Kai: the flaky timezone test, 5m
- Review of api#91, reading the diff

**Waiting**
- web-app#219: the author's fixes, 1 of 3 comments open`
writeFileSync(join(data, 'logs', 'in.jsonl'), [
  { type: 'awak_user', text: 'status', ts: ago(1) },
  { type: 'assistant', message: { content: [{ type: 'text', text: said }] }, ts: now },
  { type: 'result', subtype: 'success', result: said, ts: now },
].map((e) => JSON.stringify(e)).join('\n') + '\n')
const srv = spawn(bin, ['serve'], { env, stdio: 'ignore' })
let browser: any
try {
  for (let i = 0; i < 100 && !(await fetch(base).then(() => true, () => false)); i++) await Bun.sleep(100)
  const token = spawnSync(bin, ['token'], { env }).stdout.toString().trim()
  const d = (...a: string[]) => { const r = spawnSync(bin, ['reply', 'draft', ...a], { env }); if (r.status) console.log(r.stderr.toString()) }
  d('--link', 'https://acme.slack.com/archives/C1/p2', '--app', 'slack', '--from', 'Dana', '--message', 'Could someone add a CSV export to the orders page?', '--text', "Sure, I'll take it.", '--job', 'CSV export for orders', '--job-prompt', 'Add a CSV export button to the orders page.')
  d('--link', 'https://teams.microsoft.com/l/message/1', '--app', 'teams', '--from', 'Lee', '--message', 'Can you check why the nightly build failed?', '--text', 'On it: the cache step timed out, rerunning now.')
  browser = await chromium.launch()
  const page = await browser.newPage({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, hasTouch: true, isMobile: true, timezoneId: 'UTC' })
  await page.route('**/api/state', async (r: any) => {
    const res = await r.fetch()
    if (!res.ok()) return r.fulfill({ response: res }) // not signed in yet
    const j = await res.json()
    j.host = 'studio'; j.jobs = jobs; j.reviews = reviews
    j.workspaces = [...spaces, ...j.workspaces.filter((w: any) => !spaces.some((s) => s.id === w.id))]
    j.settings = { ...j.settings, review_inbox: true }
    await r.fulfill({ response: res, json: j })
  })
  await page.goto(base); await page.fill('input', token); await page.keyboard.press('Enter'); await page.waitForTimeout(1500)
  for (const b of await page.locator('.toast button').all()) await b.click().catch(() => {})
  await page.goto(base + '/replies'); await page.waitForTimeout(1200); await page.screenshot({ path: join(out, 'phone-replies.png') })
  await page.goto(base); await page.waitForTimeout(1200)
  if (await page.locator('.shell.nav').count() === 0) await page.locator('button.menu').first().click().catch(() => {})
  await page.locator('button:has-text("What\'s new") + button').first().click({ timeout: 2000 }).catch(() => {})
  await page.waitForTimeout(600); await page.evaluate(() => (document.activeElement as HTMLElement)?.blur()); await page.screenshot({ path: join(out, 'phone-home.png') })
  await page.locator('text=Concierge').first().click(); await page.waitForTimeout(1500)
  await page.evaluate(() => (document.activeElement as HTMLElement)?.blur()); await page.screenshot({ path: join(out, 'phone-concierge.png') })
} finally { await browser?.close(); srv.kill(); await Bun.sleep(500); spawnSync('pkill', ['-f', '--', `pty-host --dir ${data}`]); rmSync(data, { recursive: true, force: true }) }
