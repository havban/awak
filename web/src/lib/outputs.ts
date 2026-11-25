/** What a chat produced, for its Outputs panel: the links in Claude's
 *  replies, commands and their output (pull requests, tickets, builds,
 *  artifacts, pages), and the files it wrote or edited. The same rules as
 *  the desktop app (crates/awak/src/outputs.rs). */

export type Kind = 'pr' | 'ticket' | 'build' | 'artifact' | 'web'
export type Link = { url: string; kind: Kind; label: string }
export type Outputs = { links: Link[]; files: string[] }

export const KINDS: [Kind, string][] = [
  ['pr', 'Pull requests and issues'],
  ['ticket', 'Tickets'],
  ['build', 'Builds'],
  ['artifact', 'Artifacts'],
  ['web', 'Links'],
]

/** The http(s) links in text, leaving out API calls and this machine. */
export function linksIn(text: string): string[] {
  const out: string[] = []
  for (const m of text.matchAll(/https?:\/\/[^\s"'`<>|\\{}]+/g)) {
    let url = m[0]
    for (;;) {
      let t = url.replace(/[.,;:!?\]*]+$/, '')
      if (t.endsWith(')') && (t.match(/\(/g)?.length ?? 0) < (t.match(/\)/g)?.length ?? 0)) t = t.slice(0, -1)
      if (t === url) break
      url = t
    }
    const host = url.split('://')[1]?.split(/[/?#]/)[0] ?? ''
    const noise = !host.includes('.') || host.startsWith('api.') || host.startsWith('localhost') || host.startsWith('127.') || url.includes('/api/')
    if (!noise && !out.includes(url)) out.push(url)
  }
  return out
}

/** A short name: "PR Instore#755", "PROJ-5669", "Jenkins · PR-755 #2", or the host and the end of the path. */
export function label(url: string): [Kind, string] {
  const after = url.split('://')[1] ?? url
  const [host, ...rest] = after.split(/[?#]/)[0].replace(/\/+$/, '').split('/')
  const path = rest.filter(Boolean)
  if (host === 'github.com' && path.length >= 4 && (path[2] === 'pull' || path[2] === 'issues'))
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

/** The outputs of a chat's events, most recent first, each once. */
export function outputsOf(events: any[]): Outputs {
  const links: Link[] = []
  const files: string[] = []
  const addText = (t: string) => {
    for (const url of linksIn(t)) {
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
  return { links: links.slice(0, 300), files: files.slice(0, 300) }
}
