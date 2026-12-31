// The web app against a real awak server, in a real browser: what a
// release must not break. Run before releasing:
//   cd web && bun run e2e            (uses ../target/deploy/awak, as `cargo test --profile deploy` builds it)
//   AWAK_BIN=/path/to/awak bun run e2e
// It starts `awak serve` on a scratch data folder, signs in, and checks the
// sidebar (Reviews, Slack/Teams), Settings (sections, saving), the Replies
// page (a job request, Discard) and that no page scrolls sideways on a phone.
import { chromium, type Page } from 'playwright'
import { spawn, spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

const bin = process.env.AWAK_BIN ?? resolve(import.meta.dir, '../../target/deploy/awak')
// 20000–29999: no port Chrome refuses as unsafe (6000–6999 holds several, e.g. 6697).
const port = 20000 + Math.floor(Math.random() * 10000)
// A short path: awak's socket lives in it (Unix sockets allow ~100 chars).
const data = mkdtempSync(join(tmpdir(), 'awe-'))
// Jira credentials for another site (nothing is read from Jira here), and no
// login shell to look in: the token must never reach the web app.
const JIRA_SECRET = 'e2e-jira-s3cret-token'
const env = { ...process.env, AWAK_DATA: data, AWAK_BIND: `127.0.0.1:${port}`, JIRA_TOKEN: JIRA_SECRET, JIRA_USER: 'dana@example.com', JIRA_URL: 'http://127.0.0.1:1', JENKINS_USER: 'dana', JENKINS_TOKEN: 'j3nkins-t0k', SHELL: '/bin/false' }
const base = `http://127.0.0.1:${port}`
let failures = 0

function check(ok: boolean, what: string) {
  console.log(`${ok ? '✓' : '✗'} ${what}`)
  if (!ok) failures++
}

async function api(token: string, method: string, path: string, body?: unknown) {
  const r = await fetch(base + path, { method, headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: body ? JSON.stringify(body) : undefined })
  return r.json().catch(() => null)
}

// A git repo with two plugins (plugins/hello, plugins/echo): shell scripts
// that answer `initialize` with the version in their folder, so nothing is built.
const pluginRepo = join(data, 'plugin-repo')
const RUN = String.raw`#!/bin/sh
v=$(cat version 2>/dev/null)
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":"awak-plugin/1","version":"%s","contributes":{}}}\n' "$id" "$v" ;;
    *'"method":"shutdown"'*) exit 0 ;;
    *) [ -n "$id" ] && printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
  esac
done
`
function pluginGit(...args: string[]): string {
  const r = spawnSync('git', ['-c', 'user.name=Test', '-c', 'user.email=test@example.com', '-c', 'commit.gpgsign=false', '-c', 'core.hooksPath=/dev/null', ...args], { cwd: pluginRepo })
  if (r.status !== 0) throw new Error(`git ${args.join(' ')}: ${r.stderr}`)
  return r.stdout.toString().trim()
}
function pluginFiles(name: string, version: string) {
  const dir = join(pluginRepo, 'plugins', name)
  mkdirSync(dir, { recursive: true })
  writeFileSync(join(dir, 'plugin.json'), JSON.stringify({ name, command: './run.sh', description: `The ${name} test plugin` }))
  writeFileSync(join(dir, 'run.sh'), RUN)
  chmodSync(join(dir, 'run.sh'), 0o755)
  writeFileSync(join(dir, 'version'), version)
}
function commitAll(msg: string): string {
  pluginGit('add', '-A')
  pluginGit('commit', '-q', '-m', msg)
  return pluginGit('rev-parse', 'HEAD')
}

async function noSideScroll(page: Page, what: string) {
  const over = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1)
  check(!over, `${what}: no sideways scroll on a phone`)
}

// Last run's Teams error, saved: at launch it must show as connecting, not as that error.
writeFileSync(join(data, 'pagewatches.json'), JSON.stringify([{ id: 'w1', workspace: 'inbox', name: 'Teams Activity', url: 'https://teams.microsoft.com/v2/', prompt: 'Handle it.', every: 5, next: null, seen: [], started: true, waiting: [], problem: 'Teams does not finish loading (last run)', last: '2026-12-01T10:00:00Z', checking: false }]))
// A crew member whose finished job's worktree has an uncommitted file (the
// server keeps it), in a real git repository, and a running job on its own branch.
const git = (cwd: string, ...args: string[]) => spawnSync('git', ['-c', 'user.name=T', '-c', 'user.email=t@example.com', '-c', 'commit.gpgsign=false', '-c', 'init.defaultBranch=main', ...args], { cwd })
const repo = join(data, 'shop')
mkdirSync(repo)
git(repo, 'init', '-q')
writeFileSync(join(repo, 'README.md'), '# shop\n')
git(repo, 'add', '.')
git(repo, 'commit', '-qm', 'first')
const tree = (id: string, slug: string) => ({ repo, path: join(data, 'worktrees', `shop-${id}`), cwd: join(data, 'worktrees', `shop-${id}`), branch: `awak/${id}-${slug}`, base: 'main', dirty: 0, ahead: 0, unpushed: 0, removed: false })
const kept = tree('k1a2b3', 'draft-the-cart')
git(repo, 'worktree', 'add', '-q', '-b', kept.branch, kept.path, 'main')
writeFileSync(join(kept.path, 'cart.rs'), 'struct Cart;\n')
const now = new Date().toISOString()
// (Rina and her jobs are written with the budget ones below.)
const treeJobs = [
  { id: 'k1a2b3c4', crew: 'c1', title: 'Draft the cart', prompt: 'Draft it.', column: 'done', result: 'Drafted the cart.', created_at: now, finished_at: now, worktree: null, tree: kept },
  { id: 'p9q8r7s6', crew: 'c1', title: 'Ship the docs', prompt: 'Ship them.', column: 'done', result: 'Pushed.', created_at: now, finished_at: now, worktree: null, tree: { ...tree('p9q8r7', 'ship-the-docs'), removed: true, ahead: 1 } },
]
// Repetitive work: the same ask in three repositories' chats (two finished),
// and a playbook learned before, with repositories left to do.
const src = mkdtempSync(join(tmpdir(), 'awr-'))
const chats = ['shop', 'shop-api', 'billing'].map((r, i) => {
  mkdirSync(join(src, r, '.git'), { recursive: true })
  return { id: `rep${i}`, name: `upgrade-${r}`, cwd: join(src, r), kind: 'chat', permission_mode: 'default', status: 'stopped', preview: i < 2 ? 'Upgraded; tests pass.' : '', created_at: now, updated_at: now }
})
for (const r of ['search', 'mail']) mkdirSync(join(src, r, '.git'), { recursive: true })
mkdirSync(join(data, 'prompts'), { recursive: true })
chats.forEach((c, i) => writeFileSync(join(data, 'prompts', `${c.id}.jsonl`), JSON.stringify({ text: `Upgrade the http client to 1.x in ${['shop', 'shop-api', 'billing'][i]} and fix its callers`, seq: 1797000000000000 + i }) + '\n'))
writeFileSync(join(data, 'learned.md'), `---\nname: upgrade-http-client\ndescription: Upgrades the HTTP client and fixes its callers.\nparam.version: The version | 1.7.0\nlearned_usd: 2.05\ntodo:\n  - ${join(src, 'search')}\n  - ${join(src, 'mail')}\n---\n## Bump it\n@run: echo bump {version}\n\n## Check\n@gate\nRun the tests.\n`)
spawnSync(bin, ['playbook', 'import', join(data, 'learned.md')], { env })
// Budgets: a chat paused at awak's day budget (a message waiting), and a
// crew member's job paused at its own budget before it started.
const at = new Date().toISOString()
const day = at.slice(0, 10)
const wsRow = (id: string, name: string, extra: object) => ({ id, name, cwd: data, kind: 'chat', permission_mode: 'default', status: 'idle', created_at: at, updated_at: at, ...extra })
// One workspaces.json: the repetitive work's chats and the budget ones.
writeFileSync(join(data, 'workspaces.json'), JSON.stringify([
  ...chats,
  wsRow('budgetchat', 'budget-chat', { budget_pause: { scope: 'day', what: "awak's budget for today", limit: 1, used: 1.2, day, held: [['Run the tests again', 'reviewer']] } }),
  wsRow('deskr', 'rina', { crew: 'c1' }),
]))
writeFileSync(join(data, 'crews.json'), JSON.stringify([{ id: 'c1', name: 'Rina', gender: 'female', preset: 'Balanced', traits: { verbosity: 5, formality: 5, warmth: 5, directness: 5, humor: 2, updates: 5 }, cwd: repo, model: null, permission_mode: 'default', desk: 'deskr', created_at: at }]))
writeFileSync(join(data, 'jobs.json'), JSON.stringify([{ id: 'jb1', crew: 'c1', title: 'Port the parser', prompt: 'Port the parser', column: 'backlog', created_at: at, budget: 2, paused: { scope: 'job:jb1', what: "this job's budget", limit: 2, used: 2.3, day } }, ...treeJobs]))
// Reviews: one that Jenkins failed (the user picks what now), one that ran
// here as no job was set; and a Jenkins with one job, for the connection test.
const reviewRow = (n: number, state: string, run: object) => ({ url: `https://github.com/acme/shop/pull/${n}`, repo: 'acme/shop', number: n, title: `Change ${n}`, author: 'lee', workspace: null, state, started_at: at, updated_at: at, run: { at, ...run } })
writeFileSync(join(data, 'reviews.json'), JSON.stringify([
  reviewRow(71, 'reviewing', { on: 'jenkins', phase: 'failed', note: 'the run failed twice', link: 'https://ci.example.com/job/review/5/' }),
  reviewRow(72, 'waiting_fix', { on: 'local', phase: 'done', note: 'no Jenkins job is set in Settings' }),
]))
const jenkinsStarts: string[] = []
let jenkinsAuth = ''
const jenkinsLog = 'the first line\n' + '\x1b[8mha:////4AAAA==\x1b[0ma line of the log\n'.repeat(5000) + '\x1b[32mthe newest line\x1b[0m\n'
const jenkins = Bun.serve({ port: 0, hostname: '127.0.0.1', fetch(r) {
  const path = new URL(r.url).pathname
  jenkinsAuth = atob((r.headers.get('authorization') ?? '').replace('Basic ', ''))
  if (r.method === 'POST') { jenkinsStarts.push(path); return new Response('') }
  // Its run 12: a log longer than what is first read of it, until stopped.
  if (path === '/job/review/12/api/json') return Response.json({ fullDisplayName: 'review #12', building: !jenkinsStarts.length, result: jenkinsStarts.length ? 'ABORTED' : null, timestamp: Date.now() - 65000, estimatedDuration: 140000, duration: 70000, actions: [{ parameters: [{ name: 'PR_URL', value: 'https://github.com/acme/web/pull/412' }] }] })
  if (path === '/job/review/12/wfapi/describe') return Response.json({ stages: [{ name: 'Checkout', status: 'SUCCESS', durationMillis: 4000 }, { name: 'Read the change', status: 'IN_PROGRESS', durationMillis: 61000 }] })
  if (path === '/job/review/12/logText/progressiveText') return new Response(jenkinsLog.slice(Number(new URL(r.url).searchParams.get('start'))), { headers: { 'X-Text-Size': String(jenkinsLog.length), 'Content-Type': 'text/plain' } })
  if (path !== '/job/review/api/json') return new Response('', { status: 404 })
  return Response.json({ fullDisplayName: 'review', buildable: true, builds: [], property: [{ parameterDefinitions: ['PR_URL', 'HEAD_SHA', 'MODEL', 'EFFORT'].map((name) => ({ name })) }] })
} })
// Terminal workspaces: a fake claude, its own config folder (trusting the
// folder it runs in) and a PATH with no tmux anywhere on it.
const termDir = join(data, 'termwork')
const claudeCfg = join(data, 'claude-cfg')
mkdirSync(termDir, { recursive: true })
mkdirSync(claudeCfg, { recursive: true })
writeFileSync(join(claudeCfg, '.claude.json'), JSON.stringify({ projects: { [termDir]: { hasTrustDialogAccepted: true } } }))
const fakeClaude = join(data, 'fake-claude')
writeFileSync(fakeClaude, String.raw`#!/bin/bash
stty raw -echo
p() { printf '%s\r\n' "$@"; }
p "╭────────────╮" "│ >          │" "╰────────────╯" "? for shortcuts"
for a in "$@"; do [ "$a" = "--remote-control" ] && p "/remote-control is active · Continue here, on your phone, or at https://claude.ai/code/session_01E2eRemote7"; done
line=""
while c=$(dd bs=1 count=1 2>/dev/null); do
  if [ "$c" = $'\r' ]; then p "you said: $line"; line=""; else line="$line$c"; fi
done
`, { mode: 0o755 })
const noTmux = join(data, 'path-no-tmux')
mkdirSync(noTmux)
for (const d of (process.env.PATH ?? '').split(':')) {
  let names: string[] = []
  try { names = readdirSync(d) } catch { continue }
  for (const n of names) {
    if (n === 'tmux' || existsSync(join(noTmux, n))) continue
    try { symlinkSync(join(d, n), join(noTmux, n)) } catch {}
  }
}
// Its output kept, to show why if it does not come up.
const serverLog = join(data, 'serve.log')
const logFd = openSync(serverLog, 'w')
const server = spawn(bin, ['serve'], { env: { ...env, PATH: noTmux, AWAK_CLAUDE: fakeClaude, CLAUDE_CONFIG_DIR: claudeCfg }, stdio: ['ignore', logFd, logFd] })
try {
  // Up and answering (a slow CI machine can take several seconds).
  let token = ''
  let st: any = null
  for (let i = 0; i < 300 && !st?.settings; i++) {
    if (await fetch(base).then(() => true, () => false)) {
      token ||= spawnSync(bin, ['token'], { env }).stdout.toString().trim()
      st = await api(token, 'POST', '/api/state', {})
    }
    if (!st?.settings) await Bun.sleep(100)
  }
  if (!st?.settings) throw new Error(`awak serve did not answer on ${base} (exit: ${server.exitCode}); its output:\n${readFileSync(serverLog, 'utf8').slice(-4000)}`)
  // Settings worth seeing: a second account, a Codex one, the background browser, auto review.
  await api(token, 'PUT', '/api/settings', { ...st.settings, accounts: [{ id: 'work', name: 'work', config_dir: '~/.claude-work' }, { id: 'codex', name: 'Codex', config_dir: '~/.codex', agent: 'codex' }], background_browser: true })
  // A job request from Teams, waiting on the Replies page.
  // Two job requests from Teams, waiting on the Replies page (the desktop
  // check discards one, the phone check sees the other).
  for (const n of [1, 2]) {
    spawnSync(bin, ['reply', 'draft', '--link', `https://teams.microsoft.com/l/message/${n}`, '--app', 'teams', '--from', 'Lee', '--message', 'Can you fix the widget?', '--text', 'On it.', '--job', `Fix widget ${n}`, '--job-prompt', 'Find why the widget is empty.'], { env })
  }

  // A terminal workspace and phone mode with no tmux: awak's own terminal host.
  {
    const screen = (name: string) => spawnSync(bin, ['read', name, '--screen'], { env }).stdout.toString()
    const until = async (f: () => boolean | Promise<boolean>) => { for (let i = 0; i < 100; i++) { if (await f()) return true; await Bun.sleep(100) } return false }
    const t = await api(token, 'POST', '/api/workspaces', { name: 'term-e2e', cwd: termDir, kind: 'terminal' })
    check(await until(() => screen('term-e2e').includes('? for shortcuts')), 'Terminal: Claude runs with no tmux on the PATH')
    check(spawnSync(bin, ['pty', 'list'], { env }).stdout.toString().includes(t.id), "Terminal: in awak's own terminal host")
    await api(token, 'POST', `/api/workspaces/${t.id}/send`, { text: 'hello host' })
    check(await until(() => screen('term-e2e').includes('you said: hello host')), 'Terminal: a message typed into it')
    // The browser's terminal: the screen drawn, then keys typed through it.
    let got = ''
    const ws = new WebSocket(`ws://127.0.0.1:${port}/ws/term/${t.id}`, { headers: { Authorization: `Bearer ${token}` } } as any)
    ws.binaryType = 'arraybuffer'
    ws.onmessage = (e) => { got += typeof e.data === 'string' ? e.data : new TextDecoder().decode(e.data) }
    ws.onopen = () => { ws.send(JSON.stringify({ r: [100, 30] })); ws.send(JSON.stringify({ i: 'from browser\r' })) }
    check(await until(() => got.includes('you said: hello host') && got.includes('you said: from browser')), 'Terminal: the browser terminal shows it and types into it')
    ws.close()
    const c = await api(token, 'POST', '/api/workspaces', { name: 'phone-e2e', cwd: termDir, kind: 'chat' })
    await api(token, 'POST', `/api/workspaces/${c.id}/do/phone`)
    const url = async () => (await api(token, 'POST', '/api/state', {})).workspaces.find((x: any) => x.id === c.id)?.remote_url
    check(await until(async () => (await url()) === 'https://claude.ai/code/session_01E2eRemote7'), 'Phone mode: Remote Control\'s address read off its terminal')
    for (const id of [t.id, c.id]) await api(token, 'POST', `/api/workspaces/${id}/do/stop`)
  }

  const browser = await chromium.launch()
  for (const [name, viewport] of [['desktop', { width: 1280, height: 900 }], ['phone', { width: 390, height: 844 }]] as const) {
    const page = await browser.newPage({ viewport })
    await page.goto(base)
    await page.fill('input', token)
    await page.keyboard.press('Enter')
    await page.waitForSelector('text=REVIEWS', { timeout: 10000 }).catch(() => {})
    if (name === 'desktop') {
      check(await page.locator('.conns .conn', { hasText: 'Slack' }).count() > 0, 'Reviews: the Slack chip')
      check(await page.locator('.conns .conn', { hasText: 'Teams' }).count() > 0, 'Reviews: the Teams chip')
      const chip = page.locator('.conns .conn', { hasText: 'Teams' }).first()
      check((await chip.getAttribute('class'))!.includes('c-wait') && (await chip.getAttribute('title')) === 'Teams: connecting…', `Teams chip: connecting at launch, not last run's error (${await chip.getAttribute('class')}, ${await chip.getAttribute('title')})`)
      check(await page.locator('button', { hasText: 'Auto' }).count() > 0, 'Reviews: the Auto switch')
      const row = page.locator('.reviewrow', { hasText: '71' }).first()
      check((await row.innerText()).includes('the run failed twice') && (await row.innerText()).includes('needs you') && await row.locator('a.runlink').getAttribute('href') === 'https://ci.example.com/job/review/5/', 'Reviews: a failed Jenkins run says why, with its link')
      const wide = async (n: string) => (await page.locator('.reviewrow', { hasText: n }).first().locator('.item').boundingBox())!.width
      check(Math.abs(await wide('71') - await wide('72')) < 2, 'Reviews: the buttons leave the row its width')
      if (process.env.E2E_SHOT) await page.screenshot({ path: process.env.E2E_SHOT })
      check(await page.locator('button', { hasText: 'Try Jenkins again' }).count() === 1 && await page.locator('button', { hasText: 'Review locally' }).count() === 1, 'Reviews: Jenkins again or here, only for the failed one')
      const quiet = page.locator('.reviewrow', { hasText: '72' }).first()
      check(!(await quiet.innerText()).includes('Change 72') && await quiet.locator('[aria-label="Pause review"]').count() === 0, 'Reviews: a quiet one takes two lines')
      await quiet.locator('.unfold').click()
      check((await quiet.innerText()).includes('no Jenkins job is set') && await quiet.locator('[aria-label="Pause review"]').count() === 1, 'Reviews: unfolded, a local one says why it is local, with its buttons')
      // The Concierge is there with Auto review and Auto reply off, and stays.
      const st = await api(token, 'POST', '/api/state', {})
      const desk = page.locator('.ownchat', { hasText: 'Concierge' })
      await desk.first().waitFor({ timeout: 10000 }).catch(() => {})
      check(!st.settings.review_inbox && !st.settings.auto_reply && await desk.count() === 1, 'Concierge: in the sidebar with the checks off')
      const inbox = st.workspaces.find((w: any) => w.name === 'inbox')
      check(!!inbox && !inbox.remote_control && inbox.status !== 'working', 'Concierge: nothing runs until it is asked')
      await desk.locator('.item').click()
      await page.locator('.welcome').waitFor({ timeout: 10000 })
      if (process.env.E2E_DESK_SHOT) await page.screenshot({ path: process.env.E2E_DESK_SHOT })
      await api(token, 'POST', `/api/workspaces/${inbox.id}/do/archive`)
      check(!(await api(token, 'POST', '/api/state', {})).workspaces.find((w: any) => w.id === inbox.id).archived, 'Concierge: cannot be archived')
    }

    await page.goto(base + '/settings')
    await page.waitForSelector('h3', { timeout: 10000 })
    // One tab at a time: each shows its own section.
    for (const [t, h] of [['Accounts', 'Codex accounts'], ['Speed and tokens', 'Speed and tokens'], ['Jira', 'Jira'], ['Slack and Teams', 'Slack and Teams']]) {
      await page.locator('.tabs .tab', { hasText: t }).click()
      const heads = await page.locator('h3').allInnerTexts()
      check(heads.includes(h) && !heads.includes('Sidebar'), `Settings (${name}): the ${t} tab`)
    }
    if (name === 'desktop') {
      await page.locator('label.check', { hasText: 'Auto review' }).locator('input').check()
      await page.locator('button', { hasText: 'Save' }).first().click()
      await Bun.sleep(800)
      const after = await api(token, 'POST', '/api/state', {})
      check(after.settings.review_inbox === true, 'Settings: Auto review saved')
      // Reviews on Jenkins: the default, its job set, then tested.
      await page.locator('.tabs .tab', { hasText: 'Accounts' }).click()
      check(after.settings.review_runner === 'jenkins' && after.settings.jenkins_review_model === 'opus' && after.settings.jenkins_review_effort === 'medium', 'Settings: reviews on Jenkins by default, with opus at medium')
      // Each account's own model, and its effort where the model takes one.
      const work = page.locator('.acctbox[data-account="work"]')
      const pick = (label: string) => work.locator('label.field', { hasText: label }).locator('select')
      await pick('Effort').selectOption('high')
      await pick('Model for new chats').selectOption({ label: 'Another, by name…' })
      await work.locator('input[placeholder="the model\'s name"]').fill('claude-haiku-4-5')
      check(await pick('Effort').count() === 0, 'Settings: no effort for a model without it')
      await work.locator('input[placeholder="the model\'s name"]').fill('opus')
      check(await pick('Effort').inputValue() === 'high' && await page.locator('.acctbox[data-account="codex"] label.field', { hasText: 'Effort' }).count() === 0, 'Settings: effort for opus, none for Codex')
      if (process.env.SHOT) await page.locator('section.card').first().screenshot({ path: process.env.SHOT.replace('.png', '-accounts.png') })
      // The accounts' order: work above Default (saved with the rest, below).
      await page.locator('button[aria-label="Move work up"]').click()
      check((await page.locator('.order li').allInnerTexts()).map((t) => t.split('\n')[0].trim()).join() === 'work,Default,Codex', 'Settings: an account moved up')
      await page.getByLabel('Use them in this order').check()
      if (process.env.SHOT) await page.locator('.order').screenshot({ path: process.env.SHOT.replace('.png', '-order.png') })
      await page.locator('label.field', { hasText: 'Jenkins job' }).locator('input').fill(`http://127.0.0.1:${jenkins.port}/job/review`)
      const user = page.locator('label.field', { hasText: 'Jenkins user' }).locator('input')
      check(await user.getAttribute('placeholder') === 'dana (from the environment)', 'Settings: the Jenkins user found in the environment')
      await user.fill('lee')
      await page.locator('button', { hasText: 'Save' }).first().click()
      await Bun.sleep(800)
      await page.getByRole('button', { name: 'Test connection', exact: true }).click()
      const own = (await api(token, 'POST', '/api/state', {})).settings
      check(own.accounts_in_order === true, 'Settings: accounts used in order, saved')
      check(own.account_models?.work === 'opus' && own.account_efforts?.work === 'high', "Settings: an account's model and effort saved")
      const tested = page.locator('.row', { hasText: 'Test connection' }).locator('span')
      await tested.waitFor({ timeout: 30000 }).catch(() => {})
      check((await tested.getAttribute('class').catch(() => ''))?.includes('ok') === true && jenkinsStarts.length === 0, 'Settings: the Jenkins connection test, which starts nothing: ' + await tested.innerText().catch(() => 'no answer'))
      check(jenkinsAuth === 'lee:j3nkins-t0k', 'Settings: the Jenkins user there wins over the environment, with its token')
      check(!JSON.stringify(await api(token, 'POST', '/api/state', {})).includes('j3nkins-t0k') && !readFileSync(join(data, 'settings.json'), 'utf8').includes('j3nkins-t0k'), 'Settings: the Jenkins token is never stored or shown')
      // The release channel: Stable by default; Beta saved, then back.
      await page.locator('.tabs .tab', { hasText: 'General' }).click()
      const channel = (v: string) => page.locator(`input[name="update_channel"][value="${v}"]`)
      check(after.settings.update_channel === 'stable' && await channel('stable').isChecked(), 'Settings: the release channel is Stable by default')
      await channel('beta').check()
      await page.locator('button', { hasText: 'Save' }).first().click()
      await Bun.sleep(800)
      check((await api(token, 'POST', '/api/state', {})).settings.update_channel === 'beta', 'Settings: the Beta release channel saved')
      await channel('stable').check()
      await page.locator('button', { hasText: 'Save' }).first().click()
      await Bun.sleep(800)
      check((await api(token, 'POST', '/api/state', {})).settings.update_channel === 'stable', 'Settings: back to the Stable release channel')
      await page.locator('.tabs .tab', { hasText: 'Slack and Teams' }).click()
      // Leaving with a change not saved: asked first; Discard goes on.
      await page.locator('label.check', { hasText: 'Check Slack together with Teams' }).locator('input').uncheck()
      await page.locator('aside button, nav button, .sidebar button', { hasText: 'Replies' }).first().click()
      await page.waitForSelector('.unsaved', { timeout: 5000 })
      check(page.url().endsWith('/settings'), 'Settings: leaving with changes asks first')
      await page.locator('.unsaved button', { hasText: 'Discard' }).click()
      await page.waitForURL(/\/replies$/, { timeout: 5000 })
      check((await api(token, 'POST', '/api/state', {})).settings.slack_with_teams === true, 'Settings: Discard leaves them as saved')
    } else {
      await noSideScroll(page, 'Settings')
    }

    // A worktree per job: the setting, each job's branch, a kept worktree.
    await page.goto(base + '/settings')
    await page.waitForSelector('h3', { timeout: 10000 })
    const perJob = page.locator('label.check', { hasText: 'A worktree per job' }).locator('input')
    check(await perJob.count() === 1 && await perJob.isChecked(), `Settings (${name}): "A worktree per job", on by default`)
    await page.goto(base + '/crew/c1/board')
    await page.waitForSelector('.job', { timeout: 10000 })
    const keptCard = page.locator('.job', { hasText: 'Draft the cart' })
    check(await keptCard.locator('.branch', { hasText: 'awak/k1a2b3-draft-the-cart' }).count() === 1, `Board (${name}): the job's branch`)
    check(await page.locator('.job', { hasText: 'Ship the docs' }).locator('.tree', { hasText: 'worktree removed' }).count() === 1, `Board (${name}): a removed worktree`)
    // (The desktop removes the kept one and turns them off for Rina, so the phone sees that.)
    if (name === 'desktop') {
      // Seeded clean: the server's own check finds the uncommitted file.
      await page.waitForSelector('.job:has-text("Draft the cart") .kept', { timeout: 15000 }).catch(() => {})
      check(await keptCard.locator('.dirty', { hasText: '1 changed' }).count() === 1 && await keptCard.locator('.kept', { hasText: 'Worktree kept: 1 uncommitted change' }).count() === 1, 'Board: the kept worktree, and why (as the server checked it)')
      await page.fill('input[placeholder^="New job for"]', 'Add a coupon endpoint')
      check(await page.locator('.own-tree').first().isChecked(), 'Board: "Own worktree" checked by default')
      // Removing it: asked (awak's own dialog), and asked again over the uncommitted change.
      const asked: string[] = []
      await keptCard.locator('button', { hasText: 'Remove worktree' }).click()
      for (const verb of ['Remove worktree', 'Discard and remove']) {
        const dlg = page.locator('dialog.confirm[open]')
        await dlg.waitFor({ timeout: 5000 }).catch(() => {})
        asked.push((await dlg.innerText().catch(() => '')).replace(/\n+/g, ' '))
        await dlg.locator('button', { hasText: verb }).click().catch(() => {})
        await Bun.sleep(200)
      }
      await page.waitForSelector('.job:has-text("Draft the cart") >> text=worktree removed', { timeout: 10000 }).catch(() => {})
      const after = await api(token, 'POST', '/api/state', {})
      const t = after.jobs.find((j: any) => j.id === 'k1a2b3c4').tree
      check(asked.length === 2 && asked[0].includes('Remove the worktree of') && asked[1].includes('discards it for good'), `Board: two confirmations (${asked.join(' / ')})`)
      check(t.removed === true && !spawnSync('git', ['worktree', 'list'], { cwd: repo }).stdout.toString().includes(kept.path), 'Board: the worktree removed')
      // A crew member's own choice, on their About tab.
      await page.goto(base + '/crew/c1/about')
      await page.selectOption('select.crew-tree', 'off')
      await Bun.sleep(600)
      check((await api(token, 'POST', '/api/state', {})).crews[0].worktree === false, 'About: worktrees off for this crew member')
    } else {
      await noSideScroll(page, 'Crew board')
    }

    await page.goto(base + '/replies')
    await page.waitForSelector('text=Waiting for you', { timeout: 10000 })
    check(await page.locator('.jobtag', { hasText: 'Job request' }).count() === (name === 'desktop' ? 2 : 1), `Replies (${name}): the job requests`)
    if (name === 'desktop') {
      // Always ask me first in Teams: a direct message waits too; and a chat
      // told to post one can hand it back.
      await page.locator('label.check', { hasText: 'Teams' }).locator('input').check()
      await Bun.sleep(500)
      const dm = (app: string, link: string) => spawnSync(bin, ['reply', 'draft', '--link', link, '--app', app, '--kind', 'dm', '--from', 'Kim', '--text', 'Yes.'], { env }).stdout.toString()
      check(dm('teams', 'https://teams.microsoft.com/l/message/901').startsWith('WAIT'), 'Replies: Teams always asks first')
      const send = dm('slack', 'https://acme.slack.com/archives/D1/p902')
      check(send.startsWith('SEND'), 'Replies: Slack still answers a direct message')
      spawnSync(bin, ['reply', 'hold', send.split(/[ :]/)[1]], { env })
      await page.locator('.card.asks', { hasText: 'Kim' }).nth(1).waitFor({ timeout: 5000 })
      check(await page.locator('.card.asks', { hasText: 'Kim' }).count() === 2, 'Replies: one held shows under Waiting for you')
      for (const r of (await api(token, 'POST', '/api/state', {})).replies.filter((x: any) => x.from === 'Kim')) await api(token, 'POST', `/api/replies/${r.id}/discard`, {})
      await page.locator('.card.asks', { hasText: 'Kim' }).first().waitFor({ state: 'detached', timeout: 5000 })
      await page.locator('.card.asks button', { hasText: 'Discard' }).first().click()
      await Bun.sleep(800)
      const r = await api(token, 'POST', '/api/state', {})
      check(r.replies?.filter((x: any) => x.state === 'discarded' && x.from !== 'Kim').length === 1, 'Replies: Discard')
      // Discarded ones are kept: shown on request, and can come back.
      await page.locator('button', { hasText: 'Show' }).first().click()
      check(await page.locator('h3', { hasText: 'Discarded (3)' }).count() === 1 && await page.locator('.card', { hasText: 'discarded' }).count() >= 1, 'Replies: the discarded reply is kept and shown')
      await page.locator('.card', { hasText: 'Lee' }).locator('button', { hasText: 'Restore' }).first().click()
      await Bun.sleep(800)
      const back = await api(token, 'POST', '/api/state', {})
      check(back.replies?.filter((x: any) => x.state === 'pending').length === 2, 'Replies: Restore puts it back under Waiting for you')
      await page.locator('.card.asks button', { hasText: 'Discard' }).first().click()
      await Bun.sleep(800)
      // A job's own post in a Teams thread, no --from/--message/--place: the
      // card says where it goes (from the link), its two lines show in full.
      await page.reload()
      await page.waitForSelector('text=Waiting for you', { timeout: 10000 })
      const teams = 'https://teams.microsoft.com/l/message/19:abc@thread.tacv2/1797308287247?tenantId=t1&parentMessageId=1797308287247&teamName=Tech&channelName=ci-builds'
      spawnSync(bin, ['reply', 'draft', '--link', teams, '--app', 'teams', '--text', 'merged, thanks\n~ 🤖'], { env })
      const bare = spawnSync(bin, ['reply', 'draft', '--link', 'https://teams.microsoft.com/l/message/19:abc@thread.tacv2/42', '--app', 'teams', '--text', 'done'], { env })
      check(bare.stderr.toString().includes('Warning'), 'Replies: a draft with no message or place warns')
      const post = page.locator('.card.asks', { hasText: 'New post in Tech / ci-builds (thread)' })
      await post.waitFor({ timeout: 5000 }).catch(() => {})
      // Their toasts (if shown) leave each card's Open link clickable.
      const toasts = await page.locator('.toast').count()
      const covered = await page.evaluate(() => [...document.querySelectorAll('.card.asks .head a')].filter((a) => {
        const r = a.getBoundingClientRect()
        return r.bottom > 0 && r.top < innerHeight && document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2) !== a
      }).length)
      check(covered === 0, `Replies: toasts (${toasts}) cover no Open link`)
      check(await post.count() === 1, 'Replies: a new post says where it goes')
      // The second draft's card may come a moment after the first.
      await page.locator('.card.asks', { hasText: 'New post (Teams thread)' }).waitFor({ timeout: 10000 }).catch(() => {})
      check(await page.locator('.card.asks', { hasText: 'New post (Teams thread)' }).count() === 1, 'Replies: a new post with no place says what it is')
      check(await page.locator('.card.asks .head b', { hasText: 'Someone' }).count() === 0, 'Replies: never "Someone"')
      const box = await post.locator('textarea').evaluate((t: HTMLTextAreaElement) => ({ rows: t.rows, fits: t.scrollHeight <= t.clientHeight + 1, h: t.clientHeight }))
      check(box.rows >= 3 && box.fits && box.h > 50, `Replies: the draft box shows its lines in full (${JSON.stringify(box)})`)
      // Search in a chat: Ctrl+F, the matches counted, Enter for the one before.
      const w = await api(token, 'POST', '/api/workspaces', { name: 'shop', cwd: data, kind: 'chat' })
      mkdirSync(join(data, 'logs'), { recursive: true })
      const ev = [
        { type: 'awak_user', text: 'Build the shop app for PR-755' },
        { type: 'assistant', message: { content: [{ type: 'text', text: 'PR-755 #1 failed on Sonar.' }] } },
        { type: 'assistant', message: { content: [{ type: 'text', text: 'Fixed it, running again.' }] } },
      ]
      writeFileSync(join(data, 'logs', `${w.id}.jsonl`), ev.map((e, i) => JSON.stringify({ seq: i + 1, ...e })).join('\n') + '\n')
      await page.goto(`${base}/w/${w.id}`)
      await page.waitForSelector('text=Fixed it, running again.', { timeout: 10000 })
      await page.keyboard.press('Control+f')
      await page.fill('.searchbar input', 'pr-755')
      await page.waitForSelector('.searchbar >> text=2 of 2', { timeout: 5000 })
      check(await page.locator('.sitem.hit', { hasText: '#1 failed' }).count() === 1, 'Search: the newest match outlined')
      await page.press('.searchbar input', 'Enter')
      check(await page.locator('.searchbar', { hasText: '1 of 2' }).count() === 1 && (await page.locator('.sitem.hit', { hasText: 'Build the shop' }).count()) === 1, 'Search: Enter goes to the one before')
      // The account menu: both agents' accounts, Claude's first, Codex's
      // marked. Picking the Codex one switches the chat to Codex; a Claude
      // one brings it back.
      const menu = page.locator('header select', { has: page.locator('option[value="codex"]') })
      // (Without the plan usage this machine's own ~/.codex may add: " · 0% of 30 days".)
      const accounts = (await menu.locator('option').allInnerTexts()).map((t) => t.replace(/ · \d+% of .*$/, '')).join()
      check(accounts === 'Claude · work,Claude · Default,Codex · Codex', `Chat: the account menu lists both agents, in the order set (${accounts})`)
      await menu.selectOption('codex')
      // Another agent: a warning first, nothing moves until Switch.
      await page.waitForSelector('.agentwarn', { timeout: 5000 }).catch(() => {})
      check(await page.locator('.agentwarn', { hasText: "What does not carry over: Claude's own reasoning" }).count() === 1 && !(await api(token, 'POST', '/api/state', {})).workspaces.find((x: any) => x.id === w.id)?.account, 'Chat: switching to Codex warns first, and waits')
      await page.locator('.agentwarn button', { hasText: 'Cancel' }).click()
      check(await page.locator('.agentwarn').count() === 0, 'Chat: Cancel keeps the chat on Claude')
      await menu.selectOption('codex')
      await page.locator('.agentwarn button', { hasText: 'Switch to Codex' }).click()
      await page.waitForSelector('header .sub >> text=(Codex)', { timeout: 5000 }).catch(() => {})
      const cx = await api(token, 'POST', '/api/state', {})
      check(cx.workspaces.find((x: any) => x.id === w.id)?.account === 'codex', 'Chat: on the Codex account, switched to Codex')
      check(await page.locator('header .sub', { hasText: '(Codex)' }).count() === 1, 'Chat: the header says Codex')
      await menu.selectOption('default')
      await page.locator('.agentwarn button', { hasText: 'Switch to Claude' }).click()
      let home: any = null
      for (let i = 0; i < 30 && (home = (await api(token, 'POST', '/api/state', {})).workspaces.find((x: any) => x.id === w.id))?.account; i++) await Bun.sleep(100)
      check(!home?.account, `Chat: back on Claude (${home?.account ?? 'default'})`)
      // A file the chat wrote opens from Outputs; one it did not write does not.
      writeFileSync(join(data, 'notes.txt'), 'hello')
      writeFileSync(join(data, 'logs', `${w.id}.jsonl`), [...ev, { type: 'assistant', message: { content: [{ type: 'tool_use', id: 't1', name: 'Write', input: { file_path: join(data, 'notes.txt'), content: 'hello' } }] } }].map((e, i) => JSON.stringify({ seq: i + 1, ...e })).join('\n') + '\n')
      const got = await fetch(`${base}/api/workspaces/${w.id}/written`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: JSON.stringify({ path: join(data, 'notes.txt') }) })
      const denied = await fetch(`${base}/api/workspaces/${w.id}/written`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: JSON.stringify({ path: join(data, 'token') }) })
      check(got.status === 200 && (await got.text()) === 'hello' && denied.status === 403, `Outputs: a written file opens, another does not (${got.status}, ${denied.status})`)
      // A pull request link in a reply: a click opens it beside the chat (a
      // tab next to Outputs), not in a new tab; right-click offers both.
      writeFileSync(join(data, 'logs', `${w.id}.jsonl`), [...ev, { type: 'assistant', message: { content: [{ type: 'text', text: 'Draft PR: https://github.com/acme/web/pull/412' }] } }].map((e, i) => JSON.stringify({ seq: i + 1, ...e })).join('\n') + '\n')
      await page.goto(`${base}/w/${w.id}`)
      await page.waitForSelector('text=Draft PR:', { timeout: 10000 })
      const pages = page.context().pages().length
      await page.locator('.md a[href="https://github.com/acme/web/pull/412"]').click()
      await page.waitForSelector('.outputs.wide >> text=/Reading the pull request|Could not read it/', { timeout: 10000 }).catch(() => {})
      check(await page.locator('.outputs.wide .otab', { hasText: 'web#412' }).count() === 1 && page.context().pages().length === pages, 'PR link: opens beside the chat, in a tab next to Outputs')
      await page.locator('.md a[href="https://github.com/acme/web/pull/412"]').click({ button: 'right' })
      check(await page.locator('.prmenu', { hasText: 'Open web#412 in awak' }).count() === 1 && (await page.locator('.prmenu a', { hasText: 'Open in the browser' }).count()) === 1, 'PR link: right-click offers awak or the browser')
      await page.locator('.prmask').click()
      // The panel's edge dragged 200 to the left: 200 wider, kept on reload.
      const w0 = await page.locator('.outputs').evaluate((e) => e.getBoundingClientRect().width)
      const edge = await page.locator('.pedge').boundingBox()
      await page.mouse.move(edge!.x + 2, edge!.y + 50)
      await page.mouse.down()
      await page.mouse.move(edge!.x - 198, edge!.y + 50, { steps: 4 })
      await page.mouse.up()
      const w1 = await page.locator('.outputs').evaluate((e) => e.getBoundingClientRect().width)
      // As wide as dragged, or as the window allows; never narrower.
      const most = Math.max(w0, (await page.evaluate(() => window.innerWidth)) - 300 - 44 - 320)
      check(Math.abs(w1 - Math.min(w0 + 200, most)) < 3, `Side panel: dragged wider (${Math.round(w0)} → ${Math.round(w1)})`)
      // The PR's file list: a file picked shows only its diff; All files, all.
      const files = await page.locator('.outputs .names .pick').count()
      if (files > 2) {
        await page.locator('.outputs .names .pick').nth(1).click()
        check(await page.locator('.outputs .file').count() === 1, 'PR: a file picked in the list shows its diff alone')
        await page.locator('.outputs .names .pick', { hasText: 'All files' }).click()
      }
      // Each chat its own side panel: another chat's is closed, and this
      // one's comes back as it was left (its PR tab open).
      const other = await api(token, 'POST', '/api/workspaces', { name: 'other', cwd: data, kind: 'chat' })
      const nav = (id: string) => page.evaluate((p) => { history.pushState({ awak: 1 }, '', p); dispatchEvent(new PopStateEvent('popstate')) }, `/w/${id}`)
      await nav(other.id)
      await page.waitForTimeout(500)
      check(await page.locator('.outputs').count() === 0, 'Side panel: another chat starts with it closed')
      await nav(w.id)
      await page.waitForSelector('.outputs .otab', { timeout: 5000 }).catch(() => {})
      check(await page.locator('.outputs .otab', { hasText: 'web#412' }).count() === 1, 'Side panel: back on the chat, open on its PR as it was left')
      const prBad = await fetch(`${base}/api/pr`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: JSON.stringify({ url: 'https://example.com/x' }) })
      check(prBad.status === 400, `PR: only GitHub pull request links (${prBad.status})`)
      // Tickets and issues: a Jira key in a reply (on the site the chat
      // named), "and 5774" shorthand, an issue link and the question card's
      // tickets open beside the chat; not a key in code.
      const q = { request_id: 'q9', tool_name: 'AskUserQuestion', input: { questions: [{ question: 'Close PROJ-5761 and 5774?', options: [{ label: 'Close both' }, { label: 'Retarget', description: 'Move PROJ-5520 instead' }] }] } }
      const tev = [...ev, { type: 'awak_user', text: 'Sweep https://acme.atlassian.net/browse/PROJ-5500' }, { type: 'assistant', message: { content: [{ type: 'text', text: 'Done: PROJ-5761 and 5774 are merged; see https://github.com/acme/web/issues/77 and `PROJ-1`. Its run: ' + `http://127.0.0.1:${jenkins.port}/job/review/12/console` }] } }, { type: 'awak_perm', request: q }]
      writeFileSync(join(data, 'logs', `${w.id}.jsonl`), tev.map((e, i) => JSON.stringify({ seq: i + 1, ...e })).join('\n') + '\n')
      await page.goto(`${base}/w/${w.id}`)
      await page.waitForSelector('text=are merged', { timeout: 10000 })
      const jira = 'https://acme.atlassian.net/browse/'
      check(await page.locator(`.md a[href="${jira}PROJ-5761"]`).count() === 1 && (await page.locator(`.md a[href="${jira}PROJ-5774"]`).count()) === 1 && (await page.locator(`.md a[href="${jira}PROJ-1"]`).count()) === 0, 'Tickets: keys in a reply are links (shorthand too), not in code')
      await page.locator(`.md a[href="${jira}PROJ-5761"]`).click()
      // Its answer, after reading the variables (the login shell too: slow on CI).
      await page.waitForSelector('.outputs.wide >> text=Your Jira token is for', { timeout: 20000 }).catch(() => {})
      check(await page.locator('.outputs.wide .otab', { hasText: 'PROJ-5761' }).count() === 1 && page.context().pages().length === pages, 'Tickets: a key opens the ticket beside the chat')
      check(await page.locator('.outputs.wide', { hasText: 'Your Jira token is for http://127.0.0.1:1 (JIRA_URL)' }).count() === 1 && (await page.locator('.outputs.wide button', { hasText: 'Jira settings' }).count()) === 1, 'Tickets: without credentials for its site, the panel says why and links to Settings')
      await page.locator('.md a[href="https://github.com/acme/web/issues/77"]').click({ button: 'right' })
      check(await page.locator('.prmenu', { hasText: 'Open web#77 in awak' }).count() === 1, 'Issues: right-click offers awak or the browser')
      await page.locator('.prmenu button', { hasText: 'Open web#77 in awak' }).click()
      check(await page.locator('.outputs.wide .otab', { hasText: 'web#77' }).count() === 1, 'Issues: an issue opens beside the chat')
      check(await page.locator('.perm .tickets a').allInnerTexts().then((t) => t.join()) === 'PROJ-5761,PROJ-5774,PROJ-5520', 'Question card: its tickets as chips')
      await page.locator('.perm .tickets a', { hasText: 'PROJ-5520' }).click()
      check(await page.locator('.outputs.wide .otab', { hasText: 'PROJ-5520' }).count() === 1, 'Question card: a ticket chip opens it beside the chat')
      const issueBad = await fetch(`${base}/api/issue`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: JSON.stringify({ url: 'https://github.com/acme/web/pull/1' }) })
      check(issueBad.status === 400, `Issues: only GitHub issue links (${issueBad.status})`)
      // A Jenkins run: beside the chat too, with its log's end; stopped there.
      await page.locator('.md a[href*="/job/review/12"]').click()
      const run = page.locator('.outputs.wide')
      await run.locator('.log').waitFor({ timeout: 10000 })
      const runText = await run.innerText()
      check(await run.locator('.otab', { hasText: 'review #12' }).count() === 1 && ['running', 'Checkout', 'Read the change', 'web#412', 'the newest line'].every((t) => runText.includes(t)) && !runText.includes('the first line') && !runText.includes('ha:////') && !runText.includes('\x1b'), 'Jenkins: a run opens beside the chat, with its stages and the end of its log')
      if (process.env.SHOT) await page.screenshot({ path: process.env.SHOT })
      await run.locator('button', { hasText: 'Show more' }).click()
      await run.locator('.log', { hasText: 'the first line' }).waitFor({ timeout: 10000 })
      await run.locator('button', { hasText: 'Stop run' }).click()
      check(!jenkinsStarts.length, 'Jenkins: Stop run asks first')
      await run.locator('button', { hasText: 'Stop it' }).click()
      await run.locator('.pill.stopped').waitFor({ timeout: 10000 })
      check(jenkinsStarts.join() === '/job/review/12/stop', 'Jenkins: the run is stopped')
      await run.locator('a', { hasText: 'All its runs' }).click()
      check(await run.locator('.otab', { hasText: 'review' }).count() === 2, 'Jenkins: its job opens in a tab too')
      // The Jira token: never in the web app's state, its settings or a page.
      const js = await api(token, 'POST', '/api/state', {})
      check(!JSON.stringify(js).includes(JIRA_SECRET) && js.jira?.token_set === true && js.jira?.email === 'dana@example.com', 'Jira: the token is set, and not in /api/state')
      await page.goto(`${base}/w/${w.id}`)
      await page.locator(`.md a[href="${jira}PROJ-5761"]`).click()
      await page.locator('.outputs.wide button', { hasText: 'Jira settings' }).click()
      await page.waitForSelector('h3 >> text=Reading tickets', { timeout: 10000 }).catch(() => {})
      check(await page.locator('.tabs .tab[aria-current="true"]', { hasText: 'Jira' }).count() === 1, 'Tickets: "Jira settings" opens Settings on its Jira tab')
      check(await page.locator('.jenv', { hasText: 'set' }).count() === 1 && (await page.locator('.jenv', { hasText: 'dana@example.com' }).count()) === 1 && !(await page.content()).includes(JIRA_SECRET), 'Settings → Jira: which variables are set, never the token')
      await page.locator('button.jtest').click()
      await page.waitForSelector('text=/HTTP|reach|Jira/', { timeout: 15000 }).catch(() => {})
      check(!(await page.content()).includes(JIRA_SECRET), 'Settings → Jira: Test shows no token')
      // Skills: a chat's draft waits on the Skills page; saved for the project, it is listed.
      writeFileSync(join(data, 'SKILL.md'), '---\nname: release-shop\ndescription: Releases the shop. Use when asked to release.\n---\n\n## Steps\n1. Tag it.\n')
      spawnSync(bin, ['skill', '--file', join(data, 'SKILL.md')], { env: { ...env, AWAK_WORKSPACE: w.id } })
      await page.goto(base + '/skills')
      await page.waitForSelector('text=Drafts to save', { timeout: 10000 })
      check(await page.locator('.draft', { hasText: 'release-shop' }).count() === 1, 'Skills: the drafted skill waits')
      check(await page.locator('.links button', { hasText: 'Knowledge · 1' }).count() === 1 && (await page.locator('.tabs .tab[aria-current="page"]', { hasText: 'Skills' }).count()) === 1, 'Skills: under Knowledge, the waiting draft counted on its link')
      await page.locator('.draft button', { hasText: 'Save for' }).nth(1).click()
      await page.waitForSelector('.skill >> text=release-shop', { timeout: 5000 }).catch(() => {})
      check(await page.locator('.skill', { hasText: 'release-shop' }).count() === 1 && (await page.locator('.draft').count()) === 0, 'Skills: saved for the project, listed')
      // Budgets: the paused bar in a chat and on a job card, the fields.
      await page.goto(`${base}/w/budgetchat`)
      await page.waitForSelector('.budgetbar', { timeout: 10000 }).catch(() => {})
      check(await page.locator('.budgetbar', { hasText: "Paused: awak's budget for today of $1.00 reached (used $1.20)" }).count() === 1 && (await page.locator('.budgetbar', { hasText: 'One message waits' }).count()) === 1, 'Budget: a paused chat says what it reached')
      check(await page.locator('.budgetbar button', { hasText: 'Raise by $0.50' }).count() === 1 && (await page.locator('.budgetbar button', { hasText: 'Continue once' }).count()) === 1 && (await page.locator('.budgetbar button', { hasText: 'Stop' }).count()) === 1, 'Budget: Raise by, Continue once, Stop')
      await page.locator('.budgetbar button', { hasText: 'Stop' }).click()
      await page.waitForSelector('.budgetbar', { state: 'detached', timeout: 5000 }).catch(() => {})
      const bst = await api(token, 'POST', '/api/state', {})
      check(!bst.workspaces.find((x: any) => x.id === 'budgetchat')?.budget_pause && (await page.locator('.budgetbar').count()) === 0, 'Budget: Stop ends the pause')
      await page.goto(`${base}/crew/c1/board`)
      await page.waitForSelector('.job .paused', { timeout: 10000 }).catch(() => {})
      check(await page.locator('.job .paused', { hasText: "Paused: this job's budget of $2.00 reached (used $2.30)" }).count() === 1 && (await page.locator('.job .paused button', { hasText: 'Raise by $1.00' }).count()) === 1, 'Budget: a paused job on the board, with its buttons')
      await page.locator('.job .paused button', { hasText: 'Stop' }).click()
      await Bun.sleep(800)
      const jb = (await api(token, 'POST', '/api/state', {})).jobs.find((j: any) => j.id === 'jb1')
      check(jb?.column === 'done' && !jb.paused, `Budget: Stop on a paused job ends it (${jb?.column})`)
      // A job's budget as typed: not one, refused; the crew member's budgets saved in dollars.
      const badJob = await fetch(`${base}/api/crew/c1/jobs`, { method: 'POST', headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' }, body: JSON.stringify({ title: 'X', budget: 'lots' }) })
      check(badJob.status === 400, `Budget: a job's budget that is not one is refused (${badJob.status})`)
      await page.goto(`${base}/crew/c1/about`)
      await page.waitForSelector('.budgets', { timeout: 10000 }).catch(() => {})
      await page.fill('input[aria-label="Budget per job"]', '$3')
      await page.fill('input[aria-label="Budget per day"]', '$8')
      check(await page.locator('.budgets', { hasText: '$8.00' }).count() === 1, 'Budget: the About tab reads what is typed')
      await page.locator('.budgets button', { hasText: 'Save' }).click()
      await Bun.sleep(800)
      const rina = (await api(token, 'POST', '/api/state', {})).crews.find((c: any) => c.id === 'c1')
      check(rina?.job_budget === 3 && rina?.day_budget === 8, `Budget: a crew member's budgets saved (${rina?.job_budget}, ${rina?.day_budget})`)
      await page.goto(base + '/settings')
      await page.locator('.tabs .tab', { hasText: 'Speed and tokens' }).click()
      await page.fill('input[aria-label="Day budget"]', '$12.50')
      await page.locator('button', { hasText: 'Save' }).first().click()
      await Bun.sleep(800)
      check((await api(token, 'POST', '/api/state', {})).settings.day_budget === 12.5, 'Budget: the day budget saved from Settings')
      const usage = await api(token, 'POST', '/api/usage', {})
      check(usage.budgets?.day?.limit === 12.5 && Array.isArray(usage.forecasts?.accounts), 'Budget: the Usage report has the budgets and forecasts')
      // Playbooks: the starters and the learned one, the repetitive work noticed
      // (learning shows its cost first: never started here), the run dialog
      // with the repositories left ticked, and the card on the Team board.
      await page.goto(base + '/playbooks')
      await page.waitForSelector('.pb', { timeout: 10000 }).catch(() => {})
      const pbs = await page.locator('.pb code.name').allInnerTexts()
      check(['add-feature-flag', 'release', 'upgrade-dependencies', 'upgrade-http-client'].every((n) => pbs.includes(n)) && (await page.locator('.tabs .tab[aria-current="page"]', { hasText: 'Playbooks' }).count()) === 1, `Playbooks: listed under Knowledge (${pbs.join(', ')})`)
      const card = page.locator('.repeat', { hasText: 'Upgrade the http client' })
      check(await card.count() === 1 && (await card.innerText()).includes('in 3 repos') && (await card.innerText()).includes('3 similar repos left?'), 'Playbooks: the repetitive work is noticed, with the repos left')
      await card.locator('button', { hasText: 'Learn it' }).click()
      await page.waitForSelector('.repeat >> text=at API prices', { timeout: 10000 }).catch(() => {})
      check(await card.locator('.cost', { hasText: 'One agent turn' }).count() === 1, 'Playbooks: learning shows its cost before it starts')
      await card.locator('button', { hasText: 'Not now' }).click()
      await page.locator('.pb', { hasText: 'upgrade-http-client' }).locator('button', { hasText: 'Run…' }).click()
      await page.waitForSelector('.dialog', { timeout: 5000 }).catch(() => {})
      const ticked = await page.locator('.dialog .repos input:checked').count()
      check(ticked === 2 && (await page.locator('.dialog button', { hasText: 'Run on 2 repositories' }).count()) === 1 && (await page.locator('.dialog .param input').inputValue()) === '1.7.0', `Playbooks: the run dialog ticks the repos left (${ticked}) and fills the defaults`)
      await page.locator('.dialog button', { hasText: 'Cancel' }).click()
      check(await page.locator('.dialog').count() === 0, 'Playbooks: the run dialog closes')
      await page.locator('.pb', { hasText: 'release' }).first().locator('button', { hasText: 'Edit' }).click()
      await page.locator('textarea.editor').fill('---\nname: release\ndescription: x\n---\n## Go\nShip {nope}.\n')
      await page.waitForSelector('pre.err-text', { timeout: 5000 }).catch(() => {})
      check((await page.locator('pre.err-text').innerText().catch(() => '')).includes('{nope}'), 'Playbooks: the editor shows a problem as it is typed')
      await page.goto(base + '/board')
      await page.waitForSelector('.repeat', { timeout: 10000 }).catch(() => {})
      check(await page.locator('.repeat', { hasText: 'Repetitive work' }).count() === 1, 'Team board: the repetitive-work card')
      await page.locator('.repeat button', { hasText: 'Dismiss' }).click()
      await Bun.sleep(800)
      check(await page.locator('.repeat').count() === 0 && (await api(token, 'POST', '/api/playbooks', {})).suggestions.length === 0, 'Team board: Dismiss puts it away')
      // Settings → Plugins, the extension's state, and the update line.
      await page.goto(base + '/settings')
      await page.locator('.tabs .tab', { hasText: 'Plugins' }).click()
      check(await page.locator('h3', { hasText: 'Plugins' }).count() === 1, 'Settings: the Plugins tab')
      // Add from git: Find in a local repo, pick a folder, install, then Reload from repo after a new commit.
      mkdirSync(pluginRepo, { recursive: true })
      pluginGit('init', '-q', '-b', 'main')
      pluginFiles('hello', '1')
      pluginFiles('echo', '1')
      commitAll('two plugins')
      await page.locator('[aria-label="Git repository"]').fill(pluginRepo)
      await page.locator('[aria-label="Branch, tag or commit"]').fill('main')
      await page.locator('.git button', { hasText: 'Find plugins' }).click()
      await page.waitForSelector('label.found', { timeout: 20000 }).catch(() => {})
      const found = await page.locator('label.found').allInnerTexts()
      check(found.length === 2 && found.some((t) => t.includes('hello') && t.includes('plugins/hello')) && found.some((t) => t.includes('The echo test plugin')), `Plugins → Add from git: Find lists the repo's two plugin folders (${found.join(' | ')})`)
      await page.locator('label.found', { hasText: 'plugins/hello' }).locator('input').check()
      await page.locator('.git button', { hasText: 'Install' }).click()
      const gitCard = page.locator('section.plugin', { hasText: 'Reload from repo' })
      await gitCard.waitFor({ timeout: 30000 }).catch(() => {})
      const gitCardText = (await gitCard.count()) ? await gitCard.innerText() : ''
      check(gitCardText.includes('hello') && gitCardText.includes(pluginRepo) && gitCardText.includes('main') && gitCardText.includes('running'), `Plugins → Add from git: installed and running, its source shown (${gitCardText.replace(/\n/g, ' ')})`)
      pluginFiles('hello', '2')
      const c2 = commitAll('hello 2')
      await gitCard.locator('button.reload').click()
      const reloaded = await page.waitForSelector(`section.plugin >> text=${c2.slice(0, 7)}`, { timeout: 30000 }).then(() => true, () => false)
      check(reloaded && (await gitCard.innerText()).includes('2'), 'Plugins → Reload from repo: the new commit installed')
      await page.locator('.tabs .tab', { hasText: 'Slack and Teams' }).click()
      const extState = await page.waitForSelector('text=/Extension (connecting|not connected)/', { timeout: 15000 }).then(() => true, () => false)
      check(extState, 'Settings: the extension\'s state')
      check(await page.locator('.upd').count() === 1, 'Sidebar: the update line')
    } else {
      await noSideScroll(page, 'Replies')
      await page.goto(base + '/skills')
      await page.waitForSelector('h1, .topbar', { timeout: 10000 }).catch(() => {})
      await noSideScroll(page, 'Skills')
      await page.goto(base + '/playbooks')
      await page.waitForSelector('.pb', { timeout: 10000 }).catch(() => {})
      await noSideScroll(page, 'Playbooks')
    }
    await page.close()
  }
  await browser.close()
} finally {
  server.kill()
  // Terminals left running in the host end with it.
  for (const l of spawnSync(bin, ['pty', 'list'], { env }).stdout.toString().split('\n')) {
    const id = l.split('\t')[0]
    if (id) spawnSync(bin, ['pty', 'kill', id], { env })
  }
  rmSync(data, { recursive: true, force: true })
  rmSync(src, { recursive: true, force: true })
}
console.log(failures ? `${failures} failed` : 'all passed')
process.exit(failures ? 1 : 0)
