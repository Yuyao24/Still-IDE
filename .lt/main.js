import { EditorState } from '@codemirror/state'
import { EditorView } from '@codemirror/view'
import { ensureSyntaxTree, syntaxTree } from '@codemirror/language'
import { linter, diagnosticCount, forEachDiagnostic } from '@codemirror/lint'
import { javascript } from '@codemirror/lang-javascript'
import { python } from '@codemirror/lang-python'
function syntaxErrors(state) {
  const tree = ensureSyntaxTree(state, state.doc.length, 300) ?? syntaxTree(state)
  const found = []
  tree.iterate({ enter: node => { if (!node.type.isError) return; found.push({ from: node.from, to: Math.min(state.doc.length, Math.max(node.to, node.from + 1)), severity: 'error', message: 'Syntax error' }) } })
  return found
}
window.make = (lang) => {
  document.body.innerHTML = '<div id=h style="height:400px;overflow:auto"></div>'
  const unit = lang === 'py' ? 'def a(x):\n    return foo(x, [1, 2], {"a": (1, 2)})\n\nclass C:\n    def m(self):\n        return [a(i) for i in range(3)]\n' : 'function a(x) {\n  if (x) {\n    foo(x, [1,2])\n  }\n  return {a: 1}\n}\n'
  window.v = new EditorView({ parent: document.getElementById('h'), state: EditorState.create({ doc: unit.repeat(400), extensions: [lang === 'py' ? python() : javascript(), linter(v => syntaxErrors(v.state), { delay: 100 })] }) })
}
window.count = () => diagnosticCount(v.state)
