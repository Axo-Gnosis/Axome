#!/usr/bin/env fish

# Stores, registries, managers and row builders may not depend on Workbench.
rg --line-number --multiline \
    -g '**/state.svelte.ts' \
    -g '**/features/settings/state/*.svelte.ts' \
    -g '**/features/sessions/items.ts' \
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
