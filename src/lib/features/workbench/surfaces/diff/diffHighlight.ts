import { createCSSVariablesTheme, registerCustomLanguage, registerCustomTheme } from '@pierre/diffs'
import {
  getOrCreateWorkerPoolSingleton,
  terminateWorkerPoolSingleton,
  type WorkerPoolManager
} from '@pierre/diffs/worker'
import DiffsWorker from '@pierre/diffs/worker/worker.js?worker'
import { bundledLanguages, bundledLanguagesAlias, type LanguageRegistration } from 'shiki'
import { backend } from '$lib/api/backend'
import { AXOME_THEME_NAME } from '$lib/utils/syntaxHighlight'
import { integrationHostKey, loadIntegrationCatalog } from '$lib/features/integrations/catalog.svelte'

// Bind diffs to Axome's `--shiki-*` CSS variables so live theme changes repaint immediately without restarting workers.
// Clear `type` so `@pierre/diffs` does not shadow `CodeView`'s `themeType` with `'dark'` on `:host`.
const DIFF_CSS_VARS_THEME = {
  ...createCSSVariablesTheme({
    name: AXOME_THEME_NAME,
    variablePrefix: '--shiki-',
    fontStyle: true
  }),
  type: undefined as never
}
registerCustomTheme(AXOME_THEME_NAME, async () => DIFF_CSS_VARS_THEME, 'diffs')

const hostGrammars = new Map<string, Promise<void>>()
const registered = new Set<string>()

async function registerHostGrammars(folderPath: string | null): Promise<void> {
  const [grammars, catalog] = await Promise.all([
    backend.integrations.getGrammars(folderPath),
    loadIntegrationCatalog(folderPath)
  ])
  for (const grammar of grammars) {
    // Shiki bundles every grammar Axome ships (nix, fish, go, css, postcss, javascript, typescript,
    // svelte); only third-party integration languages need registering.
    if (grammar.language in bundledLanguages || grammar.language in bundledLanguagesAlias) continue
    if (registered.has(grammar.language)) continue
    registered.add(grammar.language)
    const contribution = catalog.runtime.languages.find((language) => language.id === grammar.language)
    const registration = {
      ...grammar.grammar,
      name: grammar.language,
      embeddedLangs: grammar.embedded_languages
    } as LanguageRegistration
    registerCustomLanguage(grammar.language, async () => ({ default: [registration] }), [
      ...(contribution?.extensions ?? []).map((extension) => extension.replace(/^\./, '')),
      ...(contribution?.filenames ?? [])
    ])
  }
}

// Keep the workers warm across quick tab switches, but don't retain their grammars forever.
const IDLE_MS = 60_000
let viewers = 0
let idleTimer: ReturnType<typeof setTimeout> | undefined

export async function acquireDiffHighlighter(
  signal: AbortSignal,
  folderPath?: string | null
): Promise<WorkerPoolManager | null> {
  const key = integrationHostKey(folderPath)
  let load = hostGrammars.get(key)
  if (!load) {
    load = registerHostGrammars(folderPath ?? null).catch((error) => {
      hostGrammars.delete(key)
      console.warn('Diff grammar registration failed', error)
    })
    hostGrammars.set(key, load)
  }
  await load
  if (signal.aborted) return null
  const pool = getOrCreateWorkerPoolSingleton({
    poolOptions: { workerFactory: () => new DiffsWorker() },
    highlighterOptions: { theme: AXOME_THEME_NAME }
  })
  clearTimeout(idleTimer)
  viewers++
  signal.addEventListener(
    'abort',
    () => {
      viewers--
      if (!viewers) idleTimer = setTimeout(terminateWorkerPoolSingleton, IDLE_MS)
    },
    { once: true }
  )
  return pool
}
