#!/usr/bin/env fish

# Lower layers may not depend on Workbench: the api, state and utils directories, the
# non-component modules of the inbox and machine features, and the stores, registries,
# managers and row builders elsewhere. Components (*.svelte) may import Workbench actions.
rg --line-number --multiline \
    -g 'src/lib/api/**' \
    -g 'src/lib/state/**' \
    -g 'src/lib/utils/**' \
    -g 'src/lib/features/{active-work,inbox,machines}/**/*.ts' \
    -g '**/state.svelte.ts' \
    -g '**/features/settings/state/*.svelte.ts' \
    -g '**/features/memory/captures.svelte.ts' \
    -g '**/features/chat/registry.ts' \
    -g '**/features/chat/elements/tool/{readOutput,searchOutput}.ts' \
    -g '**/features/terminal/*.ts' \
    -g '**/features/folders/lifecycle.ts' \
    -g '**/features/editor/lsp/registry.ts' \
    -g '**/features/editor/renderers/monaco/text/modelCache.ts' \
    -g '**/features/git/{branches,worktrees}.svelte.ts' \
    -g '!**/features/workbench/**' \
    "\b(?:(?:from|import)\s*|(?:import|require)\s*\(\s*)['\"](?:[^'\"\n]*/)?workbench(?:/[^'\"\n]*)?['\"]" src

switch $status
    case 0
        echo 'Unexpected Workbench dependency in a lower-layer module.' >&2
        exit 1
    case 1
        echo 'Workbench layering check passed.'
    case '*'
        exit 2
end

# Shared components may not depend on features.
rg --line-number --multiline \
    "\b(?:(?:from|import)\s*|(?:import|require)\s*\(\s*)['\"]\$lib/features/" src/lib/components

switch $status
    case 0
        echo 'Unexpected feature dependency in src/lib/components.' >&2
        exit 1
    case 1
        echo 'Components layering check passed.'
    case '*'
        exit 2
end
