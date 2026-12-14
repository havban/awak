/** What the side panel beside a chat shows besides Outputs: a GitHub pull
 *  request, a GitHub issue or a Jira ticket, known by its link. As
 *  crates/awak/src/items.rs. */
import { isKey } from './outputs'

export type Item = { kind: 'pr' | 'issue' | 'ticket'; url: string; short: string }

/** The item a link opens, if any: a GitHub pull request or issue, or a
 *  ticket's page on a Jira site (one of `sites`, or a host like Jira's). */
export function itemOf(href: string, sites: string[]): Item | null {
  const gh = href.match(/^https:\/\/github\.com\/([\w.-]+)\/([\w.-]+)\/(pull|issues)\/(\d+)(?:[/?#]|$)/)
  if (gh) {
    const kind = gh[3] === 'pull' ? 'pr' : 'issue'
    return { kind, url: `https://github.com/${gh[1]}/${gh[2]}/${gh[3]}/${gh[4]}`, short: `${gh[2]}#${gh[4]}` }
  }
  const noQuery = href.split(/[?#]/)[0]
  const at = noQuery.indexOf('/browse/')
  if (at < 0 || !/^https?:\/\//.test(noQuery)) return null
  const key = noQuery.slice(at + 8).replace(/\/+$/, '')
  if (!isKey(key)) return null
  const site = noQuery.slice(0, at)
  const host = (site.split('://')[1] ?? '').split('/')[0].toLowerCase()
  const known = sites.some((s) => s.replace(/\/+$/, '').toLowerCase() === site.toLowerCase())
  const looks = host.endsWith('.atlassian.net') || host.startsWith('jira.') || host.includes('jira')
  return known || looks ? { kind: 'ticket', url: `${site}/browse/${key}`, short: key } : null
}

/** "2026-12-08T09:14:03.112+0000" → "2026-12-08 09:14". */
export const when = (t: string) => t.replace('T', ' ').slice(0, 16)
