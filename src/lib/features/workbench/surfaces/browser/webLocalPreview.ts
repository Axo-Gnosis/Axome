import KIT_CSS from '$lib/assets/browser-kit/kit.css?raw'
import KIT_RUNTIME_JS from '$lib/assets/browser-kit/kit-runtime.js?raw'
import type { BrowserThemeSlot } from '$lib/types/backend'
import { escapeInlineJson, injectHeadPreamble } from '$lib/utils/htmlDoc'

const META_AXOME_THEME_RE = /<meta\b[^>]*\bname\s*=\s*["']?axome-theme["']?[^>]*>/i
const META_AXOME_KIT_RE = /<meta\b[^>]*\bname\s*=\s*["']?axome-kit["']?[^>]*>/i

function buildPreamble(theme: BrowserThemeSlot, withKit: boolean): string {
  const vars = Object.entries(theme.cssVars)
    .filter(([k]) => k.startsWith('--color-') || k.startsWith('--shadow-'))
    .map(([k, v]) => `${k}:${v};`)
    .join('')
  const styleBlock = `<style id="axome-web-theme">:root{${vars}color-scheme:${theme.polarity};}${withKit ? `\n${KIT_CSS}` : ''}</style>`
  const scriptBlock = `<script>(function(){
${KIT_RUNTIME_JS}
axomeApplySlot(${escapeInlineJson(theme)});
window.addEventListener('message',function(e){if(e.data&&e.data.type==='axome:theme')axomeApplySlot(e.data.theme);});
${withKit ? 'axomeWireTabs();' : ''}
})();</script>`
  return `${styleBlock}\n${scriptBlock}`
}

/**
 * Prepares an HTML file for inline `<iframe srcdoc>` rendering in the Web client (or remote-host
 * `.html` preview on desktop). Plain HTML files without `<meta name="axome-theme">` or
 * `<meta name="axome-kit">` are returned completely untouched.
 */
export function buildWebLocalHtmlDoc(html: string, theme: BrowserThemeSlot): string {
  const hasKit = META_AXOME_KIT_RE.test(html)
  const hasTheme = hasKit || META_AXOME_THEME_RE.test(html)
  if (!hasTheme) return html

  const preamble = buildPreamble(theme, hasKit)
  return injectHeadPreamble(
    html,
    `\n${preamble}\n`,
    (body, injected) =>
      `<!doctype html>\n<html data-theme="${theme.polarity}">\n<head>\n<meta charset="utf-8" />${injected}</head>\n<body>\n${body}\n</body>\n</html>`
  )
}
