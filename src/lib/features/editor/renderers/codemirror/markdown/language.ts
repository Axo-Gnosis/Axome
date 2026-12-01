// The Markdown language Writing parses with: GFM, with YAML frontmatter.
import { markdown, markdownLanguage } from '@codemirror/lang-markdown'
import { yamlFrontmatter } from '@codemirror/lang-yaml'

export const markdownSupport = yamlFrontmatter({ content: markdown({ base: markdownLanguage }) })
