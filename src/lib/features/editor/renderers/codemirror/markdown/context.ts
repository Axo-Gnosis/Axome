import { Facet } from '@codemirror/state'

/** Where a Markdown document lives; links, images and frontmatter hints resolve against it. */
export interface MarkdownContext {
  /** Project that owns the tab; the owner for opened links. */
  folderPath: string
  /** Project-relative path, null outside the project. */
  projectFile: string | null
  diskPath: string | null
  /** Asset root and the document's path under it, as FileEditor computes them. */
  markdownFolder: string
  markdownFile: string | null
  readonly: boolean
}

export const markdownContext = Facet.define<MarkdownContext, MarkdownContext>({ combine: (values) => values[0] })
