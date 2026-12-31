// @ts-nocheck
function axomeApplySlot(t) {
  if (!t || typeof t !== 'object') return
  var r = document.documentElement
  if (!r) return
  if (t.cssVars && typeof t.cssVars === 'object') {
    for (var k in t.cssVars) {
      if (k.indexOf('--color-') === 0 || k.indexOf('--shadow-') === 0) {
        r.style.setProperty(k, String(t.cssVars[k]))
      }
    }
  }
  var p = t.polarity === 'light' ? 'light' : 'dark'
  r.dataset.theme = p
  r.style.colorScheme = p
  var detail = { polarity: p, colors: t.colors || {} }
  window.axome = detail
  window.dispatchEvent(new CustomEvent('axome:change', { detail: detail }))
}
function axomeActivateTabs(group, id) {
  if (!group || id == null) return
  var tabs = group.querySelectorAll('[data-tab]')
  for (var i = 0; i < tabs.length; i++) {
    if (tabs[i].closest('[data-tabs]') !== group) continue
    var on = tabs[i].getAttribute('data-tab') === id
    tabs[i].setAttribute('data-active', on ? 'true' : 'false')
    tabs[i].setAttribute('aria-selected', on ? 'true' : 'false')
  }
  var panels = group.querySelectorAll('[data-panel]')
  for (var j = 0; j < panels.length; j++) {
    if (panels[j].closest('[data-tabs]') !== group) continue
    panels[j].hidden = panels[j].getAttribute('data-panel') !== id
  }
}
function axomeInitTabs() {
  var groups = document.querySelectorAll('[data-tabs]')
  for (var i = 0; i < groups.length; i++) {
    var g = groups[i]
    var tabs = g.querySelectorAll('[data-tab]')
    var chosen = null
    for (var j = 0; j < tabs.length; j++) {
      if (tabs[j].closest('[data-tabs]') !== g) continue
      if (!chosen) chosen = tabs[j]
      if (tabs[j].getAttribute('data-active') === 'true') {
        chosen = tabs[j]
        break
      }
    }
    if (chosen) axomeActivateTabs(g, chosen.getAttribute('data-tab'))
  }
}
var axomeTabsWired = false
function axomeWireTabs() {
  if (axomeTabsWired) return
  axomeTabsWired = true
  document.addEventListener('click', function (e) {
    var target = e.target && typeof e.target.closest === 'function' ? e.target.closest('[data-tab]') : null
    if (!target) return
    var group = target.closest('[data-tabs]')
    if (group) axomeActivateTabs(group, target.getAttribute('data-tab'))
  })
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', axomeInitTabs, { once: true })
  } else {
    axomeInitTabs()
  }
}
