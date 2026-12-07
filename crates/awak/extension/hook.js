// awak for Teams, in the Teams page itself (from its first moment): notes
// how Teams calls its own message service (the address and the sign-in
// headers it sends), so awak can post a message the same way in one call
// instead of typing into the page. Current Teams makes these calls from a
// worker, which this does not see; background.js then finds the sign-in in
// the page's storage. Stays in this page; sends nothing.
;(() => {
  if (window.__awakHook) return
  window.__awakHook = true
  const note = (url, headers) => {
    try {
      const u = String(url)
      const m = u.match(/^(https:\/\/[^/]+\/api\/chatsvc\/[a-z0-9-]+|https:\/\/[a-z0-9-]+\.ng\.msg\.teams\.microsoft\.com)\/v1\//i)
      if (!m) return
      const get = (k) => (headers instanceof Headers ? headers.get(k) : headers && (headers[k] || headers[k[0].toUpperCase() + k.slice(1)])) || ''
      const was = window.__awakChat || {}
      const auth = get('authentication')
      const authz = get('authorization')
      window.__awakChat = { base: m[1], auth: auth || was.auth || '', authz: /^bearer /i.test(authz) ? authz : was.authz || '' }
    } catch {}
  }
  const f = window.fetch
  // awak's own calls (background.js) go around this, so only Teams' own
  // sign-in is noted, never one awak reused.
  window.__awakFetch = f.bind(window)
  window.fetch = function (input, init) {
    note(input && input.url ? input.url : input, (init && init.headers) || (input && input.headers))
    return f.apply(this, arguments)
  }
  const open = XMLHttpRequest.prototype.open
  const set = XMLHttpRequest.prototype.setRequestHeader
  XMLHttpRequest.prototype.open = function (method, url) {
    this.__awakUrl = url
    return open.apply(this, arguments)
  }
  XMLHttpRequest.prototype.setRequestHeader = function (k, v) {
    const h = String(k).toLowerCase()
    if (h === 'authentication' || h === 'authorization') note(this.__awakUrl, { [h]: v })
    return set.apply(this, arguments)
  }
})()
