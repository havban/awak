import { agentOf, AGENTS, s, type Settings } from './store.svelte'

export const EFFORTS: [string, string][] = [['low', 'Low'], ['medium', 'Medium'], ['high', 'High'], ['xhigh', 'Extra high'], ['max', 'Max']]
export const effortName = (e: string) => EFFORTS.find((x) => x[0] === e)?.[1] ?? e

/** The models to pick from (another can be typed). */
export function modelChoices(agent: string): string[] {
  return agent === 'claude' ? s.claudeModels : agent === 'antigravity' ? (s.agyHas?.models ?? []) : []
}

/** The efforts a model takes; empty: none to set (as models.rs efforts). */
export function effortsOf(agent: string, model: string): string[] {
  const m = model.trim().toLowerCase()
  const but = (...out: string[]) => EFFORTS.map((e) => e[0]).filter((e) => !out.includes(e))
  if (agent === 'codex') return []
  if (agent === 'antigravity') {
    if (/-(low|medium|high)$/.test(m)) return []
    return s.agyHas?.models.length ? but().filter((e) => s.agyHas!.efforts.includes(e)) : but('xhigh', 'max')
  }
  if (/claude-3|haiku-4|sonnet-4-[025]|opus-4-[012]/.test(m)) return []
  if (/opus-4-5/.test(m)) return but('xhigh', 'max')
  if (/(opus|sonnet)-4-6/.test(m)) return but('xhigh')
  return but()
}

/** The model new work on an account starts with; '': the agent's own
 *  default (as models.rs default_for). */
export function modelFor(f: Settings, agent: string, id: string, quick = false): string {
  const own = f.account_models?.[id]?.trim() ?? ''
  const all = agent === 'claude' ? (quick ? f.quick_model : f.model).trim() : ''
  return quick ? all || own : own || all
}

/** What a new chat on this account (as picked: '' is the setting) starts
 *  with, as one line. */
export function startsWith(picked: string, quick = false): string {
  const f = s.settings
  if (!f) return 'default'
  const id = picked || (quick ? f.quick_account : f.account)
  if (id === 'auto') return "the account's default"
  const agent = agentOf(id)
  const model = modelFor(f, agent, id, quick)
  const effort = [f.account_efforts?.[id], f.effort].find((e) => e && effortsOf(agent, model).includes(e))
  return (model || `${AGENTS[agent]}'s default model`) + (effort ? ` · ${effortName(effort)} effort` : '')
}
