// awak for Teams, in the Teams page itself (from its first moment): notes
// how Teams calls its own message service (the address and the sign-in
// header it sends), so awak can post a message the same way in one call
// instead of typing into the page. Stays in this page; sends nothing.
;(() => {
  if (window.__awakHook) return
  window.__awakHook = true
  const note = (url, headers) => {
    try {
      const u = String(url)
      const m = u.match(/^(https:\/\/[^/]+\/api\/chatsvc\/[a-z0-9-]+|https:\/\/[a-z0-9-]+\.ng\.msg\.teams\.microsoft\.com)\/v1\//i)
      if (!m) return
      let auth = ''
      if (headers instanceof Headers) auth = headers.get('authentication') || ''
      else if (headers) auth = headers.authentication || headers.Authentication || ''
      window.__awakChat = { base: m[1], auth: auth || (window.__awakChat && window.__awakChat.auth) || '' }
    } catch {}
  }
  const f = window.fetch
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
    if (String(k).toLowerCase() === 'authentication') note(this.__awakUrl, { authentication: v })
    return set.apply(this, arguments)
  }
})()
