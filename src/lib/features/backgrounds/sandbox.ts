import type { DerivedTheme } from '$lib/features/theme/derive'
import type { ThemePolarity } from '$lib/features/theme/presets'

export const DEFAULT_BACKGROUND = 'tidal-stipple'
export const NONE_BACKGROUND = 'none'
export const RANDOM_BACKGROUND = 'random'
export const DEFAULT_BACKGROUND_OPACITY = 100
export const MIN_BACKGROUND_OPACITY = 10
export const MAX_BACKGROUND_OPACITY = 100

export const SANDBOX_CSP = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data:;"

export type BackgroundPhase = 'empty' | 'idle' | 'working' | 'waiting' | 'error'

export interface BackgroundLayout {
  width: number
  height: number
  chatLeft: number
  chatRight: number
  chatWidth: number
  gutterLeft: number
  gutterRight: number
  headerHeight: number
  composerHeight: number
}

export type BackgroundLayoutInput = Omit<BackgroundLayout, 'chatRight' | 'gutterLeft' | 'gutterRight'>

export const EMPTY_BACKGROUND_LAYOUT_INPUT: BackgroundLayoutInput = {
  width: 0,
  height: 0,
  chatLeft: 0,
  chatWidth: 0,
  headerHeight: 0,
  composerHeight: 0
}

export interface ChatBackgroundState {
  background: string
  active: boolean
  working: boolean
  phase: BackgroundPhase
  turnCount: number
  scrolled: boolean
  mode: string | null
  layout: BackgroundLayoutInput
}

export interface BackgroundChatState {
  active: boolean
  working: boolean
  phase: BackgroundPhase
  turnCount: number
  scrolled: boolean
  mode: string | null
  layout: BackgroundLayout
}

export interface BackgroundColors {
  ground: string
  surface: string
  raised: string
  edge: string
  edgeStrong: string
  fg: string
  muted: string
  subtle: string
  bright: string
  accent: string
  accentDim: string
  accentBright: string
  warm: string
  danger: string
  success: string
  warning: string
  info: string
  teal: string
  purple: string
  pink: string
}

export interface BackgroundBridgeState extends BackgroundChatState {
  polarity: ThemePolarity
  reducedMotion: boolean
  cssVars: Record<string, string>
  colors: BackgroundColors
}

const EXPOSED_CSS_VARS = [
  '--color-ground',
  '--color-surface',
  '--color-raised',
  '--color-edge',
  '--color-edge-strong',
  '--color-fg',
  '--color-muted',
  '--color-subtle',
  '--color-bright',
  '--color-accent',
  '--color-accent-dim',
  '--color-accent-bright',
  '--color-accent-bg',
  '--color-warm',
  '--color-danger',
  '--color-success',
  '--color-warning',
  '--color-info',
  '--color-teal',
  '--color-purple',
  '--color-pink'
] as const

export function clampBackgroundOpacity(value: number | null | undefined): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return DEFAULT_BACKGROUND_OPACITY
  return Math.max(MIN_BACKGROUND_OPACITY, Math.min(MAX_BACKGROUND_OPACITY, Math.round(value)))
}

export type BackgroundStateInput = Omit<BackgroundChatState, 'layout'> & {
  layout: BackgroundLayoutInput
  reducedMotion: boolean
}

export function toBridgeState(theme: DerivedTheme, state: BackgroundStateInput): BackgroundBridgeState {
  const cssVars: Record<string, string> = {}
  for (const key of EXPOSED_CSS_VARS) {
    const value = theme.cssVars[key]
    if (value) cssVars[key] = value
  }
  const width = Math.max(0, Math.round(state.layout.width))
  const height = Math.max(0, Math.round(state.layout.height))
  const chatLeft = Math.max(0, Math.round(state.layout.chatLeft))
  const chatWidth = Math.max(0, Math.round(state.layout.chatWidth))
  const chatRight = Math.min(width, chatLeft + chatWidth)
  const layout: BackgroundLayout = {
    width,
    height,
    chatLeft,
    chatRight,
    chatWidth,
    gutterLeft: chatLeft,
    gutterRight: Math.max(0, width - chatRight),
    headerHeight: Math.max(0, Math.round(state.layout.headerHeight)),
    composerHeight: Math.max(0, Math.round(state.layout.composerHeight))
  }
  const turnCount = Math.max(0, Math.round(state.turnCount))
  cssVars['--chat-left'] = `${layout.chatLeft}px`
  cssVars['--chat-right'] = `${layout.chatRight}px`
  cssVars['--chat-width'] = `${layout.chatWidth}px`
  cssVars['--chat-gutter-left'] = `${layout.gutterLeft}px`
  cssVars['--chat-gutter-right'] = `${layout.gutterRight}px`
  cssVars['--chat-header-height'] = `${layout.headerHeight}px`
  cssVars['--chat-composer-height'] = `${layout.composerHeight}px`
  cssVars['--chat-turns'] = String(turnCount)

  const p = theme.palette
  return {
    polarity: theme.polarity,
    active: state.active,
    working: state.working,
    phase: state.phase,
    turnCount,
    scrolled: state.scrolled,
    mode: state.mode,
    reducedMotion: state.reducedMotion,
    layout,
    cssVars,
    colors: {
      ground: p.ground,
      surface: p.surface,
      raised: p.raised,
      edge: p.edge,
      edgeStrong: p.edgeStrong,
      fg: p.fg,
      muted: p.muted,
      subtle: p.subtle,
      bright: p.bright,
      accent: p.accent,
      accentDim: p.accentDim,
      accentBright: p.accentBright,
      warm: p.warm,
      danger: p.danger,
      success: p.success,
      warning: p.warning,
      info: p.info,
      teal: p.teal,
      purple: p.purple,
      pink: p.pink
    }
  }
}

function escapeInlineJson(value: unknown): string {
  return JSON.stringify(value)
    .replaceAll('<', '\\u003c')
    .replaceAll('\u2028', '\\u2028')
    .replaceAll('\u2029', '\\u2029')
}

function buildPreamble(initialState: BackgroundBridgeState): string {
  const initialJson = escapeInlineJson(initialState)
  const scheme = initialState.polarity === 'light' ? 'light' : 'dark'
  const ground = initialState.colors.ground
  const bridge = `(function(){
var sentErr=false,sentReady=false,ptrListeners=[],ptrSub=false;
function setPtrSub(on){
if(ptrSub===on)return;
ptrSub=on;
try{window.parent.postMessage({type:'axome:pointer-subscribe',enabled:on},'*');}catch(_){}
}
function onPointer(fn){
if(typeof fn!=='function')return function(){};
ptrListeners.push(fn);
setPtrSub(true);
var active=true;
return function(){
if(!active)return;
active=false;
var i=ptrListeners.indexOf(fn);
if(i!==-1)ptrListeners.splice(i,1);
if(!ptrListeners.length)setPtrSub(false);
};
}
function apply(s){
if(!s||typeof s!=='object')return;
var r=document.documentElement;
if(s.cssVars&&typeof s.cssVars==='object'){
for(var k in s.cssVars){if(k.indexOf('--color-')===0||k.indexOf('--chat-')===0)r.style.setProperty(k,String(s.cssVars[k]));}
}
var p=s.polarity==='light'?'light':'dark';
r.dataset.theme=p;
r.style.colorScheme=p;
r.dataset.phase=typeof s.phase==='string'?s.phase:'empty';
r.dataset.active=s.active?'true':'false';
r.dataset.working=s.working?'true':'false';
r.dataset.scrolled=s.scrolled?'true':'false';
r.dataset.reducedMotion=s.reducedMotion?'true':'false';
if(typeof s.mode==='string'&&s.mode){r.dataset.mode=s.mode;}else{delete r.dataset.mode;}
var detail={polarity:s.polarity,active:!!s.active,working:!!s.working,phase:r.dataset.phase,turnCount:Number(s.turnCount)||0,scrolled:!!s.scrolled,mode:typeof s.mode==='string'&&s.mode?s.mode:null,reducedMotion:!!s.reducedMotion,layout:s.layout||{},colors:s.colors||{},onPointer:onPointer};
window.axome=detail;
window.dispatchEvent(new CustomEvent('axome:change',{detail:detail}));
}
function fail(msg){
if(sentErr)return;
sentErr=true;
try{window.parent.postMessage({type:'axome:error',message:String(msg||'Script error').slice(0,240)},'*');}catch(_){}
}
function ready(){
if(sentReady||sentErr)return;
sentReady=true;
try{window.parent.postMessage({type:'axome:ready'},'*');}catch(_){}
}
window.addEventListener('error',function(e){fail(e&&e.message?e.message:'Script error');});
window.addEventListener('unhandledrejection',function(e){var r=e&&e.reason;fail(r&&r.message?r.message:r||'Unhandled rejection');});
window.addEventListener('message',function(e){
if(e.source!==window.parent||!e.data||typeof e.data!=='object')return;
if(e.data.type==='axome:state')apply(e.data);
else if(e.data.type==='axome:pointer'&&ptrListeners.length){
var p={type:e.data.event,x:e.data.x,y:e.data.y,inside:!!e.data.inside,buttons:e.data.buttons,pointerId:e.data.pointerId,pointerType:e.data.pointerType};
var snapshot=ptrListeners.slice();
for(var i=0;i<snapshot.length;i++){try{snapshot[i](p);}catch(err){fail(err&&err.message?err.message:err);}}
}
});
apply(${initialJson});
window.addEventListener('load',function(){
if(typeof requestAnimationFrame==='function'&&!document.hidden){requestAnimationFrame(function(){requestAnimationFrame(ready);});setTimeout(ready,500);}
else{setTimeout(ready,0);}
});
})();`
  return [
    '<meta charset="utf-8">',
    `<meta http-equiv="Content-Security-Policy" content="${SANDBOX_CSP}">`,
    `<style data-axome-base>html{color-scheme:${scheme};}html,body{margin:0;width:100%;height:100%;overflow:hidden;background:${ground};background:var(--color-ground,${ground});}</style>`,
    `<script data-axome-bridge>${bridge}</script>`
  ].join('')
}

function isAsciiWhitespace(code: number): boolean {
  return code === 0x20 || code === 0x09 || code === 0x0a || code === 0x0d || code === 0x0c
}

function isAsciiTagBoundary(code: number | undefined): boolean {
  return code === undefined || code === 0x3e || code === 0x2f || isAsciiWhitespace(code)
}

function skipProlog(html: string, start: number, allowDoctype: boolean): number {
  let i = start
  while (i < html.length) {
    while (i < html.length && isAsciiWhitespace(html.charCodeAt(i))) i++
    if (html.startsWith('<!--', i)) {
      const end = html.indexOf('-->', i + 4)
      if (end === -1) return html.length
      i = end + 3
      continue
    }
    if (allowDoctype && html.slice(i, i + 9).toLowerCase() === '<!doctype') {
      const end = html.indexOf('>', i + 9)
      if (end === -1) return html.length
      i = end + 1
      allowDoctype = false
      continue
    }
    break
  }
  return i
}

/** Matches an opening `<tagName ...>` at `start`, respecting quoted `>` inside attributes. */
function matchOpeningTagEnd(html: string, start: number, tagName: string): number {
  const prefix = `<${tagName}`
  if (html.slice(start, start + prefix.length).toLowerCase() !== prefix) return -1
  if (!isAsciiTagBoundary(html.charCodeAt(start + prefix.length))) return -1
  let quote: string | null = null
  for (let i = start + prefix.length; i < html.length; i++) {
    const ch = html[i]
    if (quote) {
      if (ch === quote) quote = null
    } else if (ch === '"' || ch === "'") {
      quote = ch
    } else if (ch === '>') {
      return i + 1
    }
  }
  return -1
}

/**
 * Wraps user-authored HTML with Axome's strict CSP, base reset, and live theme/state bridge.
 * Walks only the HTML5 leading prolog (BOM, whitespace, doctype, comments) so no `<style>`,
 * `<link>`, or `<script>` can ever execute before the injected CSP meta tag.
 */
export function wrapBackgroundHtml(userHtml: string, initialState: BackgroundBridgeState): string {
  const preamble = buildPreamble(initialState)
  const start = userHtml.startsWith('\uFEFF') ? 1 : 0
  const afterProlog = skipProlog(userHtml, start, true)
  const htmlEnd = matchOpeningTagEnd(userHtml, afterProlog, 'html')
  if (htmlEnd !== -1) {
    const afterHtml = skipProlog(userHtml, htmlEnd, false)
    const headEnd = matchOpeningTagEnd(userHtml, afterHtml, 'head')
    if (headEnd !== -1) {
      return `${userHtml.slice(0, headEnd)}${preamble}${userHtml.slice(headEnd)}`
    }
    return `${userHtml.slice(0, htmlEnd)}<head>${preamble}</head>${userHtml.slice(htmlEnd)}`
  }
  const headEnd = matchOpeningTagEnd(userHtml, afterProlog, 'head')
  if (headEnd !== -1) {
    return `${userHtml.slice(0, headEnd)}${preamble}${userHtml.slice(headEnd)}`
  }
  return `<!doctype html><html><head>${preamble}</head><body>${userHtml}</body></html>`
}

/** Deterministic 32-bit FNV-1a hash used to assign one stable Random background per chat. */
function fnv1a(input: string): number {
  let hash = 0x811c9dc5
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i)
    hash = Math.imul(hash, 0x01000193)
  }
  return hash >>> 0
}

/**
 * Selects a deterministic background ID for a chat when Random mode is active.
 * Always includes built-in `tidal-stipple` alongside valid custom background IDs.
 */
export function pickRandomBackground(seedKey: string, availableCustomIds: readonly string[]): string {
  const pool = [DEFAULT_BACKGROUND, ...availableCustomIds]
  if (pool.length <= 1) return DEFAULT_BACKGROUND
  return pool[fnv1a(seedKey) % pool.length]
}
