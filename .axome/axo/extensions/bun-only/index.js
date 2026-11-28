// Blocks bash commands that run Node or a non-Bun package manager; Axome uses Bun only.

// The runner at the start of any command in a list, pipeline, subshell, or substitution.
const NOT_BUN = /(?:^|[;&|(`\n]|\$\()\s*(npm|npx|pnpm|pnpx|yarn|node)(?=\s|$)/m

/** @type {import("@axo/extension-sdk").Extension} */
export default () => ({
  toolPolicy: {
    async before(_scope, { toolCall }) {
      if (toolCall.name !== 'bash') return null
      const runner = NOT_BUN.exec(String(toolCall.arguments.command ?? ''))?.[1]
      return runner ? { block: true, reason: `Blocked \`${runner}\`: this repo uses bun (\`bun\`, \`bunx\`).` } : null
    }
  }
})
