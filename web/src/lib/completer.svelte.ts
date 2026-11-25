import { api } from './store.svelte'

/** Completion for a text box, like Claude Code's prompt: `/` at the start
 *  suggests commands and skills, `@` paths in the folder (same rules as
 *  complete.rs). `url` answers {items} for a {token}. */
export class Completer {
  sugg = $state<string[]>([])
  sel = $state(0)
  private start = 0
  private end = 0
  private n = 0

  constructor(
    private url: () => string,
    private get: () => string,
    private set: (t: string) => void,
  ) {}

  /** The `/` or `@` token ending at the cursor. */
  static tokenAt(t: string, cur: number): [number, string] | null {
    const before = t.slice(0, cur)
    const m = /\S*$/.exec(before)!
    const tok = m[0]
    if (tok.startsWith('@') || (tok.startsWith('/') && !before.slice(0, m.index).trim())) return [m.index, tok]
    return null
  }

  async refresh(el: HTMLInputElement | HTMLTextAreaElement | undefined) {
    if (!el) return
    const n = ++this.n
    const cur = el.selectionStart ?? 0
    const at = el.selectionEnd === cur ? Completer.tokenAt(this.get(), cur) : null
    if (!at) {
      this.sugg = []
      return
    }
    this.start = at[0]
    this.end = cur
    try {
      const r = await api<{ items: string[] }>('POST', this.url(), { token: at[1] })
      if (n !== this.n) return
      this.sugg = r.items.length === 1 && r.items[0] === at[1] ? [] : r.items
      this.sel = 0
    } catch {
      this.sugg = []
    }
  }

  pick(item: string, el: HTMLInputElement | HTMLTextAreaElement | undefined) {
    // A folder keeps completing; anything else ends with a space.
    const add = item.endsWith('/') ? item : item + ' '
    const t = this.get()
    this.set(t.slice(0, this.start) + add + t.slice(this.end))
    this.sugg = []
    const at = this.start + add.length
    setTimeout(() => {
      el?.focus()
      el?.setSelectionRange(at, at)
      if (add.endsWith('/')) this.refresh(el)
    })
  }

  /** The list's keys (↑↓ choose, Tab or Enter insert, Esc close); true when used. */
  key(e: KeyboardEvent, el: HTMLInputElement | HTMLTextAreaElement | undefined): boolean {
    if (!this.sugg.length || e.isComposing) return false
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      this.sel = (this.sel + (e.key === 'ArrowDown' ? 1 : this.sugg.length - 1)) % this.sugg.length
    } else if ((e.key === 'Tab' || e.key === 'Enter') && !e.shiftKey) {
      this.pick(this.sugg[this.sel], el)
    } else if (e.key === 'Escape') {
      this.sugg = []
    } else return false
    e.preventDefault()
    e.stopPropagation()
    return true
  }
}
