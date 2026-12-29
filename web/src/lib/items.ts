/** What the side panel beside a chat shows besides Outputs: a GitHub pull
 *  request, a GitHub issue, a Jira ticket or a Jenkins run or job, known by its link. As
 *  crates/awak/src/items.rs. */
import { isKey } from './outputs'

export type Item = { kind: 'pr' | 'issue' | 'ticket' | 'jenkins'; url: string; short: string }

/** The item a link opens, if any: a GitHub pull request or issue, or a
 *  ticket's page on a Jira site (one of `sites`, or a host like Jira's). */
export function itemOf(href: string, sites: string[]): Item | null {
  const gh = href.match(/^https:\/\/github\.com\/([\w.-]+)\/([\w.-]+)\/(pull|issues)\/(\d+)(?:[/?#]|$)/)
  if (gh) {
    const kind = gh[3] === 'pull' ? 'pr' : 'issue'
    return { kind, url: `https://github.com/${gh[1]}/${gh[2]}/${gh[3]}/${gh[4]}`, short: `${gh[2]}#${gh[4]}` }
  }
  const noQuery = href.split(/[?#]/)[0]
  // Jenkins: on a known one (`sites`), a host like Jenkins', or a job in a folder.
  const parts = noQuery.split('/')
  const first = parts.indexOf('job')
  if (first > 2 && /^https?:$/.test(parts[0])) {
    const last = parts.lastIndexOf('job') + 1
    if (!parts[last]) return null
    const job = parts.slice(0, last + 1).join('/')
    const root = parts.slice(0, first).join('/').toLowerCase()
    const h = parts[2].toLowerCase()
    if (!sites.some((s) => s.replace(/\/+$/, '').toLowerCase() === root) && !h.includes('jenkins') && !h.startsWith('ci.') && last <= first + 1) return null
    const n = /^\d+$/.test(parts[last + 1] ?? '') ? parts[last + 1] : ''
    const name = job.split('/job/').slice(1).slice(-2).join('/').replaceAll('%252F', '/').replaceAll('%2F', '/').replaceAll('%20', ' ')
    return { kind: 'jenkins', url: n ? `${job}/${n}` : job, short: n ? `${name} #${n}` : name }
  }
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

/** The Jenkins addresses known (the review job's, JENKINS_URL). As
 *  jenkins_page.rs roots. */
export function jenkinsRoots(addresses: (string | null | undefined)[]): string[] {
  const roots = addresses.map((a) => (a ?? '').trim().split('/job/')[0].replace(/\/+$/, '')).filter((r) => r.includes('://'))
  return [...new Set(roots)]
}

/** "2026-12-08T09:14:03.112+0000" → "2026-12-08 09:14". */
export const when = (t: string) => t.replace('T', ' ').slice(0, 16)
