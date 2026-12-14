/** What a chat produced, for its Outputs panel: the links in Claude's
 *  replies, commands and their output (pull requests, tickets, builds,
 *  artifacts, pages), and the files it wrote or edited. The same rules as
 *  the desktop app (crates/awak/src/outputs.rs). */

export type Kind = 'pr' | 'ticket' | 'build' | 'artifact' | 'web'
export type Link = { url: string; kind: Kind; label: string }
/** `asked`: the links the user gave; `links`, `files`: what the chat made or found. */
export type Outputs = { asked: Link[]; links: Link[]; files: string[]; jira: string[] }

export const KINDS: [Kind, string][] = [
  ['pr', 'Pull requests and issues'],
  ['ticket', 'Tickets'],
  ['build', 'Builds'],
  ['artifact', 'Artifacts'],
  ['web', 'Links'],
]

/** Words shaped like ticket keys that are not tickets. */
const NOT_TICKETS = ['UTF', 'SHA', 'ISO', 'RFC', 'AES', 'PR', 'HTTP', 'TLS', 'SSL', 'MD', 'CVE', 'GPT', 'ES', 'COVID', 'IPV', 'X']

/** Whether a word is a ticket key ("PROJ-5670"); not a look-alike (UTF-8). */
export function isKey(w: string): boolean {
  const m = /^([A-Z][A-Z0-9]{1,9})-(\d{1,7})$/.exec(w)
  return !!m && !NOT_TICKETS.includes(m[1])
}

/** The ticket keys in text, where they are: bare words, not part of a path
 *  or link, not in `code`. A number right after a key, with as many digits,
 *  is shorthand for another in its project ("PROJ-5761 and 5774"). As
 *  outputs.rs ticket_keys. */
export function ticketKeys(text: string): { start: number; end: number; key: string }[] {
  const skip: [number, number][] = []
  for (const m of text.matchAll(/https?:\/\/\S+/g)) skip.push([m.index!, m.index! + m[0].length])
  const ticks = [...text.matchAll(/`/g)].map((m) => m.index!)
  for (let i = 0; i + 1 < ticks.length; i += 2) skip.push([ticks[i], ticks[i + 1] + 1])
  const skipped = (a: number, b: number) => skip.some(([s, e]) => s < b && a < e)
  const out: { start: number; end: number; key: string }[] = []
  const word = /[A-Za-z0-9\-/_]+/g
  let m: RegExpExecArray | null
  while ((m = word.exec(text))) {
    const w = m[0]
    const start = m.index
    let end = start + w.length
    if (w.includes('/') || !isKey(w) || skipped(start, end)) continue
    out.push({ start, end, key: w })
    const [project, num] = w.split('-')
    for (;;) {
      const sm = /^(, and |, | and | & | or |, or )(\d+)/.exec(text.slice(end))
      if (!sm) break
      const n0 = end + sm[1].length
      const n1 = n0 + sm[2].length
      const next = text.slice(n1, n1 + 2)
      const clean = !/^[\p{L}\p{N}\-%]/u.test(next) && !/^\.\d/.test(next)
      if (sm[2].length !== num.length || !clean || skipped(n0, n1)) break
      out.push({ start: n0, end: n1, key: `${project}-${sm[2]}` })
      end = n1
    }
    word.lastIndex = end
  }
  return out
}

/** The http(s) links in text, each in one form (a PR's /files page or a
 *  ticket's tracking query is the PR, the ticket), leaving out noise: API
 *  calls, this machine, a site's bare address, "create a pull request"
 *  links, XML and SVG namespaces, the "Generated with Claude Code" footer. */
export function linksIn(text: string): string[] {
  const out: string[] = []
  for (const url of allLinksIn(text)) {
    const after = url.split('://')[1] ?? ''
    const host = after.split(/[/?#]/)[0]
    const path = after.slice(host.length).split(/[?#]/)[0].replace(/^\/+|\/+$/g, '')
    const p = path.split('/')
    const noise =
      !host.includes('.') || host.startsWith('api.') || host.startsWith('localhost') || host.startsWith('127.') || host === 'www.w3.org' ||
      !path || url.includes('/api/') || (host === 'github.com' && p[2] === 'pull' && p[3] === 'new') || (host === 'claude.com' && path === 'claude-code')
    const c = canonical(url)
    if (!noise && !out.includes(c)) out.push(c)
  }
  return out
}

/** Query parameters that only track where a click came from. */
const TRACKING = ['atlOrigin', 'fbclid', 'gclid', 'ref', 'ref_src', 'source', 'si', 'igshid', 'mc_cid', 'mc_eid', '_hsenc', '_hsmi', 'spm', 'trk']

/** One form per thing: a GitHub PR or issue without its sub-page (/changes,
 *  /files, a comment), a ticket without query, a Jenkins build without its
 *  sub-page (/console, /artifact); any other link without its fragment and
 *  tracking parameters. The same rules as outputs.rs. */
function canonical(url: string): string {
  const [kind] = label(url)
  const [scheme, after = ''] = url.split('://')
  const noFrag = after.split('#')[0]
  const [rawPath, query = ''] = noFrag.split('?')
  const path = rawPath.replace(/\/+$/, '')
  const parts = path.split('/')
  if (kind === 'pr' && parts.length >= 5) return `${scheme}://${parts.slice(0, 5).join('/')}`
  if (kind === 'ticket') return `${scheme}://${path}`
  if (kind === 'build') {
    const j = parts.lastIndexOf('job')
    let end = j < 0 ? parts.length : Math.min(j + 2, parts.length)
    if (/^\d+$/.test(parts[end] ?? '')) end++
    return `${scheme}://${parts.slice(0, end).join('/')}`
  }
  const kept = query.split('&').filter((kv) => {
    const k = kv.split('=')[0]
    return k && !k.startsWith('utm_') && !TRACKING.includes(k)
  })
  return `${scheme}://${path}${kept.length ? '?' + kept.join('&') : ''}`
}

/** Every http(s) link in text, API calls included. */
function allLinksIn(text: string): string[] {
  const out: string[] = []
  for (const m of text.matchAll(/https?:\/\/[^\s"'`<>|\\{}]+/g)) {
    let url = m[0]
    // An HTML entity after a link ("…/svg&quot;") is not the link's.
    url = url.split(/&quot|&#|&gt|&lt/)[0]
    for (;;) {
      let t = url.replace(/[.,;:!?\]*]+$/, '')
      if (t.endsWith(')') && (t.match(/\(/g)?.length ?? 0) < (t.match(/\)/g)?.length ?? 0)) t = t.slice(0, -1)
      if (t === url) break
      url = t
    }
    if (!out.includes(url)) out.push(url)
  }
  return out
}

/** A short name: "PR shop-app#755", "PROJ-5669", "Jenkins · PR-755 #2", or the host and the end of the path. */
export function label(url: string): [Kind, string] {
  const after = url.split('://')[1] ?? url
  const [host, ...rest] = after.split(/[?#]/)[0].replace(/\/+$/, '').split('/')
  const path = rest.filter(Boolean)
  if (host === 'github.com' && path.length >= 4 && /^\d+$/.test(path[3]) && (path[2] === 'pull' || path[2] === 'issues'))
    return ['pr', `${path[2] === 'pull' ? 'PR' : 'Issue'} ${path[1]}#${path[3]}`]
  const b = path.indexOf('browse')
  if (b >= 0 && path[b + 1]) return ['ticket', path[b + 1]]
  const jobs = path.flatMap((p, i) => (p === 'job' && path[i + 1] ? [path[i + 1]] : []))
  if ((host.includes('jenkins') || jobs.length) && jobs.length) {
    const last = path.at(-1) ?? ''
    return ['build', `Jenkins · ${jobs.at(-1)}${/^\d+$/.test(last) ? ` #${last}` : ''}`]
  }
  if ((host === 'claude.ai' && path[0] === 'artifact') || after.includes('/artifact/')) return ['artifact', `Artifact · ${path.at(-1) ?? host}`]
  const tail = path.slice(-2).join('/')
  return ['web', tail ? `${host} · ${tail}` : host]
}

/** The outputs of a chat's events, most recent first, each once; `site`:
 *  the Jira site bare keys link to until the chat names one. */
export function outputsOf(events: any[], site?: string | null): Outputs {
  const asked: Link[] = []
  const links: Link[] = []
  const files: string[] = []
  // Jira sites the chat used: bare ticket keys ("PROJ-5670") link to them.
  const jira: string[] = []
  const learnJira = (t: string) => {
    for (const url of allLinksIn(t)) {
      const [scheme, after = ''] = url.split('://')
      const host = after.split(/[/?#]/)[0]
      const isJira = host.endsWith('.atlassian.net') || host.startsWith('jira.') || (url.includes('/browse/') && host.includes('jira'))
      const base = `${scheme}://${host}`
      if (isJira && !jira.includes(base)) jira.push(base)
    }
  }
  const tickets = (t: string): string[] => {
    const base = jira[0] ?? site
    if (!base) return []
    const out: string[] = []
    for (const { key } of ticketKeys(t)) {
      const url = `${base}/browse/${key}`
      if (!out.includes(url)) out.push(url)
    }
    return out
  }
  // Whoever mentioned a link first owns it: the user's stay theirs, and one
  // the chat made stays the chat's when the user pastes it back.
  const addAsked = (t: string) => {
    learnJira(t)
    for (const url of [...linksIn(t), ...tickets(t)]) {
      if (links.some((l) => l.url === url)) continue
      const i = asked.findIndex((l) => l.url === url)
      if (i >= 0) asked.splice(i, 1)
      const [kind, lbl] = label(url)
      asked.unshift({ url, kind, label: lbl })
    }
  }
  const addText = (t: string) => {
    learnJira(t)
    for (const url of [...linksIn(t), ...tickets(t)]) {
      if (asked.some((l) => l.url === url)) continue
      const i = links.findIndex((l) => l.url === url)
      if (i >= 0) links.splice(i, 1)
      const [kind, lbl] = label(url)
      links.unshift({ url, kind, label: lbl })
    }
  }
  const addFile = (f: string) => {
    const i = files.indexOf(f)
    if (i >= 0) files.splice(i, 1)
    files.unshift(f)
  }
  for (const ev of events) {
    if (ev.type === 'awak_user' && typeof ev.text === 'string') addAsked(ev.text)
    for (const b of ev.message?.content instanceof Array ? ev.message.content : []) {
      if (ev.type === 'assistant' && b.type === 'text') addText(b.text ?? '')
      else if (ev.type === 'assistant' && b.type === 'tool_use') {
        const f = ['Write', 'Edit', 'MultiEdit'].includes(b.name) ? b.input?.file_path : b.name === 'NotebookEdit' ? b.input?.notebook_path : null
        if (typeof f === 'string' && f) addFile(f)
        addText(JSON.stringify(b.input ?? {}))
      } else if (ev.type === 'user' && b.type === 'tool_result')
        addText(typeof b.content === 'string' ? b.content : (b.content ?? []).map((p: any) => p.text ?? '').join('\n'))
    }
  }
  if (site && !jira.includes(site)) jira.push(site)
  return { asked: asked.slice(0, 300), links: links.slice(0, 300), files: files.slice(0, 300), jira }
}
