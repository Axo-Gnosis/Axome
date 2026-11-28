// Shared indent helper for sidebar tree rows (file tree, git branches).
// Rows render at `padding-left: TREE_INDENT_BASE_PX + depth * TREE_INDENT_STEP_PX`.

const TREE_INDENT_BASE_PX = 10
export const TREE_INDENT_STEP_PX = 12

export function treeIndent(depth: number): string {
  return `${treeIndentValue(depth)}px`
}

export function treeIndentValue(depth: number): number {
  return TREE_INDENT_BASE_PX + depth * TREE_INDENT_STEP_PX
}
