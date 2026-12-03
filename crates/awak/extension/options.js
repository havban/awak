const $ = (id) => document.getElementById(id)
async function show() {
  const s = await chrome.storage.local.get(['token', 'port', 'status', 'at'])
  $('token').value = s.token || ''
  $('port').value = s.port || 3209
  $('status').textContent = (s.status || 'Not connected yet.') + (s.at ? ` (${new Date(s.at).toLocaleTimeString()})` : '')
}
$('save').onclick = async () => {
  await chrome.storage.local.set({ token: $('token').value.trim(), port: Number($('port').value) || 3209 })
  $('status').textContent = 'Saved. Connecting…'
}
chrome.storage.onChanged.addListener(show)
show()
