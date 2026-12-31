// App state, API calls and the live event socket.

import { toolSummary } from './format'

export type Status = 'stopped' | 'idle' | 'working' | 'waiting' | 'error'

export interface Ws {
  /** Waiting for a message (awak wait). */
  waiting_for?: string | null
  id: string
  /** It checks something again later (awak watch, or its own timer): "next 14:13". */
  watching?: string
  /** Hidden from the lists (folded under Archived). */
  archived?: boolean
  /** A review's chat (or the daily review log): listed under Reviews. */
  review?: boolean
  /** Its folder has Claude settings its account has not trusted: ask. */
  ask_trust?: boolean
  /** Switching to this account (compacting first). */
  moving_to?: string | null
  /** A terminal workspace shown as a chat (Remote Control kept). */
  chat_view?: boolean
  /** Started with Claude's Remote Control. */
  remote_control?: boolean
  /** Paused at a budget (budget.rs): no new turn until raised, let go on once, or stopped. */
  budget_pause?: Pause | null
  /** MCP servers it could not use: [name, needs-auth | failed | missing]. */
  mcp_issues?: [string, string][]
  /** Remote Control address (terminal workspaces started with it). */
  remote_url?: string | null
  /** awak allows every action here without asking. */
  trusted?: boolean
  /** "Always allow … here" rules (Bash:<command> or a tool name). */
  allow?: string[]
  name: string
  cwd: string
  kind: 'chat' | 'terminal'
  model: string | null
  effort?: string | null
  permission_mode: string
  session_id: string | null
  status: Status
  unread: number
  preview: string
  activity: string
  /** Why Claude could not go on (the usage limit, an error); cleared by the next message. */
  problem?: string | null
  pending: any[]
  branch: string | null
  api_usd: number
  oneshot: boolean
  persona: string
  crew: string | null
  job: string | null
  account: string | null
  context_tokens: number
  tokens_in: number
  tokens_out: number
  tokens_cached: number
  tokens_cache_write?: number
  last_model?: string
  search_calls: number
  grep_calls: number
  created_at: string
  updated_at: string
}

export interface Schedule {
  id: string
  name: string
  cron: string
  workspace: string
  prompt: string
  enabled: boolean
  last_run: string | null
  next_run: string | null
  last_error: string | null
}

export interface Traits {
  verbosity: number
  formality: number
  warmth: number
  directness: number
  humor: number
  updates: number
}

export interface Crew {
  id: string
  name: string
  gender: 'female' | 'male' | 'nonbinary'
  preset: string
  traits: Traits
  cwd: string
  model: string | null
  permission_mode: string
  desk: string
  created_at: string
  brief: string
  archived_at: string | null
  account: string | null
  look: number
  /** Their jobs get a worktree each; null: Settings. */
  worktree?: boolean | null
  /** Budgets in dollars at API prices: per job (without its own) and per day. */
  job_budget?: number | null
  day_budget?: number | null
}

/** Why work paused at a budget. */
export interface Pause {
  /** "job:<id>", "crew:<id>" (a crew member's day) or "day" (awak's day). */
  scope: string
  what: string
  limit: number
  used: number
  day: string
  cut?: boolean
  held?: [string, string | null][]
}

/** One plan window's forecast (budget.rs WindowForecast). */
export interface WindowForecast {
  name: string
  tag: string
  used: number
  reset: number
  target: number
  outlook: 'idle' | 'until_reset' | 'runs_out' | 'at_cap'
  at: number | null
  text: string
}

export interface Forecasts {
  accounts: { id: string; name: string; windows: WindowForecast[] }[]
  day: { used: number; limit: number; outlook: string; at: number | null; text: string } | null
  /** Dollars per token lately, to read a budget typed in tokens. */
  rate: number
}

/** "$0.42", "$12.50", "$120" (as budget.rs usd). */
export function usd(x: number): string {
  x = x + 0 || 0
  return x >= 100 ? `$${x.toFixed(0)}` : `$${x.toFixed(2)}`
}

/** A budget as typed, as budget.rs parse reads it: "$5" dollars, "2M" or
 * "500k" tokens at `rate` dollars a token; empty or 0: none (null). */
export function parseBudget(text: string, rate: number): number | null | Error {
  const t = text.trim().toLowerCase().replace(/[,_]/g, '')
  if (!t || t === '0' || t === 'none' || t === '$0') return null
  const bad = new Error(`"${text}" is not a budget: say $5 for dollars, or 500k / 2M for tokens`)
  if (t.startsWith('$') || t.endsWith('$') || t.endsWith('usd') || t.endsWith('dollars')) {
    const v = Number(t.replace(/dollars$|usd$/, '').replace(/\$/g, '').trim())
    return v > 0 && isFinite(v) ? v : bad
  }
  const n = t.replace(/tokens?$/, '').trim()
  const mul = n.endsWith('k') ? 1e3 : n.endsWith('m') ? 1e6 : 1
  const tokens = Number(mul === 1 ? n : n.slice(0, -1).trim()) * mul
  if (!isFinite(tokens) || tokens < 1000) return bad
  return tokens * rate
}

/** "Thu 14:00", or "14:00" today (as budget.rs when). */
export function whenAt(t: number): string {
  const d = new Date(t * 1000)
  const time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false })
  return d.toDateString() === new Date().toDateString() ? time : `${d.toLocaleDateString([], { weekday: 'short' })} ${time}`
}

/** A window that runs out before it resets: worth a line. */
export function shortOfReset(w: WindowForecast): boolean {
  return w.outlook === 'runs_out' || w.outlook === 'at_cap'
}

/** The Concierge's lines on plans and budgets (as budget.rs lines). */
export function outlookLines(): string[] {
  const f = s.forecasts
  if (!f) return []
  const out: string[] = []
  const many = f.accounts.length > 1
  for (const a of f.accounts) {
    for (const w of a.windows.filter(shortOfReset)) out.push(many ? `${a.name}: ${w.text}.` : `${w.text[0].toUpperCase()}${w.text.slice(1)}.`)
  }
  if (f.day) out.push(`Day budget: ${f.day.text}.`)
  const paused = s.workspaces.filter((w) => w.budget_pause).length + s.jobs.filter((j) => j.paused && !j.worker).length
  if (paused) out.push(`${paused} paused at a budget, waiting for you.`)
  return out
}

/** A budget in an input box, as parseBudget reads it back. */
export function budgetInput(d: number | null | undefined): string {
  return d && d > 0 ? `$${Math.round(d * 100) / 100}` : ''
}

export type Column = 'backlog' | 'doing' | 'review' | 'done'
export type CrewTab = 'chat' | 'board' | 'report' | 'memory' | 'about'

export interface Job {
  id: string
  crew: string
  title: string
  prompt: string
  column: Column
  failed: boolean
  worker: string | null
  result: string
  feedback: string[]
  notes: string[]
  created_at: string
  started_at: string | null
  finished_at: string | null
  /** Account for its sub-agent; null: the crew member's. */
  account: string | null
  /** Kept in the sidebar after it is done. */
  pinned: boolean
  /** Its failure was seen (its chat opened); until then it stays in the sidebar. */
  error_seen?: boolean
  /** Its own budget in dollars; null: its crew member's per job. */
  budget?: number | null
  /** Paused at a budget: waits in the backlog for the user. */
  paused?: Pause | null
  /** Its own branch and worktree; null: the crew member's choice. */
  worktree?: boolean | null
  /** Its branch and worktree, once made. */
  tree?: Tree
}

/** A job's own branch and git worktree (worktree.rs). */
export interface Tree {
  repo: string
  path: string
  cwd: string
  branch: string
  base: string
  /** Uncommitted files, commits ahead of the base, commits on no remote. */
  dirty: number
  ahead: number
  unpushed: number
  removed: boolean
  /** Kept after the job ended, and why. */
  kept?: string
}

export interface Settings {
  plugin_order?: string[]
  folder: string
  model: string
  effort: string
  permission_mode: string
  kind: 'chat' | 'terminal'
  quick_folder: string
  quick_model: string
  quick_permission_mode: string
  crew_max_subagents: number
  crew_reminder_minutes: number
  accounts: Account[]
  /** The accounts' ids in the order they are listed. */
  account_order: string[]
  accounts_in_order: boolean
  account: string
  quick_account: string
  crew_worker_model: string
  crew_worker_effort: string
  /** Each crew job in a git repository gets its own branch and worktree. */
  job_worktrees: boolean
  idle_stop_minutes: number
  sidebar_order?: string[]
  rag: boolean
  project_brief: boolean
  compact_at_tokens: number
  compact_on_switch: boolean
  keep_free: boolean
  auto_switch_account: boolean
  account_caps: Record<string, number>
  /** Where an account's chats go when its agent has no account with plan
   *  left: an account id or "auto"; not there: they wait. */
  account_fallback?: Record<string, string>
  /** Antigravity's conversations in memory instead of on disk (Linux). */
  agy_in_memory?: boolean
  /** Caps on the week; not set yet: the 5-hour caps count for both. */
  account_week_caps?: Record<string, number> | null
  /** The model and effort an account's new chats start with, by id. */
  account_models?: Record<string, string>
  account_efforts?: Record<string, string>
  jira_project: string
  jira_for_jobs: boolean
  /** The Jira site tickets are read from when JIRA_URL is not set. */
  jira_site: string
  jira_user: string
  review_log: boolean
  review_log_labels?: string
  review_log_time: string
  review_thread_minutes: number
  /** A click on a pull request, issue or ticket link opens it in the browser, not beside the chat. */
  items_in_browser: boolean
  review_inbox: boolean
  review_inbox_minutes: number
  review_inbox_where: string
  auto_reply: boolean
  auto_send_answers: boolean
  /** Apps (slack, teams) where every reply waits for approval. */
  reply_ask_first: string[]
  auto_job_crew: string
  slack_minutes: number
  slack_with_teams: boolean
  backup_folder: string
  backup_hours: number
  inbox_remote_control: boolean
  review_account: string
  review_model: string
  review_effort: string
  /** Where code reviews run: 'jenkins' or 'local'. */
  review_runner: string
  jenkins_review_job: string
  jenkins_user: string
  jenkins_review_params: string
  jenkins_run_log: string
  jenkins_review_model: string
  jenkins_review_effort: string
  nav_history: number
  chrome_in_chats: boolean
  background_browser: boolean
  /** Budget for all of awak in a day, in dollars at API prices; 0: none. */
  day_budget: number
  /** Work paused by a day budget goes on at midnight. */
  budget_resume_next_day: boolean
  /** Warn when a week may run out this many hours before it resets; 0: never. */
  forecast_warn_hours: number
  /** Which releases updates offer: 'stable' or 'beta'. */
  update_channel: string
  auto_approve_readonly: boolean
  remote_control: boolean
  knowledge: string[]
  teams_extension_dir?: string | null
}

/** A pull request under review (Reviews section). */
/** A page awak watches without AI. */
export interface Watch {
  workspace: string
  name: string
  url: string
  next: string | null
  last: string | null
  problem: string | null
  checking?: boolean
  every?: number
  waiting?: string[]
  /** Looked at since awak started (a result from before does not count). */
  fresh?: boolean
  /** A Teams look failed while connecting: tried again shortly. */
  retrying?: boolean
}

/** A routine check's turn (a schedule, a watch), for the Routine panel. */
export interface RoutineRun {
  from: string
  at: string
  text: string
  quiet: boolean
}

/** A message from a routine check (a schedule, a watch), not a person. */
export const routineFrom = (from?: string | null) => !!from && (from.startsWith('schedule ') || from === 'awak watch')
/** A routine check's reply that says it found nothing. */
/** What a routine check did that the user should see (gui/log.rs acted): a
 * post in Slack or Teams, a reply drafted, a job, a review, a message to
 * another chat, a notification. One that only looked stays in the panel. */
export function acted(evs: any[]): boolean {
  const does = ['awak reply draft', 'awak reply sent', 'awak job add', 'awak notify', 'awak review request', 'awak send ', 'awak new ', 'awak review logged']
  for (const ev of evs) {
    if (ev.type !== 'assistant') continue
    for (const b of ev.message?.content ?? []) {
      if (b.type !== 'tool_use') continue
      const n = String(b.name ?? '').toLowerCase()
      const last = n.split('__').pop() ?? ''
      if (n === 'mcp__awak__browser_post' || (n === 'mcp__awak__browser_type' && b.input?.send === true)) return true
      if (n.includes('slack') && ['send', 'post', 'reply', 'message'].some((w) => last.includes(w)) && !['search', 'read', 'list'].some((w) => n.includes(w))) return true
      if (b.name === 'Bash' && does.some((d) => String(b.input?.command ?? '').includes(d))) return true
    }
  }
  return false
}


/** A chat's events without the routine checks' quiet turns (they go to the
 * Routine panel), as gui/log.rs does: a check's turn is held until its
 * reply; one that found something shows as usual; one still running stays
 * out of sight. */
export function splitRoutine(evs: any[]): { shown: any[]; runs: RoutineRun[]; running: string | null } {
  const shown: any[] = []
  const runs: RoutineRun[] = []
  let held: any[] | null = null
  for (const ev of evs) {
    if (ev.type === 'awak_user' && routineFrom(ev.from)) {
      if (held) shown.push(...held)
      held = [ev]
      continue
    }
    if (held) {
      if (ev.type === 'awak_user') {
        shown.push(...held)
        held = null
      } else {
        held.push(ev)
        if (ev.type === 'result' && !ev.parent_tool_use_id && ev.subtype !== 'interim') {
          const text = String(ev.result ?? '').trim()
          const quiet = !acted(held)
          runs.push({ from: held[0].from, at: ev.ts ?? '', text, quiet })
          if (!quiet) shown.push(...held)
          held = null
        }
        continue
      }
    }
    shown.push(ev)
  }
  return { shown, runs, running: held ? held[0].from : null }
}

/** A cron expression in words where it is a plain interval. */
export function cronWords(expr: string): string {
  const f = expr.trim().split(/\s+/)
  if (f.length === 5 && f.slice(1).every((x) => x === '*') && f[0].startsWith('*/')) return `every ${f[0].slice(2)} min`
  if (f.length === 5 && f[0] === '0' && f.slice(2).every((x) => x === '*') && f[1].startsWith('*/')) return `every ${f[1].slice(2)} h`
  return expr
}

/** What a chat's watched pages are doing: a line, and checking (green),
 * waiting (blue) or a problem (red). */
export function watchStatus(id: string): [string, 'checking' | 'waiting' | 'problem'] | null {
  const mine = s.watches.filter((w) => w.workspace === id)
  if (!mine.length) return null
  // Trying now wins over what went wrong before: it may be fine already.
  const now = mine.find((w) => w.checking)
  const teams = (w: Watch) => /teams\.(microsoft\.com|cloud\.microsoft|live\.com)/.test(w.url)
  if (now) return [s.browserStep || (teams(now) && !now.fresh ? 'Connecting to Teams…' : `Checking ${now.name.replace(/^watch: /, '')} now…`), 'checking']
  const bad = mine.find((w) => w.problem)
  if (bad) return [bad.problem!, 'problem']
  if (mine.some((w) => w.retrying)) return ['Connecting to Teams… (retrying)', 'waiting']
  const hm = (t: string) => new Date(t).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
  const names = mine.map((w) => w.name.replace(/^watch: /, '')).join(', ')
  const last = mine.map((w) => w.last).filter(Boolean).sort().pop()
  const next = mine.map((w) => w.next).filter(Boolean).sort()[0]
  const recent = s.browserStep && Date.now() - s.browserStepAt < 30_000 && !bad ? ` · ${s.browserStep}` : ''
  return [(last && next ? `Watching ${names} · next check ${hm(next)} (last ${hm(last)})` : last ? `Watching ${names} · checking soon` : `Watching ${names} · first check within a minute`) + recent, 'waiting']
}

/** Something an agent posted in Slack or Teams (posts.rs). */
export interface Post {
  id: string
  at: string
  app: string
  place: string
  text: string
  workspace: string
  chat: string
  state: 'posting' | 'posted' | 'failed'
  error: string | null
  /** Where to see it (the message, its thread or channel). */
  link?: string | null
}

/** An auto reply to a mention in Slack or Teams (replies.rs). */
export interface Reply {
  id: string
  link: string
  app: string
  place: string
  kind: string
  from: string
  message: string
  text: string
  state: 'pending' | 'sending' | 'sent' | 'discarded' | 'failed'
  auto: boolean
  error: string | null
  /** The posted message's own link. */
  posted_link?: string | null
  /** The chat never said it posted it: it may be posted or not. */
  unconfirmed?: boolean
  at: string
  sent_at: string | null
  discarded_at?: string | null
  /** A job request handed to an existing job's chat (its name). */
  sent_to?: string | null
  acked?: boolean
  /** A request for work: the job proposed (made once id is set). */
  job?: { title: string; prompt: string; id?: string | null; crew?: string | null }
  /** The chat that drafted it (for a crew job, the job and who does it). */
  by?: { chat: string; crew?: string | null; job?: string | null } | null
}

export interface Review {
  url: string
  repo: string
  number: number
  title: string
  author: string
  workspace: string | null
  state: 'reviewing' | 'waiting_fix' | 'waiting' | 'approved' | 'commented' | 'closed'
  waiting_for?: string | null
  checks?: string | null
  updated_at: string
  dismissed: boolean
  reply_to: string | null
  /** Blocking comments still unresolved, of how many. */
  blockers: [number, number] | null
  hold?: string | null
  /** Paused by the user: its chat stopped, the PR not watched until resumed. */
  paused?: boolean
  /** Where it runs, and how that is going. */
  run?: { on: 'local' | 'jenkins'; phase: 'queued' | 'sending' | 'running' | 'done' | 'failed' | 'cancel' | 'stopped'; link?: string | null; note?: string | null } | null
  rounds: { id: string; verdict: string; findings: number; summary: string; logged_in: string | null }[]
}

/** The agents awak runs, in the order menus list them. */
export type Agent = 'claude' | 'codex' | 'antigravity'
export const AGENTS: Record<Agent, string> = { claude: 'Claude', codex: 'Codex', antigravity: 'Antigravity' }

export interface Account {
  id: string
  name: string
  config_dir: string
  /** The agent it is a login of; absent: Claude. */
  agent?: Agent
}

export interface Usage {
  /** The short window (Claude's 5 hours) and the long one (its week). */
  five_hour: [number, number] | null
  seven_day: [number, number] | null
  /** Their lengths in minutes when not 5 hours and a week (Codex's plans). */
  short_mins?: number
  long_mins?: number
}

/** The agent an account (an id, or none: the default) is a login of. */
export function agentOf(account: string | null | undefined): Agent {
  return s.accounts.find((a) => a.id === (account || 'default'))?.agent ?? 'claude'
}

/** A plan window, short, by its length: "5 h", "week", "30 days". */
export function windowTag(mins: number): string {
  if (mins === 10080) return 'week'
  if (mins === 1440) return 'day'
  if (mins >= 1440 && mins % 1440 === 0) return `${mins / 1440} days`
  if (mins >= 60 && mins % 60 === 0) return `${mins / 60} h`
  return `${mins} min`
}

/** Accounts as menus list them: Claude's first, then Codex's, then
 *  Antigravity's. */
export function byAgent(accounts: Account[]): Account[] {
  const order = Object.keys(AGENTS)
  const at = (a: Account) => order.indexOf(a.agent ?? 'claude')
  return [...accounts].sort((a, b) => at(a) - at(b))
}

/** An account as account menus show it: marked with its agent, with how
 *  much of its plan is used ("Claude · Work · 12% of 5 h", "Codex · Free ·
 *  25% of 30 days"). */
export function accountLabel(a: Account): string {
  const u = s.usages[a.id]
  const [short, long] = windowTags(a.id)
  const w = u?.five_hour ?? u?.seven_day
  const pct = w ? (w[1] > 0 && w[1] * 1000 <= Date.now() ? 0 : Math.round(w[0] * 100)) : null
  return `${AGENTS[a.agent ?? 'claude']} · ${a.name}${pct === null ? '' : ` · ${pct}% of ${u?.five_hour ? short : long}`}`
}

/** An account's windows' tags: [short, long]. */
export function windowTags(id: string): [string, string] {
  const u = s.usages[id]
  return [windowTag(u?.short_mins ?? 300), windowTag(u?.long_mins ?? 10080)]
}

/** A plugin (plugins.rs View): its state, what it contributes, its sidebar items and settings (secrets left out). */
export interface PluginView {
  name: string
  dir: string
  status: string
  error: string
  info: any
  sidebar: any[]
  tools: string[]
  settings: Record<string, string>
  secret_set: string[]
  /** Where it came from, when installed from git (plugin_git.rs). */
  source?: GitSource | null
  /** Being fetched or reinstalled from its repo now. */
  updating?: boolean
}

/** A git plugin's source.json: url, ref (empty: default branch), folder, installed commit, kind (branch, default, tag, commit). */
export interface GitSource {
  url: string
  ref: string
  path: string
  commit: string
  kind: string
  auto_update: boolean
  checked: string
  error: string
}

/** The plugin folders in a git repo at a ref (plugin_git::find). */
export interface GitListing {
  url: string
  ref: string
  kind: string
  commit: string
  plugins: { path: string; name: string; description: string }[]
}

/** A skill a chat drafted, waiting to be saved or discarded (skills.rs). */
export interface SkillDraft {
  id: string
  name: string
  description: string
  text: string
  workspace: string
  chat: string
  cwd: string
  at: string
}

/** Repetitive work awak noticed (learn.rs). */
export interface Repeat {
  key: string
  title: string
  repos: string[]
  times: number
  finished: number
  usd_each: number
  tokens_each: number
  remaining: string[]
  learning: string | null
  draft: string | null
  text: string
}

/** A playbook learned from repetitive work, waiting for review (learn.rs). */
export interface PlaybookDraft {
  id: string
  name: string
  description: string
  text: string
  scripts: [string, string][]
  skill: string | null
  workspace: string
  chat: string
  key: string | null
  learned: { from: string[]; usd: number; tokens: number } | null
  todo: string[]
  model: string | null
  recommend: string
  at: string
}

export interface Toast {
  id: number
  ws: string | null
  title: string
  body: string
  /** An agent waits for the user: stays until answered or opened. */
  sticky?: boolean
}

/** What the main pane shows. */
export type View =
  | { k: 'home' }
  | { k: 'ws'; id: string }
  | { k: 'new' }
  | { k: 'quick' }
  | { k: 'schedules' }
  | { k: 'settings' }
  | { k: 'hire' }
  | { k: 'crew'; id: string; tab: CrewTab }
  | { k: 'board' }
  | { k: 'knowledge' }
  | { k: 'usage' }
  | { k: 'replies' }
  | { k: 'skills' }
  | { k: 'playbooks' }
  | { k: 'plugin'; plugin: string; page: string }

function savedView(): View {
  try {
    const v = JSON.parse(localStorage.getItem('awak-view') ?? 'null')
    if (v && typeof v.k === 'string') return v
  } catch {}
  return { k: 'home' }
}

/** The Jira credentials found in the server's environment, without the token. */
/** What the server found in JENKINS_* variables. */
export interface JenkinsEnv { url: string; job: string; user: string; token_set: boolean }
export interface JiraEnv { token_set: boolean; token_var: string; email_var: string; email: string; url_var: string; url: string; from_shell: boolean }

export const s = $state({
  authed: false,
  checked: false,
  connected: false,
  home: '',
  /** The Settings tab to open next (a ticket's "Jira settings"), then cleared. */
  settingsTab: '',
  /** Whether the server can keep Antigravity's conversations in memory. */
  agyMemory: false,
  /** What Antigravity last said it has, and Claude Code's model names. */
  agyHas: null as { models: string[]; efforts: string[] } | null,
  claudeModels: [] as string[],
  host: '',
  version: '',
  terminal: false,
  workspaces: [] as Ws[],
  reviews: [] as Review[],
  replies: [] as Reply[],
  skillDrafts: [] as SkillDraft[],
  playbookDrafts: [] as PlaybookDraft[],
  repeats: [] as Repeat[],
  /** Bumped when runs, drafts or repeats change: the Playbooks page reads them again. */
  playbookTick: 0,
  plugins: [] as PluginView[],
  pluginsDir: '',
  posts: [] as Post[],
  /** Pages awak watches without AI (pagewatch.rs). */
  watches: [] as Watch[],
  /** The Slack connector (MCP) connected on an account: true, false, or not seen yet. */
  slackConnector: null as boolean | null,
  /** What awak's background browser is doing (or last did), and when. */
  browserStep: '',
  browserStepAt: 0,
  /** Chat-view terminal workspaces shown as their terminal for now. */
  showTerminal: {} as Record<string, boolean>,
  schedules: [] as Schedule[],
  crews: [] as Crew[],
  jobs: [] as Job[],
  settings: null as Settings | null,
  defaults: null as Settings | null,
  /** Which JIRA_* variables the server has (never the token); null: not read yet. */
  jira: null as JiraEnv | null,
  jenkins: null as JenkinsEnv | null,
  usage: null as Usage | null,
  accounts: [] as Account[],
  usages: {} as Record<string, Usage>,
  forecasts: null as Forecasts | null,
  presets: [] as { name: string; blurb: string; traits: Traits }[],
  traits: [] as { name: string; low: string; high: string }[],
  modes: [] as { id: string; label: string }[],
  genders: [] as { id: string; label: string; pronouns: string }[],
  pushKey: '',
  view: savedView(),
  events: {} as Record<string, any[]>,
  drafts: {} as Record<string, string>,
  /** The chat open last (Skills' Use puts /name in its message box). */
  lastWs: null as string | null,
  toasts: [] as Toast[],
  /** Sidebar shown on narrow screens (iPad portrait, phones). */
  nav: true,
  /** The Done column's range (board and report). */
  doneRange: (localStorage.getItem('awak-done-range') ?? 'all') as DoneRange,
  /** Ticks every second: elapsed times of running jobs. */
  now: Date.now(),
})

export class ApiError extends Error {
  status: number
  constructor(status: number, msg: string) {
    super(msg)
    this.status = status
  }
}

export async function api<T = any>(method: string, path: string, body?: unknown): Promise<T> {
  const r = await fetch(path, {
    method,
    credentials: 'same-origin',
    headers: body !== undefined ? { 'Content-Type': 'application/json' } : {},
    body: body !== undefined ? JSON.stringify(body) : undefined,
  })
  if (r.status === 401 && path !== '/api/login') {
    s.authed = false
    throw new ApiError(401, 'Sign in first')
  }
  if (!r.ok) throw new ApiError(r.status, (await r.text()) || r.statusText)
  const t = await r.text()
  return (t ? JSON.parse(t) : null) as T
}

/** Runs an API call and shows its error, if any, as a toast titled with
 *  what failed ("Couldn't rename"). */
export async function run<T>(p: Promise<T>, title = "Couldn't finish that"): Promise<T | undefined> {
  try {
    return await p
  } catch (e: any) {
    toast({ ws: null, title, body: e?.message ?? String(e) })
    return undefined
  }
}

/** A question for the shared ConfirmDialog (App.svelte). */
export interface ConfirmAsk {
  title: string
  body?: string
  /** The verb on the confirm button ("Delete"). */
  confirm: string
  /** The safe button ("Keep"); default "Cancel". */
  cancel?: string
  /** Destructive: the confirm button is red and the safe one has focus. */
  danger?: boolean
}
export const confirming = $state({ ask: null as (ConfirmAsk & { done: (ok: boolean) => void }) | null })

/** Asks in the shared dialog; resolves true when confirmed. */
export function confirmAsk(ask: ConfirmAsk): Promise<boolean> {
  confirming.ask?.done(false)
  return new Promise((resolve) => {
    confirming.ask = {
      ...ask,
      done: (ok) => {
        confirming.ask = null
        resolve(ok)
      },
    }
  })
}

/** Screen-reader announcements (a polite live region in App.svelte). */
export const live = $state({ msg: '' })
export function announce(msg: string) {
  live.msg = ''
  setTimeout(() => (live.msg = msg), 50)
}

/** The agent a chat runs, by name: "Claude", "Codex" or "Antigravity". */
export const agentName = (account: string | null | undefined) => AGENTS[agentOf(account)]

/** A tool id as people read it: mcp__claude_ai_Slack__send_message →
 *  "Slack: send message"; built-ins (Bash, Edit) stay as they are. */
export function toolLabel(name: string): string {
  if (!name.startsWith('mcp__')) return name
  const rest = name.slice(5)
  const i = rest.indexOf('__')
  if (i < 0) return rest.replace(/_/g, ' ')
  const server = rest.slice(0, i).replace(/^claude_ai_/, '').replace(/_/g, ' ')
  const tool = rest.slice(i + 2).replace(/_/g, ' ')
  return `${server}: ${tool}`
}

/** Each view has its own URL, so Back/Forward (and the iPad's swipe) move
 * between views instead of leaving the app. `/w/` because `/ws` is the
 * live socket. */
export function viewPath(v: View): string {
  switch (v.k) {
    case 'home':
      return '/'
    case 'ws':
      return `/w/${encodeURIComponent(v.id)}`
    case 'crew':
      return `/crew/${encodeURIComponent(v.id)}${v.tab === 'chat' ? '' : '/' + v.tab}`
    case 'plugin':
      return `/plugin/${encodeURIComponent(v.plugin)}/${encodeURIComponent(v.page)}`
    default:
      return `/${v.k}`
  }
}

export function pathView(path: string): View | null {
  const parts = path.split('/').filter(Boolean).map(decodeURIComponent)
  if (parts.length === 0) return { k: 'home' }
  const [a, b, c] = parts
  if (a === 'w' && b) return { k: 'ws', id: b }
  if (a === 'plugin' && b && c) return { k: 'plugin', plugin: b, page: c }
  if (a === 'crew' && b) {
    const tab = (['chat', 'board', 'report', 'memory', 'about'] as const).find((t) => t === c) ?? 'chat'
    return { k: 'crew', id: b, tab }
  }
  if (['new', 'quick', 'schedules', 'settings', 'hire', 'board', 'knowledge', 'replies', 'usage', 'skills', 'playbooks'].includes(a) && !b) return { k: a } as View
  return null
}

/** Whether a view's workspace or crew member still exists. */
export function viewExists(v: View): boolean {
  if (v.k === 'ws') return !!wsById(v.id)
  if (v.k === 'crew') return !!crewById(v.id)
  if (v.k === 'plugin') return s.plugins.some((p) => p.name === v.plugin)
  return true
}

/** A page with changes not saved says whether leaving for a view may go on now. */
export const leaving: { guard: ((v: View) => boolean) | null } = { guard: null }

/** Shows a view. `push` adds a history entry (the default), `replace`
 * swaps the current one (tabs, a deleted workspace), `none` is for Back. */
export function go(v: View, mode: 'push' | 'replace' | 'none' = 'push') {
  // A page with unsaved changes (Settings) asks first, and goes on itself.
  if (leaving.guard && !leaving.guard(v)) {
    if (mode === 'none') history.pushState({ awak: 1 }, '', viewPath(s.view))
    return
  }
  const path = viewPath(v)
  if (mode === 'replace' || (mode === 'push' && path === location.pathname)) history.replaceState({ awak: 1 }, '', path)
  else if (mode === 'push') history.pushState({ awak: 1 }, '', path)
  if (s.view.k === 'ws') s.lastWs = s.view.id
  s.view = v
  s.nav = false
  localStorage.setItem('awak-view', JSON.stringify(v))
  const id = viewWs(v)
  if (id) {
    loadEvents(id)
    markSeen(id)
  }
}

/** The workspace whose chat a view shows. */
export function viewWs(v: View): string | null {
  if (v.k === 'ws') return v.id
  if (v.k === 'crew' && v.tab === 'chat') return s.crews.find((c) => c.id === v.id)?.desk ?? null
  return null
}

export const wsById = (id: string | null | undefined) => (id ? (s.workspaces.find((w) => w.id === id) ?? null) : null)
export const crewById = (id: string | null | undefined) => (id ? (s.crews.find((c) => c.id === id) ?? null) : null)

export async function loadState() {
  const st = await api('POST', '/api/state')
  s.workspaces = st.workspaces
  s.reviews = st.reviews ?? []
  s.replies = st.replies ?? []
  s.skillDrafts = st.skill_drafts ?? []
  s.playbookDrafts = st.playbook_drafts ?? []
  s.repeats = st.repeats ?? []
  s.plugins = st.plugins ?? []
  s.pluginsDir = st.plugins_dir ?? ''
  s.posts = st.posts ?? []
  s.watches = st.watches ?? []
  s.slackConnector = st.slack_connector ?? null
  s.schedules = st.schedules
  s.crews = st.crews
  s.jobs = st.jobs
  s.settings = st.settings
  s.defaults = st.defaults
  s.jira = st.jira ?? null
  s.jenkins = st.jenkins ?? null
  s.usage = st.usage
  s.accounts = st.accounts
  s.usages = st.usages ?? {}
  s.forecasts = st.forecasts ?? null
  s.home = st.home
  s.host = st.host
  s.agyMemory = !!st.agy_memory
  s.agyHas = st.agy_has ?? null
  s.claudeModels = st.claude_models ?? []
  s.version = st.version
  s.terminal = st.terminal
  s.presets = st.presets
  s.traits = st.traits
  s.modes = st.modes
  s.genders = st.genders
  s.pushKey = st.push_key
  s.authed = true
  const v = s.view
  if ((v.k === 'ws' && !wsById(v.id)) || (v.k === 'crew' && !crewById(v.id))) s.view = { k: 'home' }
}

/** A key from the server, safe to index the store's maps with (never one
 * that reaches Object's prototype). */
const safe = (k: string) => (k === '__proto__' || k === 'constructor' || k === 'prototype' ? `_${k}` : k)

export async function loadEvents(id: string) {
  id = safe(id)
  // Live events that arrive while this loads are kept and merged by seq.
  if (!s.events[id]) s.events[id] = []
  const fresh: any[] = await api('POST', `/api/events/${id}?limit=800`)
  const last = fresh.length ? fresh[fresh.length - 1].seq : 0
  s.events[id] = fresh.concat((s.events[id] ?? []).filter((e) => e.seq > last))
}

export function markSeen(id: string) {
  const w = wsById(id)
  if (w && w.unread > 0) api('POST', `/api/workspaces/${id}/do/seen`).catch(() => {})
}

let toastId = 0
export function toast(t: Omit<Toast, 'id'>) {
  const id = ++toastId
  // Newest first; only a few are kept.
  s.toasts = [{ id, ...t }, ...s.toasts.filter((x) => !(t.sticky && x.sticky && x.ws === t.ws))].slice(0, 6)
  if (!t.sticky) setTimeout(() => dismissToast(id), 7000)
}

export function dismissToast(id: number) {
  s.toasts = s.toasts.filter((x) => x.id !== id)
}

/** Opens what a notification is about. */
export function openWs(id: string | null) {
  const w = wsById(id)
  if (!w) return
  if (w.crew && !w.job) go({ k: 'crew', id: w.crew, tab: 'chat' })
  else go({ k: 'ws', id: w.id })
}

function onNotify(m: { id: string | null; title: string; body: string; urgent?: boolean }) {
  if (!document.hidden && m.id && viewWs(s.view) === m.id) return
  toast({ ws: m.id, title: m.title, body: m.body, sticky: !!m.urgent })
}

function onMessage(m: any) {
  switch (m.t) {
    case 'ws': {
      const i = s.workspaces.findIndex((w) => w.id === m.ws.id)
      if (i >= 0) s.workspaces[i] = m.ws
      else s.workspaces.push(m.ws)
      if (viewWs(s.view) === m.ws.id && m.ws.unread > 0 && !document.hidden) markSeen(m.ws.id)
      // Answered (or back at work): its waiting toast goes; so does it once the chat is open.
      if (m.ws.status !== 'waiting' || viewWs(s.view) === m.ws.id) s.toasts = s.toasts.filter((x) => !(x.sticky && x.ws === m.ws.id))
      break
    }
    case 'del':
      s.workspaces = s.workspaces.filter((w) => w.id !== m.id)
      if (s.view.k === 'ws' && s.view.id === m.id) go({ k: 'home' }, 'replace')
      break
    case 'ev':
      {
        const list = s.events[m.id]
        if (list && !list.slice(-50).some((e) => e.seq === m.ev.seq)) list.push(m.ev)
      }
      if (m.ev.type === 'assistant' || m.ev.type === 'result') s.drafts[safe(m.id)] = ''
      break
    case 'delta':
      s.drafts[safe(m.id)] = (s.drafts[safe(m.id)] ?? '') + m.text
      break
    case 'notify':
      onNotify(m)
      break
    case 'reviews':
      s.reviews = m.list
      break
    case 'replies':
      s.replies = m.list
      break
    case 'skills':
      s.skillDrafts = m.drafts
      break
    case 'playbooks':
      s.playbookDrafts = m.drafts
      s.repeats = m.suggestions
      s.playbookTick++
      break
    case 'plugins':
      s.plugins = m.list
      break
    case 'posts':
      s.posts = m.list
      break
    case 'watches':
      s.watches = m.list
      break
    case 'browserstep':
      s.browserStep = m.text
      s.browserStepAt = Date.now()
      break
    case 'scheds':
      s.schedules = m.list
      break
    case 'usage':
      s.usage = m.usage
      break
    case 'forecasts':
      s.forecasts = m.forecasts
      break
    case 'accountusage':
      s.usages[safe(m.account)] = m.usage
      break
    case 'crews':
      s.crews = m.crews
      s.jobs = m.jobs
      break
    case 'reload':
      if (s.events[m.id]) loadEvents(m.id)
      break
    case 'resync':
      loadState()
      for (const id of Object.keys(s.events)) loadEvents(id)
      break
  }
}

let socket: WebSocket | null = null
let retry = 1000

export function connect() {
  if (socket) return
  const proto = location.protocol === 'https:' ? 'wss' : 'ws'
  const ws = new WebSocket(`${proto}://${location.host}/ws`)
  socket = ws
  ws.onopen = async () => {
    s.connected = true
    retry = 1000
    // Catch up on anything missed while disconnected.
    await loadState().catch(() => {})
    const id = viewWs(s.view)
    if (id) loadEvents(id).catch(() => {})
  }
  ws.onmessage = (e) => onMessage(JSON.parse(e.data))
  ws.onclose = () => {
    s.connected = false
    socket = null
    if (!s.authed) return
    setTimeout(connect, retry)
    retry = Math.min(retry * 2, 10000)
  }
}

window.addEventListener('popstate', () => {
  if (!s.authed) return
  const v = pathView(location.pathname) ?? { k: 'home' }
  go(viewExists(v) ? v : { k: 'home' }, viewExists(v) ? 'none' : 'replace')
})

// iPadOS suspends home screen apps in the background and the socket dies
// quietly; reconnect and catch up as soon as the app is visible again.
document.addEventListener('visibilitychange', () => {
  if (document.hidden || !s.authed) return
  if (!socket || socket.readyState > 1) {
    socket = null
    connect()
  } else {
    loadState().catch(() => {})
  }
  const id = viewWs(s.view)
  if (id) markSeen(id)
})

export function statusLabel(w: Ws): string {
  if (w.status === 'waiting')
    return w.pending[0]?.tool_name === 'AskUserQuestion' ? 'has a question' : w.pending.length ? 'needs permission' : 'needs you'
  if (w.watching && (w.status === 'idle' || w.status === 'stopped')) return 'watching'
  return w.status
}

export function shortPath(p: string): string {
  return s.home && p.startsWith(s.home) ? '~' + p.slice(s.home.length) : p
}

export const jobsOf = (crew: string) => s.jobs.filter((j) => j.crew === crew)

export function pronouns(c: Crew): string {
  return s.genders.find((g) => g.id === c.gender)?.pronouns ?? ''
}

/** A crew member's desk workspace. */
export const deskOf = (c: Crew) => wsById(c.desk)

/** Status of a crew member: their desk, or working while a job runs. */
export function crewStatus(c: Crew): Status {
  const desk = deskOf(c)
  if (desk?.status === 'waiting') return 'waiting'
  const workers = jobsOf(c.id)
    .filter((j) => j.column === 'doing')
    .map((j) => wsById(j.worker))
  if (workers.some((w) => w?.status === 'waiting')) return 'waiting'
  if (desk?.status === 'working' || workers.length) return 'working'
  return desk?.status === 'error' ? 'error' : 'idle'
}

export function ago(iso: string | null | undefined): string {
  if (!iso) return ''
  const sec = Math.max(0, Math.round((Date.now() - new Date(iso).getTime()) / 1000))
  if (sec < 60) return 'just now'
  if (sec < 3600) return `${Math.floor(sec / 60)} min ago`
  if (sec < 86400) return `${Math.floor(sec / 3600)} h ago`
  return new Date(iso).toLocaleDateString()
}

/** A job's chat is titled by its job; any other chat by its name. */
/** The inbox chat (awak's own), shown as the Concierge. */
// The inbox chat, whether or not it checks Slack and Teams (then it is a
// review chat too).
export const isConcierge = (w: Ws) => w.name === 'inbox' && !w.crew
export const wsTitle = (w: Ws) => (isConcierge(w) ? 'Concierge' : (w.job && s.jobs.find((j) => j.id === w.job)?.title) || w.name)

export const accountName = (id: string | null | undefined) =>
  s.accounts.find((a) => a.id === (id || 'default'))?.name ?? id ?? 'Default'

/** "45k" */
export function kTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1e6).toFixed(1)}M`
  return n >= 1000 ? `${Math.round(n / 1000)}k` : `${n}`
}

/** One line about an event: the reply, the tool being used, or the prompt
 * (the same as the desktop app's). */
export function snippet(ev: any): string | null {
  switch (ev?.type) {
    case 'assistant': {
      const blocks: any[] = ev.message?.content ?? []
      for (const b of [...blocks].reverse()) {
        if (b.type === 'text' && b.text?.trim()) return b.text.trim()
        if (b.type === 'tool_use') return `${b.name}: ${toolSummary(b)}`
      }
      return null
    }
    case 'result':
      return ev.result?.trim() || null
    case 'awak_user':
      return ev.text ? `You: ${ev.text}` : null
  }
  return null
}

/** The latest bit of a workspace's session (its events must be loaded). */
export function latestSnippet(id: string | null | undefined): string {
  const evs = (id && s.events[id]) || []
  for (let i = evs.length - 1; i >= 0; i--) {
    const t = snippet(evs[i])
    if (t) return t
  }
  return ''
}

export type DoneRange = 'all' | 'today' | 'week' | 'month'
export const DONE_RANGES: [DoneRange, string][] = [
  ['all', 'All'],
  ['today', 'Today'],
  ['week', 'Last 7 days'],
  ['month', 'Last 30 days'],
]

export function setDoneRange(r: DoneRange) {
  s.doneRange = r
  localStorage.setItem('awak-done-range', r)
}

/** Whether a job finished at `iso` is in the chosen range. */
export function inDoneRange(iso: string | null | undefined): boolean {
  if (s.doneRange === 'all') return true
  if (!iso) return false
  const t = new Date(iso).getTime()
  if (s.doneRange === 'today') return new Date(t).toDateString() === new Date().toDateString()
  const days = s.doneRange === 'week' ? 7 : 30
  return Date.now() - t <= days * 86400000
}

/** The last few steps of a workspace's session, oldest first. */
export function recentSteps(id: string | null | undefined, n = 3): string[] {
  const evs = (id && s.events[id]) || []
  const out: string[] = []
  for (let i = evs.length - 1; i >= 0 && out.length < n; i--) {
    const t = snippet(evs[i])
    if (t && out[0] !== t) out.unshift(t)
  }
  return out
}

/** "1m 20s" since `iso`, following the clock. */
export function elapsed(iso: string | null | undefined): string {
  if (!iso) return ''
  const sec = Math.max(0, Math.round((s.now - new Date(iso).getTime()) / 1000))
  if (sec < 60) return `${sec}s`
  if (sec < 3600) return `${Math.floor(sec / 60)}m ${sec % 60}s`
  return `${Math.floor(sec / 3600)}h ${Math.floor(sec / 60) % 60}m`
}

setInterval(() => {
  if (s.jobs.some((j) => j.column === 'doing')) s.now = Date.now()
}, 1000)

/** "45k tokens (+300k cached)": what a session used; cached input is cheap. */
/** The sidebar's sections, top to bottom: the user's order, unknown keys
 * dropped and missing ones added (as app.rs sidebar_order does). */
/** The plugins in the user's order (Settings → Plugins, ▲▼): the order first, the rest by name. */
export function pluginsInOrder(): PluginView[] {
  const order: string[] = s.settings?.plugin_order ?? []
  const rest = s.plugins.filter((p) => !order.includes(p.name)).sort((a, b) => a.name.localeCompare(b.name))
  return [...order.map((n) => s.plugins.find((p) => p.name === n)).filter((p): p is PluginView => !!p), ...rest]
}

/** A plugin's status colour (ok, failed, running, waiting, info). */
export function pluginColor(st: string): string {
  return ({ ok: 'var(--green)', failed: 'var(--red)', running: 'var(--blue)', waiting: 'var(--orange)', info: 'var(--accent)' } as Record<string, string>)[st] ?? 'var(--muted)'
}

export const SIDEBAR_SECTIONS: [string, string][] = [['crew', 'Crew'], ['reviews', 'Reviews'], ['replies', 'Replies'], ['chats', 'Concierge and review log']]
export function sidebarOrder(saved: string[] | undefined): string[] {
  const keys = SIDEBAR_SECTIONS.map(([k]) => k)
  const out = (saved ?? []).filter((k, i, a) => keys.includes(k) && a.indexOf(k) === i)
  return [...out, ...keys.filter((k) => !out.includes(k))]
}

export function tokensLine(w: { tokens_in: number; tokens_out: number; tokens_cached: number; api_usd?: number } | null | undefined): string {
  if (!w || !(w.tokens_in + w.tokens_out)) return ''
  const main = `${kTokens(w.tokens_in + w.tokens_out)} tokens`
  const line = w.tokens_cached ? `${main} (+${kTokens(w.tokens_cached)} cached)` : main
  // What the same tokens would cost through the API, to compare.
  return w.api_usd ? `${line} · ≈ $${w.api_usd.toFixed(2)} at API prices` : line
}
