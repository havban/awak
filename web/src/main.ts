import { mount } from 'svelte'
import './app.css'
import App from './App.svelte'

// iPadOS does not shrink the page for the on-screen keyboard; size the app
// to the visible area so the message box stays above the keyboard.
const vv = window.visualViewport
if (vv) {
  const fit = () => {
    document.documentElement.style.setProperty('--vh', `${vv.height}px`)
    if (vv.offsetTop > 0 && document.activeElement?.matches('textarea, input')) window.scrollTo(0, 0)
  }
  vv.addEventListener('resize', fit)
  vv.addEventListener('scroll', fit)
  fit()
}

const app = mount(App, { target: document.getElementById('app')! })

if ('serviceWorker' in navigator && window.isSecureContext) {
  navigator.serviceWorker.register('/sw.js').catch(() => {})
}

export default app
