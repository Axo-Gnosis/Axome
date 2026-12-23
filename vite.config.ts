import { createHash } from 'node:crypto'
import { statfsSync } from 'node:fs'
import { homedir } from 'node:os'
import { join, resolve, sep } from 'node:path'
import { sveltekit } from '@sveltejs/kit/vite'
import tailwindcss from '@tailwindcss/vite'
import { defineConfig } from 'vite'

// Tauri expects a fixed port during dev
const host = process.env.TAURI_DEV_HOST
const target = process.env.AXOME_TARGET === 'web' ? 'web' : 'desktop'
const web = target === 'web'
const rootDir = process.cwd()
const uiWatchRoots = [resolve(rootDir, 'src')]
// 400 static file-icon SVGs never change during UI work; polling them over NFS wastes stat RPCs.
const ignoredUiPaths = [resolve(rootDir, 'src/lib/assets/bearded')]

function isUiWatchPath(path: string): boolean {
  const absPath = resolve(path)
  if (absPath === rootDir) return true
  if (ignoredUiPaths.some((dir) => absPath === dir || absPath.startsWith(`${dir}${sep}`))) return false
  return uiWatchRoots.some((watchRoot) => {
    const isWatchRoot = absPath === watchRoot
    const isInsideWatchRoot = absPath.startsWith(`${watchRoot}${sep}`)
    const isAncestorOfWatchRoot = watchRoot.startsWith(`${absPath}${sep}`)
    return isWatchRoot || isInsideWatchRoot || isAncestorOfWatchRoot
  })
}
function isNetworkFs(dir = rootDir): boolean {
  try {
    const type = statfsSync(dir).type >>> 0
    // 0x6969: NFS, 0x517b: SMB, 0xfe534d42/0xff534d42: SMB2/CIFS, 0x65735546: FUSE, 0x01021997: 9P
    return [0x6969, 0x517b, 0xfe534d42 >>> 0, 0xff534d42 >>> 0, 0x65735546, 0x01021997].includes(type)
  } catch {
    return false
  }
}

const networkFs = isNetworkFs()
const envPolling = process.env.CHOKIDAR_USEPOLLING ?? process.env.VITE_USE_POLLING
const usePolling = envPolling !== undefined ? envPolling === 'true' || envPolling === '1' : networkFs
const pollInterval = Number(process.env.CHOKIDAR_INTERVAL || (networkFs ? 300 : 150))

// Keep Vite's pre-bundled dep cache on local disk when the repo sits on NFS, and
// separate desktop and web dev servers so they can run side by side.
function resolveCacheDir(): string | undefined {
  if (networkFs) {
    const cacheBase = process.env.XDG_CACHE_HOME || join(homedir(), '.cache')
    const repoHash = createHash('sha1').update(rootDir).digest('hex').slice(0, 10)
    return join(cacheBase, 'axome', 'vite', `${repoHash}-${target}`)
  }
  return web ? 'node_modules/.vite-web' : undefined
}

export default defineConfig({
  plugins: [tailwindcss(), sveltekit()],

  // Keep lazy highlighters and grammars split instead of inlining every language into each diff worker.
  worker: { format: 'es' },

  // Prevent vite from obscuring Rust errors
  clearScreen: false,

  cacheDir: resolveCacheDir(),

  // Pre-bundle heavy and eagerly imported JS packages so dev loads a few local chunks
  // instead of hundreds of individual node_modules files over NFS.
  optimizeDeps: {
    // Discovery stays off so dynamic icon/grammar modules aren't crawled into thousands of chunks.
    noDiscovery: true,
    include: [
      // Root index re-exports ~6k per-icon modules; pre-bundle it so dev loads one module, not thousands.
      '@hugeicons/core-free-icons',
      // Markdown pipeline ships hundreds of small ESM/CJS modules loaded on initial boot.
      'unified',
      'remark-parse',
      'remark-gfm',
      'remark-github-blockquote-alert',
      'remark-rehype',
      'rehype-raw',
      'rehype-sanitize',
      'rehype-slug',
      'rehype-stringify',
      'github-slugger',
      'unist-util-visit',
      // Styling & diff utilities loaded eagerly on initial boot.
      'clsx',
      'diff',
      'tailwind-merge',
      'tailwind-variants',
      ...(web
        ? []
        : [
            // Tauri runtime packages loaded on desktop boot.
            '@tauri-apps/api/app',
            '@tauri-apps/api/core',
            '@tauri-apps/api/event',
            '@tauri-apps/api/webview',
            '@tauri-apps/api/window',
            '@tauri-apps/plugin-clipboard-manager',
            '@tauri-apps/plugin-dialog',
            '@tauri-apps/plugin-opener'
          ]),
      // The diff renderer ships CommonJS dependencies and hundreds of small modules.
      '@pierre/diffs',
      '@pierre/diffs/worker',
      '@pierre/diffs/worker/worker.js',
      'monaco-editor/esm/vs/editor/editor.worker',
      'monaco-editor/esm/vs/language/typescript/ts.worker',
      'monaco-editor/esm/vs/language/json/json.worker',
      'monaco-editor/esm/vs/language/css/css.worker',
      'monaco-editor/esm/vs/language/html/html.worker'
    ]
  },

  server: {
    port: web ? 1430 : 1420,
    strictPort: true,
    host: host || '127.0.0.1',
    // Pre-transform the active target's CSS and entry routes while Tauri/Cargo starts up
    // so the webview opens directly into a warm module graph.
    warmup: {
      clientFiles: ['./src/app.css', `./src/routes-${target}/+layout.svelte`, `./src/routes-${target}/+page.svelte`]
    },
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: 1421
        }
      : undefined,
    watch: {
      usePolling,
      interval: pollInterval,
      // Dev webview should reload only for files that can change UI content.
      ignored: (path) => !isUiWatchPath(path)
    }
  }
})
