import { toast } from './store.svelte'

/** Files pasted, dropped or picked into a message box are uploaded to awak
 * (POST /api/uploads) and their saved paths are inserted at the cursor, one
 * per line; Claude reads them from there. */

async function upload(f: File): Promise<string> {
  const r = await fetch('/api/uploads', {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'X-File-Name': encodeURIComponent(f.name || 'pasted'), 'Content-Type': 'application/octet-stream' },
    body: f,
  })
  if (r.status === 413) throw new Error(`${f.name} is too big (50 MB at most)`)
  if (!r.ok) throw new Error((await r.text()) || r.statusText)
  return (await r.json()).path
}

/** Pasted images often come without a name; give them one with the right type. */
function named(f: File): File {
  if (f.name && f.name !== 'image.png') return f
  const ext = f.type.split('/')[1]?.replace('jpeg', 'jpg') || 'bin'
  const stamp = new Date().toISOString().slice(0, 19).replace(/[-:T]/g, '')
  return new File([f], `pasted-${stamp}.${ext}`, { type: f.type })
}

/** Inserts text at the cursor and tells `bind:value` about it. */
function insert(el: HTMLTextAreaElement, add: string) {
  const a = el.selectionStart ?? el.value.length
  const b = el.selectionEnd ?? a
  const before = el.value.slice(0, a)
  const after = el.value.slice(b)
  // Each path on a line of its own (after "how do I start the run? " too).
  const pre = before && !before.endsWith('\n') ? '\n' : ''
  const post = after && !after.startsWith('\n') ? '\n' : ''
  el.value = before + pre + add + post + after
  const at = (before + pre + add).length
  el.setSelectionRange(at, at)
  el.dispatchEvent(new Event('input', { bubbles: true }))
}

export async function attachFiles(el: HTMLTextAreaElement, files: File[]) {
  if (!files.length) return
  el.classList.add('uploading')
  const paths: string[] = []
  try {
    for (const f of files) paths.push(await upload(named(f)))
  } catch (e: any) {
    toast({ ws: null, title: "Couldn't attach the file", body: e?.message ?? String(e) })
  } finally {
    el.classList.remove('uploading')
  }
  if (paths.length) {
    insert(el, paths.join('\n'))
    el.focus()
  }
}

/** Opens the file picker (the way to attach on an iPad or a phone). */
export function pickFiles(el: HTMLTextAreaElement | undefined) {
  if (!el) return
  const input = document.createElement('input')
  input.type = 'file'
  input.multiple = true
  input.onchange = () => attachFiles(el, [...(input.files ?? [])])
  input.click()
}

const hasFiles = (dt: DataTransfer | null) => !!dt && [...dt.types].includes('Files')

/** Svelte action for a textarea: paste or drop files to attach them. */
export function attachable(el: HTMLTextAreaElement) {
  const onPaste = (e: ClipboardEvent) => {
    const files = [...(e.clipboardData?.files ?? [])]
    if (!files.length) return
    e.preventDefault()
    attachFiles(el, files)
  }
  const onOver = (e: DragEvent) => {
    if (!hasFiles(e.dataTransfer)) return
    e.preventDefault()
    el.classList.add('dropping')
  }
  const onLeave = () => el.classList.remove('dropping')
  const onDrop = (e: DragEvent) => {
    el.classList.remove('dropping')
    const files = [...(e.dataTransfer?.files ?? [])]
    if (!files.length) return
    e.preventDefault()
    attachFiles(el, files)
  }
  el.addEventListener('paste', onPaste)
  el.addEventListener('dragover', onOver)
  el.addEventListener('dragleave', onLeave)
  el.addEventListener('drop', onDrop)
  return {
    destroy() {
      el.removeEventListener('paste', onPaste)
      el.removeEventListener('dragover', onOver)
      el.removeEventListener('dragleave', onLeave)
      el.removeEventListener('drop', onDrop)
    },
  }
}
