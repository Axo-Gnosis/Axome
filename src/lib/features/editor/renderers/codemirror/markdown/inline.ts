// Inline Markdown rendered into DOM nodes for widgets (table cells). Text only, never innerHTML.
import { markdownLanguage } from '@codemirror/lang-markdown'
import type { SyntaxNode } from '@lezer/common'

const ELEMENTS: Record<string, string> = { StrongEmphasis: 'strong', Emphasis: 'em', Strikethrough: 's' }
const MARKS = new Set(['EmphasisMark', 'StrikethroughMark', 'CodeMark', 'LinkMark'])
const CONTAINERS = new Set(['Document', 'Paragraph'])

/** Appends `text` rendered as inline Markdown: bold, italic, strikethrough, code and links; the rest stays literal. */
export function renderInline(text: string, parent: HTMLElement): void {
  const tree = markdownLanguage.parser.parse(text)
  const append = (target: HTMLElement, from: number, to: number) => {
    if (from < to) target.appendChild(document.createTextNode(text.slice(from, to)))
  }

  const renderRange = (node: SyntaxNode, target: HTMLElement, from: number, to: number) => {
    let at = from
    for (let child = node.firstChild; child; child = child.nextSibling) {
      if (child.to <= from || child.from >= to) continue
      append(target, at, child.from)
      renderNode(child, target)
      at = child.to
    }
    append(target, at, to)
  }

  const renderNode = (node: SyntaxNode, target: HTMLElement) => {
    if (MARKS.has(node.name)) return
    if (CONTAINERS.has(node.name)) return renderRange(node, target, node.from, node.to)
    const tag = ELEMENTS[node.name]
    if (tag) return renderRange(node, target.appendChild(document.createElement(tag)), node.from, node.to)
    if (node.name === 'InlineCode') {
      const code = target.appendChild(document.createElement('code'))
      code.className = 'cm-md-code'
      return renderRange(node, code, node.from, node.to)
    }
    if (node.name === 'Link') {
      const marks = node.getChildren('LinkMark')
      const url = node.getChild('URL')
      if (marks.length >= 2 && text[marks[0].from] === '[') {
        const span = target.appendChild(document.createElement('span'))
        span.className = 'cm-md-link'
        if (url) span.dataset.href = text.slice(url.from, url.to)
        return renderRange(node, span, marks[0].to, marks[1].from)
      }
    }
    append(target, node.from, node.to)
  }

  renderNode(tree.topNode, parent)
}
