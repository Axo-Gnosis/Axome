import { readFileSync } from 'node:fs'
import { compileModule } from 'svelte/compiler'
import ts from 'typescript'

/**
 * Loads a `.svelte.ts` rune module in a test. Runes need the Svelte compiler, and server output
 * lets the logic run without a DOM. `meta` is the test's `import.meta`, so `file` and the module's
 * own imports resolve from the test's location.
 */
export async function loadRuneModule<T>(meta: ImportMeta, file: string): Promise<T> {
  const source = readFileSync(new URL(file, meta.url), 'utf8')
  const javascript = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext }
  }).outputText
  const compiled = compileModule(javascript, { filename: file.replace(/\.ts$/, '.js'), generate: 'server' }).js.code
  const code = compiled.replace(
    /from (['"])([^'"]+)\1/g,
    (_match, _quote, specifier: string) => `from ${JSON.stringify(meta.resolve(specifier))}`
  )
  return (await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`)) as T
}
