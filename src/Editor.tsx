import { type Extension, type TransactionSpec, Annotation, Compartment, EditorSelection, EditorState, Prec, RangeSet, RangeSetBuilder, StateEffect, StateField, Text, Transaction } from '@codemirror/state'
import { cursorDocEnd, defaultKeymap, history, historyKeymap, indentWithTab, isolateHistory, redo, selectAll, toggleComment, undo } from '@codemirror/commands'
import {
  Decoration, type DecorationSet, EditorView, GutterMarker, ViewPlugin, type ViewUpdate, crosshairCursor, dropCursor, gutter, highlightActiveLine, highlightActiveLineGutter,
  highlightSpecialChars, highlightTrailingWhitespace, highlightWhitespace, keymap, lineNumbers, rectangularSelection, scrollPastEnd,
} from '@codemirror/view'
import { HighlightStyle, Language, LanguageSupport, StreamLanguage, bracketMatching, ensureSyntaxTree, foldAll, foldGutter, foldKeymap, getIndentUnit, indentOnInput, indentUnit, syntaxTree, unfoldAll } from '@codemirror/language'
import { gotoLine, highlightSelectionMatches, openSearchPanel, searchKeymap, selectNextOccurrence, selectSelectionMatches } from '@codemirror/search'
import { acceptCompletion, autocompletion, closeBrackets, closeBracketsKeymap, closeCompletion, completionStatus, hasNextSnippetField, moveCompletionSelection, startCompletion } from '@codemirror/autocomplete'
import { lintGutter, lintKeymap, linter, type Diagnostic as EditorDiagnostic } from '@codemirror/lint'
import { needsRefresh, relint } from './relint'
import { Chunk, MergeView, diff as textDiff, unifiedMergeView } from '@codemirror/merge'
import { highlightCode, highlightTree, tagHighlighter, tags } from '@lezer/highlight'
import { python } from '@codemirror/lang-python'
import { java } from '@codemirror/lang-java'
import { json } from '@codemirror/lang-json'
import { markdown } from '@codemirror/lang-markdown'
import { javascript } from '@codemirror/lang-javascript'
import { html } from '@codemirror/lang-html'
import { css } from '@codemirror/lang-css'
import { rust } from '@codemirror/lang-rust'
import { cpp } from '@codemirror/lang-cpp'
import { go } from '@codemirror/lang-go'
import { xml } from '@codemirror/lang-xml'
import { yaml } from '@codemirror/lang-yaml'
import { sql } from '@codemirror/lang-sql'
import { toml } from '@codemirror/legacy-modes/mode/toml'
import { shell } from '@codemirror/legacy-modes/mode/shell'
import { powerShell } from '@codemirror/legacy-modes/mode/powershell'
import { stex } from '@codemirror/legacy-modes/mode/stex'
import { ruby } from '@codemirror/legacy-modes/mode/ruby'
import { kotlin, csharp } from '@codemirror/legacy-modes/mode/clike'
import { groovy } from '@codemirror/legacy-modes/mode/groovy'
import { dockerFile } from '@codemirror/legacy-modes/mode/dockerfile'
import { properties } from '@codemirror/legacy-modes/mode/properties'
import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { scopedOccurrences } from './occurrences'
import { expandSnippetBefore, smartCompletions, sourceColumn } from './completion'
import { caret } from './caret'
import { highlighting } from './highlight'
import { smartTyping } from './smart'
import { spellCheck, spellHook } from './spell'
import { builtInRefactors, runRefactor } from './refactor'

import { stickyScroll } from './sticky'
import { lspLanguage, quickFixes, serverCommands, serverDiagnostics, serverExtension, withServer, type QuickFix, type Server } from './lsp'
import { inlineSuggestions, type Suggest } from './ghost'
import { blameGutter, gitLines, setBlame } from './gitlines'
import type { BlameLine } from './bridge'
import { type Diagnostic, type Diff, clipboard, normalize } from './bridge'

const look = EditorView.theme({
  '&': { backgroundColor: 'var(--editor)', color: 'var(--ink)', fontSize: 'var(--editor-font-size)', height: '100%' },
  '&.cm-focused': { outline: 'none' },
  '.cm-scroller': { fontFamily: 'var(--font-mono)', lineHeight: 'var(--editor-line-height)', fontFeatureSettings: 'var(--font-features)', fontVariantLigatures: 'var(--ligatures)', overflow: 'auto' },
  '.cm-content': { padding: '20px 0 32px', caretColor: 'var(--ink)', '--line-guide': 'color-mix(in srgb, var(--ink) 13%, transparent)' },
  '.cm-line': { padding: '0 28px 0 14px' },
  '.cm-gutters': { backgroundColor: 'var(--editor)', color: 'var(--muted)', borderRight: '0', fontSize: 'calc(var(--editor-font-size) - 2px)' },
  '.cm-lineNumbers .cm-gutterElement': { padding: '0 8px 0 22px', minWidth: '46px', color: 'var(--line-number)' },
  '.cm-foldGutter .cm-gutterElement': { padding: '0 3px', color: 'var(--muted)', cursor: 'pointer' },
  // See-through so a selection on the current line still shows underneath.
  '.cm-activeLine': { backgroundColor: 'color-mix(in srgb, var(--ink) 3.5%, transparent)' },
  '.cm-gutterElement.cm-activeLineGutter': { backgroundColor: 'var(--current-line)', color: 'var(--ink)' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--caret, var(--ink))', borderLeftWidth: '2px' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection': { background: 'var(--text-selection) !important' },
  '.cm-selectionLayer .cm-selectionBackground': { opacity: '.75' },
  '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground': { opacity: '1' },
  '.cm-selectionMatch': { background: 'var(--occurrence)', borderRadius: '0' },
  '.cm-selectionMatch-main': { background: 'var(--occurrence)', outline: '1px solid var(--occurrence-border)' },
  '.cm-occurrence': { background: 'var(--occurrence)' },
  // Language server tooltips and panels, in the same paper style as the rest.
  '.cm-tooltip.cm-lsp-hover-tooltip, .cm-tooltip.cm-lsp-signature-tooltip': { border: '1px solid var(--float-line)', boxShadow: 'var(--lift-menu)', borderRadius: '0', background: 'var(--float)', maxWidth: 'min(560px, 70vw)', fontFamily: 'var(--font-ui)', fontSize: '12.5px', lineHeight: '1.55' },
  '.cm-lsp-hover-tooltip': { padding: '6px 4px', maxHeight: '320px', overflow: 'auto' },
  '.cm-lsp-documentation': { padding: '0 8px' },
  '.cm-lsp-documentation p': { margin: '4px 0' },
  '.cm-lsp-documentation code': { fontFamily: 'var(--font-mono)', fontSize: '12px' },
  '.cm-lsp-documentation pre': { fontFamily: 'var(--font-mono)', fontSize: '12px', padding: '6px 8px', margin: '4px 0', background: 'var(--hover)', whiteSpace: 'pre-wrap' },
  '.cm-lsp-documentation hr': { border: 'none', borderTop: '1px solid var(--line)', margin: '6px 0' },
  '.cm-tooltip.cm-lsp-signature-tooltip': { padding: '4px 10px', borderRadius: '0' },
  '.cm-lsp-signature': { fontFamily: 'var(--font-mono)', fontSize: '12.5px' },
  '.cm-lsp-active-parameter': { color: 'var(--ink)', fontWeight: '700', textDecoration: 'underline', textUnderlineOffset: '3px' },
  '.cm-lsp-signature-num': { color: 'var(--muted)', fontFamily: 'var(--font-ui)' },
  '.cm-panel.cm-lsp-reference-panel': { fontFamily: 'var(--font-ui)', fontSize: '12.5px', maxHeight: '240px', overflow: 'auto', padding: '0 0 6px', outline: 'none' },
  '.cm-lsp-reference-head': { display: 'flex', alignItems: 'center', padding: '4px 10px 4px 16px', color: 'var(--ink)', fontSize: '12px', borderBottom: '1px solid var(--line)', position: 'sticky', top: '0', background: 'var(--panel)' },
  '.cm-lsp-reference-head span': { flex: '1' },
  '.cm-lsp-reference-head button': { font: '12px var(--font-ui)', color: 'var(--muted)', background: 'none', border: 'none', cursor: 'pointer', padding: '2px 6px' },
  '.cm-lsp-reference-head button:hover': { color: 'var(--ink)' },
  '.cm-lsp-reference-file': { padding: '6px 16px 2px', color: 'var(--muted)', fontSize: '11px', fontWeight: '600' },
  '.cm-lsp-reference strong': { fontWeight: '700', color: 'var(--ink)' },
  '.cm-lsp-reference': { padding: '2px 16px', cursor: 'pointer', fontFamily: 'var(--font-mono)', fontSize: '12px', whiteSpace: 'pre', overflow: 'hidden', textOverflow: 'ellipsis' },
  '.cm-lsp-reference:hover': { background: 'var(--hover)' },
  '.cm-lsp-reference[aria-selected]': { background: 'var(--selection)' },
  '.cm-lsp-reference-line': { color: 'var(--muted)', marginRight: '10px' },
  '.cm-panel.cm-dialog': { padding: '8px 16px', fontFamily: 'var(--font-ui)', fontSize: '12.5px', display: 'flex', alignItems: 'center', gap: '8px' },
  '.cm-panel.cm-dialog input': { font: '12.5px var(--font-mono)', padding: '4px 8px', border: '1px solid var(--line)', borderRadius: '0', background: 'var(--editor)', color: 'var(--ink)', outline: 'none' },
  '.cm-panel.cm-dialog input:focus': { borderColor: 'var(--ink)' },
  '.cm-panel.cm-dialog button': { font: '12px var(--font-ui)', padding: '3px 10px', border: '1px solid var(--line)', borderRadius: '0', background: 'transparent', color: 'var(--ink)', cursor: 'pointer' },
  '.cm-panel.cm-dialog button[name=close]': { border: 'none', color: 'var(--muted)', marginLeft: 'auto' },
  '.cm-refactor-form': { display: 'flex', alignItems: 'center', gap: '12px', flexWrap: 'wrap' },
  '.cm-refactor-form > label:first-child': { display: 'flex', alignItems: 'center', gap: '8px' },
  '.cm-refactor-check': { display: 'flex', alignItems: 'center', gap: '4px', color: 'var(--secondary)' },
  '.cm-refactor-check input': { accentColor: 'var(--ink)' },
  '.cm-lsp-message-error': { color: 'var(--red)' },
  // Gutters keep one width while scrolling (it depends on the file, never on which lines are on screen).
  '.cm-tests': { width: '0', overflow: 'hidden' },
  '&.has-tests .cm-tests': { width: '18px' },
  '.cm-tests .cm-gutterElement': { padding: '0 2px 0 4px', cursor: 'pointer' },
  '.cm-test-marker': { display: 'inline-block', width: '12px', textAlign: 'center', fontSize: '10px', fontFamily: 'var(--font-sans)', color: 'var(--green)' },
  '.cm-test-marker.is-idle': { color: 'var(--muted)' },
  '.cm-test-marker.is-failed': { color: 'var(--red)', fontWeight: '700' },
  '.cm-test-marker.is-skipped': { color: 'var(--muted)' },
  '.cm-test-marker:hover': { color: 'var(--ink)' },
  '.cm-line.cm-blame-line::after': { content: 'attr(data-blame)', marginLeft: '3em', color: 'var(--muted)', opacity: '.7', fontFamily: 'var(--font-sans)', fontSize: '11.5px', fontStyle: 'normal', whiteSpace: 'pre', pointerEvents: 'none', animation: 'cm-blame-in 160ms ease' },
  '@keyframes cm-blame-in': { from: { opacity: '0' }, to: { opacity: '.7' } },
  '.cm-blame-gutter .cm-gutterElement': { padding: '0 12px 0 10px', color: 'var(--muted)', fontFamily: 'var(--font-sans)', fontSize: '11px', whiteSpace: 'pre', opacity: '.8' },
  '.cm-blame-gutter .is-fresh': { color: 'var(--ink)' },
  '.cm-conflict-bar': { display: 'flex', gap: '14px', padding: '3px 14px 3px 14px', fontFamily: 'var(--font-sans)', fontSize: '11.5px' },
  '.cm-conflict-bar button': { color: 'var(--muted)', cursor: 'pointer', textDecoration: 'underline', textUnderlineOffset: '3px', textDecorationColor: 'var(--line)' },
  '.cm-conflict-bar button:hover': { color: 'var(--ink)' },
  '.cm-conflict-current': { background: 'color-mix(in srgb, var(--green) 12%, transparent)' },
  '.cm-conflict-incoming': { background: 'color-mix(in srgb, #3d6fd9 12%, transparent)' },
  '.cm-conflict-base': { background: 'color-mix(in srgb, var(--muted) 10%, transparent)' },
  '.cm-conflict-marker': { color: 'var(--muted)', background: 'color-mix(in srgb, var(--ink) 5%, transparent)' },
  '.cm-breakpoints': { width: '14px', cursor: 'pointer' },
  '.cm-breakpoints .cm-gutterElement': { display: 'flex', alignItems: 'center', justifyContent: 'center', padding: '0' },
  '.cm-breakpoints .cm-gutterElement:hover::after': { content: '""', width: '8px', height: '8px', borderRadius: '50%', background: 'color-mix(in srgb, var(--red) 35%, transparent)' },
  '.cm-breakpoint': { width: '8px', height: '8px', borderRadius: '50%', background: 'var(--red)' },
  '.cm-breakpoint.is-condition': { background: 'transparent', boxShadow: 'inset 0 0 0 2px var(--red)' },
  '.cm-breakpoint.is-log': { borderRadius: '0', transform: 'rotate(45deg) scale(.85)', background: 'var(--amber)' },
  '.cm-coverage': { width: '0', overflow: 'hidden' },
  '&.has-coverage .cm-coverage': { width: '5px' },
  '.cm-coverage .cm-gutterElement': { padding: '0 0 0 2px' },
  '.cm-covered, .cm-missed': { width: '3px', height: '100%', minHeight: '1em' },
  '.cm-covered': { background: 'color-mix(in srgb, var(--green) 55%, transparent)' },
  '.cm-missed': { background: 'color-mix(in srgb, var(--red) 60%, transparent)' },
  '.cm-breakpoints .cm-gutterElement:has(.cm-breakpoint):hover::after': { content: 'none' },
  '.cm-debug-line': { background: 'color-mix(in srgb, var(--amber) 18%, transparent) !important', boxShadow: 'inset 2px 0 0 var(--amber)' },
  '.cm-ghost': { color: 'var(--muted)', opacity: '.75', whiteSpace: 'pre', pointerEvents: 'none' },
  '.cm-content[data-suggesting] .cm-cursor-primary, &.cm-focused .cm-content[data-suggesting] ~ .cm-cursorLayer .cm-cursor': { borderLeftColor: 'var(--muted)' },
  '.cm-occurrence-write': { background: 'color-mix(in srgb, var(--occurrence) 55%, var(--occurrence-border))' },
  '.cm-occurrence-keyword': { background: 'var(--occurrence)' },
  '.cm-lintRange-error': { backgroundImage: 'none', textDecoration: 'underline wavy var(--red)', textDecorationSkipInk: 'none', textUnderlineOffset: '3px', textDecorationThickness: '1px' },
  '.cm-lintRange-warning': { backgroundImage: 'none', textDecoration: 'underline wavy var(--amber)', textDecorationSkipInk: 'none', textUnderlineOffset: '3px', textDecorationThickness: '1px' },
  '.cm-lintRange-info': { backgroundImage: 'none', textDecoration: 'underline dotted var(--muted)', textUnderlineOffset: '3px' },
  '.cm-tooltip.cm-tooltip-lint': { border: '1px solid var(--float-line)', boxShadow: 'var(--lift-menu)', fontFamily: 'var(--font-ui)', fontSize: '12px' },
  '.cm-diagnostic': { padding: '6px 10px', borderLeft: '2px solid var(--line)' },
  '.cm-diagnostic-error': { borderLeftColor: 'var(--red)' },
  '.cm-diagnostic-warning': { borderLeftColor: 'var(--amber)' },
  '.cm-diagnosticSource': { color: 'var(--muted)', opacity: '1' },
  '.cm-lint-marker': { width: '7px', height: '7px', borderRadius: '0', content: 'none' },
  '.cm-lint-marker-error': { content: 'none', background: 'var(--red)' },
  '.cm-lint-marker-warning': { content: 'none', background: 'var(--amber)' },
  '.cm-gutter-changes': { width: '7px' },
  '.cm-gutter-changes .cm-gutterElement': { padding: '0 0 0 4px', cursor: 'pointer' },
  '.cm-change': { width: '3px', height: '100%' },
  '.cm-change-add': { background: 'var(--green)' },
  '.cm-change-mod': { background: 'var(--amber)' },
  '.cm-change-del': { width: '0', height: '0', borderTop: '4px solid transparent', borderBottom: '4px solid transparent', borderLeft: '5px solid var(--red)', marginTop: '-4px' },
  '.cm-line.cm-guided': { backgroundRepeat: 'no-repeat' },
  '.cm-sticky': { position: 'absolute', top: '0', left: '0', right: '0', zIndex: '6', overflow: 'hidden', background: 'var(--editor-solid, var(--editor))', boxShadow: '0 1px 0 var(--line), 0 6px 12px -10px var(--shadow)', fontFamily: 'var(--font-mono)', lineHeight: 'var(--editor-line-height)' },
  '.cm-sticky-line': { position: 'relative', zIndex: '1', display: 'flex', alignItems: 'center', cursor: 'pointer', whiteSpace: 'pre', overflow: 'hidden', background: 'var(--editor-solid, var(--editor))' },
  '.cm-sticky-line:last-child': { zIndex: '0' },
  '.cm-size-probe': { position: 'absolute', top: '0', left: '0', visibility: 'hidden', pointerEvents: 'none', whiteSpace: 'pre' },
  '.cm-sticky-line:hover': { background: 'var(--hover)' },
  '.cm-sticky-number': { flex: 'none', boxSizing: 'border-box', width: 'var(--sticky-left)', paddingRight: '26px', textAlign: 'right', color: 'var(--muted)', fontSize: '0.86em' },
  '.cm-sticky-code': { paddingLeft: '14px', overflow: 'hidden', textOverflow: 'ellipsis' },
  '.cm-highlightSpace': { backgroundImage: 'radial-gradient(circle at 50% 55%, var(--muted) 12%, transparent 13%)', opacity: '.5' },
  '.cm-highlightTab': { opacity: '.5' },
  '.cm-trailingSpace': { backgroundColor: 'color-mix(in srgb, var(--red) 18%, transparent)' },
  '&.cm-focused .cm-matchingBracket': { background: 'var(--accent-fill)', outline: '1px solid var(--accent-border)' },
  '.cm-panels, .cm-tooltip': { background: 'var(--panel)', color: 'var(--ink)', borderColor: 'var(--line)' },
  '.cm-panels.cm-panels-top': { borderBottom: '1px solid var(--line)' },
  '.cm-tooltip-autocomplete > ul > li[aria-selected]': { background: 'var(--selection)', color: 'var(--ink)' },
  '.cm-tooltip-autocomplete': { border: '1px solid var(--float-line)', boxShadow: 'var(--lift-menu)', background: 'var(--float)', padding: '4px 0 0' },
  '.cm-tooltip-autocomplete > ul': { fontFamily: 'var(--font-mono)', fontSize: 'calc(var(--editor-font-size) - 1px)', minWidth: '320px', maxWidth: 'min(640px, 80vw)', maxHeight: '15em' },
  '.cm-tooltip-autocomplete > ul > li': { display: 'flex', alignItems: 'center', gap: '8px', padding: '3px 12px 3px 10px', lineHeight: '1.5' },
  '.cm-tooltip-autocomplete::after': { content: '"Tab to accept · Enter for a new line"', display: 'block', padding: '6px 12px', borderTop: '1px solid var(--line)', marginTop: '4px', color: 'var(--muted)', fontFamily: 'var(--font-sans)', fontSize: '11px' },
  '.cm-completionLabel': { color: 'var(--ink)' },
  '.cm-completionMatchedText': { textDecoration: 'none', color: 'var(--accent-strong, var(--keyword))', fontWeight: '600' },
  '.cm-completionDetail': { marginLeft: '0', color: 'var(--muted)', fontStyle: 'normal', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', flex: '1' },
  '.cm-completionSource': { marginLeft: 'auto', paddingLeft: '18px', color: 'var(--muted)', fontFamily: 'var(--font-sans)', fontSize: '11px' },
  '.cm-completionIcon': { width: '16px', height: '16px', padding: '0', marginRight: '2px', display: 'inline-grid', placeItems: 'center', opacity: '1', fontSize: '10px', fontFamily: 'var(--font-sans)', fontWeight: '600', border: '1px solid var(--line)', color: 'var(--muted)' },
  '.cm-completionIcon::after': { content: '"·"' },
  '.cm-completionIcon-function::after, .cm-completionIcon-method::after': { content: '"f"' },
  '.cm-completionIcon-function, .cm-completionIcon-method': { color: 'var(--function)', borderColor: 'color-mix(in srgb, var(--function) 45%, var(--line))' },
  '.cm-completionIcon-class::after, .cm-completionIcon-type::after': { content: '"C"' },
  '.cm-completionIcon-class, .cm-completionIcon-type': { color: 'var(--type)', borderColor: 'color-mix(in srgb, var(--type) 45%, var(--line))' },
  '.cm-completionIcon-variable::after': { content: '"v"' },
  '.cm-completionIcon-variable': { color: 'var(--variable)' },
  '.cm-completionIcon-property::after': { content: '"p"' },
  '.cm-completionIcon-property': { color: 'var(--property)' },
  '.cm-completionIcon-keyword::after': { content: '"k"' },
  '.cm-completionIcon-keyword': { color: 'var(--keyword)', borderColor: 'color-mix(in srgb, var(--keyword) 40%, var(--line))' },
  '.cm-completionIcon-text::after': { content: '"a"' },
  '.cm-completionIcon-snippet::after': { content: '"s"' },
  '.cm-completionIcon-snippet': { color: 'var(--accent-strong, var(--keyword))', borderStyle: 'dashed' },
  // Tab stops in filled-in templates (Javadoc, docstrings, constructors) stay invisible: no stand-in carets at
  // empty stops, no highlight on what you type. Tab still moves between them.
  '.cm-snippetField': { background: 'none', outline: 'none' },
  '.cm-snippetFieldPosition': { display: 'none' },
  '.cm-searchMatch': { backgroundColor: 'var(--accent-fill)', outline: '1px solid var(--accent-border)' },
  '.cm-searchMatch-selected': { outline: '1px solid var(--accent)' },
  '.cm-button, .cm-textfield': { background: 'var(--editor)', color: 'var(--ink)', border: '1px solid var(--line)', borderRadius: '0', backgroundImage: 'none' },
  '.cm-panel.cm-search label': { color: 'var(--secondary)' },
  '.cm-gutter-lint': { width: '14px' },
  '.cm-gutter-lint .cm-gutterElement': { padding: '0', display: 'flex', alignItems: 'center', justifyContent: 'center' },
  '.cm-foldPlaceholder': { background: 'var(--hover)', border: '1px solid var(--line)', color: 'var(--muted)' },
  '.cm-deletedChunk': { background: 'color-mix(in srgb, var(--red) 12%, var(--editor))', color: 'var(--ink)' },
  '.cm-insertedLine, .cm-changedLine': { background: 'color-mix(in srgb, var(--green) 10%, var(--editor))' },
  '.cm-deletedLine': { background: 'color-mix(in srgb, var(--red) 12%, var(--editor))' },
  '.cm-changedText': { background: 'color-mix(in srgb, var(--green) 28%, transparent) !important' },
  '.cm-deletedText': { background: 'color-mix(in srgb, var(--red) 28%, transparent) !important' },
  '.cm-deletedChunk button': { display: 'none' },
})

const syntax = HighlightStyle.define([
  { tag: [tags.keyword, tags.operatorKeyword, tags.controlKeyword, tags.moduleKeyword, tags.definitionKeyword, tags.modifier, tags.self], color: 'var(--keyword)' },
  { tag: [tags.string, tags.special(tags.string), tags.regexp, tags.character], color: 'var(--string)' },
  { tag: [tags.number, tags.bool, tags.null, tags.atom, tags.constant(tags.variableName)], color: 'var(--number)' },
  { tag: [tags.className, tags.typeName, tags.annotation, tags.meta, tags.processingInstruction, tags.namespace], color: 'var(--type)' },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName), tags.function(tags.definition(tags.variableName)), tags.macroName], color: 'var(--function)' },
  { tag: [tags.self, tags.special(tags.variableName)], color: 'var(--keyword)', fontStyle: 'italic' },
  { tag: [tags.standard(tags.variableName), tags.standard(tags.function(tags.variableName))], color: 'var(--function)' },
  { tag: [tags.definition(tags.className), tags.definition(tags.typeName)], color: 'var(--type)', fontWeight: '500' },
  { tag: [tags.function(tags.definition(tags.variableName)), tags.function(tags.definition(tags.propertyName))], color: 'var(--function)', fontWeight: '500' },
  { tag: [tags.variableName, tags.definition(tags.variableName)], color: 'var(--variable)' },
  { tag: [tags.propertyName, tags.definition(tags.propertyName), tags.attributeName], color: 'var(--property)' },
  { tag: [tags.escape, tags.special(tags.string)], color: 'var(--number)' },
  { tag: [tags.labelName, tags.macroName], color: 'var(--type)' },
  { tag: [tags.comment, tags.lineComment, tags.blockComment, tags.docComment], color: 'var(--comment)', fontStyle: 'var(--comment-style)' },
  { tag: [tags.heading], color: 'var(--keyword)', fontWeight: '600' },
  { tag: [tags.link, tags.url], color: 'var(--accent)', textDecoration: 'underline' },
  { tag: [tags.emphasis], fontStyle: 'italic' },
  { tag: [tags.strong], fontWeight: '650' },
  { tag: [tags.tagName], color: 'var(--tag)' },
  { tag: [tags.attributeName], color: 'var(--attribute)' },
  { tag: [tags.operator, tags.punctuation, tags.separator, tags.bracket], color: 'var(--operator)' },
  { tag: [tags.invalid], color: 'var(--red)' },
])

const modes: { name: string; extensions: string[]; files?: string[]; indent?: number; load: () => Extension }[] = [
  { name: 'Python', extensions: ['py', 'pyi', 'pyw'], indent: 4, load: () => python() },
  { name: 'Java', extensions: ['java'], indent: 4, load: () => java() },
  { name: 'JavaScript', extensions: ['js', 'mjs', 'cjs'], load: () => javascript() },
  { name: 'JavaScript JSX', extensions: ['jsx'], load: () => javascript({ jsx: true }) },
  { name: 'TypeScript', extensions: ['ts', 'mts', 'cts'], load: () => javascript({ typescript: true }) },
  { name: 'TypeScript JSX', extensions: ['tsx'], load: () => javascript({ typescript: true, jsx: true }) },
  { name: 'JSON', extensions: ['json', 'jsonc', 'ipynb'], load: () => json() },
  { name: 'Markdown', extensions: ['md', 'markdown', 'mdx'], load: () => markdown() },
  { name: 'HTML', extensions: ['html', 'htm', 'vue', 'svelte'], load: () => html() },
  { name: 'CSS', extensions: ['css', 'scss', 'less'], load: () => css() },
  { name: 'Rust', extensions: ['rs'], indent: 4, load: () => rust() },
  { name: 'C++', extensions: ['c', 'h', 'cpp', 'cc', 'cxx', 'hpp', 'hh'], indent: 4, load: () => cpp() },
  { name: 'Go', extensions: ['go'], indent: 4, load: () => go() },
  { name: 'XML', extensions: ['xml', 'svg', 'plist', 'xsd', 'csproj'], files: ['pom.xml'], load: () => xml() },
  { name: 'YAML', extensions: ['yml', 'yaml'], load: () => yaml() },
  { name: 'SQL', extensions: ['sql'], load: () => sql() },
  { name: 'TOML', extensions: ['toml'], files: ['Cargo.lock', 'poetry.lock'], load: () => StreamLanguage.define(toml) },
  { name: 'Shell', extensions: ['sh', 'bash', 'zsh', 'fish'], files: ['.bashrc', '.zshrc', '.profile', 'gradlew', 'mvnw'], load: () => StreamLanguage.define(shell) },
  { name: 'PowerShell', extensions: ['ps1', 'psm1'], indent: 4, load: () => StreamLanguage.define(powerShell) },
  { name: 'Ruby', extensions: ['rb'], load: () => StreamLanguage.define(ruby) },
  { name: 'LaTeX', extensions: ['tex', 'latex', 'ltx', 'sty', 'cls', 'bib'], indent: 2, load: () => StreamLanguage.define(stex) },
  { name: 'Kotlin', extensions: ['kt', 'kts'], indent: 4, load: () => StreamLanguage.define(kotlin) },
  { name: 'C#', extensions: ['cs'], indent: 4, load: () => StreamLanguage.define(csharp) },
  { name: 'Groovy', extensions: ['gradle', 'groovy'], indent: 4, load: () => StreamLanguage.define(groovy) },
  { name: 'Dockerfile', extensions: ['dockerfile'], files: ['Dockerfile'], load: () => StreamLanguage.define(dockerFile) },
  { name: 'Properties', extensions: ['properties', 'ini', 'cfg', 'conf', 'env'], files: ['.gitignore', '.env', '.editorconfig'], load: () => StreamLanguage.define(properties) },
]

/** Where refactorings report what they did (Ide sets it to its toasts). */
export const refactorHook: { notify: (message: string) => void } = { notify: () => {} }
const notifyRefactor = (message: string) => refactorHook.notify(message)

function mode(path: string) {
  const name = path.split('/').at(-1) ?? path
  const extension = name.includes('.') ? name.split('.').at(-1)!.toLowerCase() : ''
  return modes.find(item => item.files?.includes(name)) ?? modes.find(item => item.extensions.includes(extension))
}

export const language = (path: string) => mode(path)?.name ?? 'Plain Text'
export const defaultIndent = (path: string) => mode(path)?.indent ?? 2

export interface EditorOptions {
  wrap: boolean; lineNumbers: boolean; highlightLine: boolean; tabSize: number; layout: 'inline' | 'split'; autocomplete: boolean
  occurrences?: boolean; whitespace?: 'none' | 'trailing' | 'all'; indentGuides?: boolean; closeBrackets?: boolean; scrollPastEnd?: boolean
  errors?: boolean; changes?: boolean; cursorBlink?: boolean; folding?: boolean; blameColumn?: boolean
  /** Fill in the constructor when a new class is started. */
  constructors?: boolean
  /** Docstrings and Javadoc filled in from the signature. */
  docTemplates?: boolean
  /** `{name}` in a plain Python string makes it an f-string. */
  fStrings?: boolean
  /** Enter inside a line comment continues it. */
  continueComments?: boolean
  /** Spell check comments, docstrings and prose files. */
  spellCheck?: boolean
  /** Keep the enclosing function or class header at the top while scrolling inside it. */
  sticky?: boolean
  /** Columns to draw a line guide at (empty for none). */
  rulers?: number[]
  /** Focus mode: keep the line being typed on (or moved to with the keyboard) in the middle. */
  centerCaret?: boolean
  /** Vim or Emacs keys on top of the usual ones. */
  keys?: 'default' | 'vim' | 'emacs'
  /** Show the language server's inlay hints. */
  inlayHints?: boolean
}

// Suggestions are accepted with Tab, never Enter, so Enter always makes a new line.
const completionKeys = Prec.highest(keymap.of([
  { key: 'Tab', run: acceptCompletion },
  { key: 'Ctrl-Space', run: startCompletion },
  { key: 'Escape', run: closeCompletion },
  { key: 'ArrowDown', run: moveCompletionSelection(true) },
  { key: 'ArrowUp', run: moveCompletionSelection(false) },
  { key: 'PageDown', run: moveCompletionSelection(true, 'page') },
  { key: 'PageUp', run: moveCompletionSelection(false, 'page') },
]))

const snippetLanguages: Record<string, string> = { Python: 'python', Java: 'java', JavaScript: 'javascript', 'JavaScript JSX': 'javascript', TypeScript: 'javascript', 'TypeScript JSX': 'javascript', LaTeX: 'latex' }
const snippetLanguage = (path: string) => snippetLanguages[mode(path)?.name ?? ''] ?? ''

/** Ranked word suggestions for code; markup and data languages keep CodeMirror's own (tags, properties). */
function completionFor(path: string, whileTyping: boolean) {
  const name = mode(path)?.name ?? 'Plain Text'
  const smart = snippetLanguages[name]
  const own = smart !== undefined || ['Plain Text', 'Markdown', 'Rust', 'Go', 'C++', 'Kotlin', 'C#', 'Ruby', 'Shell', 'Groovy', 'PowerShell'].includes(name)
  return autocompletion({
    activateOnTyping: whileTyping, defaultKeymap: false, icons: true, maxRenderedOptions: 40,
    addToOptions: [sourceColumn], optionClass: () => 'cm-completion-row',
    ...(own ? { override: [withServer(smartCompletions(smart ?? '', path))] } : {}),
  })
}

/** The Vim and Emacs keys, loaded the first time they are chosen: few people use them, and they are large. */
const otherKeys: { vim?: () => Extension; emacs?: () => Extension } = {}
const loadingKeys: Partial<Record<'vim' | 'emacs', Promise<void>>> = {}
function loadKeys(keys: 'vim' | 'emacs') {
  return loadingKeys[keys] ??= keys === 'vim'
    ? import('@replit/codemirror-vim').then(({ vim }) => { otherKeys.vim = () => vim({ status: true }) })
    : import('@replit/codemirror-emacs').then(({ emacs }) => { otherKeys.emacs = () => emacs() })
}

const configuration = new Compartment()
const serverSlot = new Compartment()
function serverFor(props: Props): Extension {
  const language = lspLanguage(props.path)
  return props.server && props.serverUri && language && !props.diff && !props.readOnly ? serverExtension(props.server, props.serverUri, language.id, props.options.inlayHints !== false) : []
}
function configure(options: EditorOptions, path: string): Extension {
  return [
    options.wrap ? EditorView.lineWrapping : [],
    options.lineNumbers ? [lineNumbers(), highlightActiveLineGutter()] : [],
    options.highlightLine ? highlightActiveLine() : [],
    options.centerCaret ? centerCaret : [],
    // Vim and Emacs keys go first, so they see keys before Still's own bindings.
    options.keys && options.keys !== 'default' ? Prec.highest(otherKeys[options.keys]?.() ?? []) : [],
    // Off: suggestions only appear with Ctrl+Space. On: they appear while typing.
    completionFor(path, options.autocomplete),
    smartTyping(mode(path)?.name ?? '', { constructors: options.constructors !== false, docs: options.docTemplates !== false, fStrings: options.fStrings !== false, comments: options.continueComments === true, closeBrackets: options.closeBrackets !== false }),
    // A snippet's name then Tab expands it at once, like a live template, even before suggestions show.
    Prec.highest(keymap.of([{ key: 'Tab', run: view => completionStatus(view.state) === 'active' || hasNextSnippetField(view.state) ? false : expandSnippetBefore(view, snippetLanguage(path)) }])),
    stickyScroll(line => highlightToHtml(line, path.split('.').at(-1) ?? ''), options.sticky !== false),
    options.rulers?.length ? lineGuides(options.rulers) : [],
    options.spellCheck !== false ? spellCheck(mode(path)?.name ?? (/\.(txt|text|rst)$/i.test(path) ? 'Plain Text' : ''), word => spellHook.add(word)) : [],
    EditorState.tabSize.of(options.tabSize),
    indentUnit.of(' '.repeat(options.tabSize)),
    // Other uses of the word under the caret (or of the selected text) are marked.
    // Other uses of the selected text are always marked. With nothing selected, the variable under the caret
    // is marked where it's in scope (Python, JavaScript, Java), or the plain word elsewhere.
    options.occurrences !== false && !['Python', 'Java', 'JavaScript', 'JavaScript JSX', 'TypeScript', 'TypeScript JSX'].includes(mode(path)?.name ?? '')
      ? highlightSelectionMatches({ highlightWordAroundCursor: true, minSelectionLength: 2 }) : highlightSelectionMatches({ minSelectionLength: 2 }),
    options.occurrences !== false ? scopedOccurrences : [],
    options.whitespace === 'all' ? highlightWhitespace() : options.whitespace === 'trailing' ? highlightTrailingWhitespace() : [],
    options.indentGuides !== false ? indentGuides : [],
    options.closeBrackets !== false ? [closeBrackets(), keymap.of(closeBracketsKeymap)] : [],
    options.scrollPastEnd ? scrollPastEnd() : [],
    options.folding !== false ? foldGutter({ markerDOM: open => { const marker = document.createElement('span'); marker.className = 'cm-fold-marker' + (open ? ' open' : ''); return marker } }) : [],
    caret(options.cursorBlink !== false),
    options.blameColumn ? blameGutter : [],
    mode(path)?.load() ?? [],
  ]
}

/** CodeMirror keeps the line heights and character width it measured, and the gutter is drawn from them. When the
 *  text's real size changes without it hearing of it (a font that loads late, Settings, Ctrl+= / Ctrl+-, an editor
 *  shown again), the line numbers and the current-line highlight drift away from the text. A hidden line of text
 *  in the editor's own font changes size with it, so the lines are measured again whenever that happens. */
const remeasure = ViewPlugin.fromClass(class {
  probe = document.createElement('div')
  observer: ResizeObserver
  constructor(readonly view: EditorView) {
    this.probe.className = 'cm-size-probe'
    this.probe.setAttribute('aria-hidden', 'true')
    this.probe.textContent = '0'.repeat(20)
    view.scrollDOM.appendChild(this.probe)
    this.observer = new ResizeObserver(entries => {
      // The editor or its text changed size: a plain measure is enough, and also draws the lines that came into view.
      if (entries.some(entry => entry.target === this.probe)) (view as unknown as { viewState: { mustMeasureContent: boolean | 'refresh' } }).viewState.mustMeasureContent = 'refresh'
      view.requestMeasure()
    })
    for (const element of [this.probe, view.contentDOM, view.scrollDOM]) this.observer.observe(element)
  }
  destroy() { this.observer.disconnect(); this.probe.remove() }
})

/** How wide this file's code is, for centring it when the sidebar is hidden (Settings → Appearance → Layout).
 *  The width follows the file: most of its lines (the 98th percentile, so one long URL or minified line doesn't
 *  count), with tabs expanded, between 40 and 120 characters, plus the gutters. It is rounded up to 4 characters
 *  and only shrinks by 8 or more, so it doesn't shift while typing. */
const codeWidth = ViewPlugin.fromClass(class {
  chars = 0
  timer: ReturnType<typeof setTimeout> | undefined
  constructor(readonly view: EditorView) { this.measure(); view.requestMeasure({ read: () => null, write: () => this.apply() }) }
  update(update: ViewUpdate) {
    if (update.docChanged) { clearTimeout(this.timer); this.timer = setTimeout(() => { this.measure(); this.apply() }, 400) }
    else if (update.geometryChanged) this.apply()
  }
  measure() {
    const doc = this.view.state.doc, tab = this.view.state.tabSize
    const step = Math.max(1, Math.floor(doc.lines / 20000))
    const lengths: number[] = []
    for (let n = 1; n <= doc.lines; n += step) {
      const text = doc.line(n).text
      if (!text.trim()) continue
      let width = 0
      for (const ch of text.length > 400 ? text.slice(0, 400) : text) width = ch === '\t' ? width + tab - (width % tab) : width + 1
      lengths.push(width)
    }
    lengths.sort((a, b) => a - b)
    const typical = lengths.length ? lengths[Math.min(lengths.length - 1, Math.floor(lengths.length * 0.98))] : 80
    const chars = Math.ceil(Math.min(120, Math.max(40, typical + 2)) / 4) * 4
    if (chars > this.chars || this.chars - chars >= 8) this.chars = chars
  }
  apply() {
    const gutters = this.view.dom.querySelector<HTMLElement>('.cm-gutters')?.offsetWidth ?? 0
    this.view.dom.style.setProperty('--code-width', `calc(${gutters + 12}px + ${this.chars}ch)`)
  }
  destroy() { clearTimeout(this.timer) }
})

/** With several cursors, or the moment their number changes (Alt+click, Esc back to one), cursors don't glide:
 *  CodeMirror reuses cursor elements in order, so a gliding one would slide across to some other cursor's place. */
const caretGuard = ViewPlugin.fromClass(class {
  frame = 0
  constructor(readonly view: EditorView) { view.dom.classList.toggle('multi-caret', view.state.selection.ranges.length > 1) }
  update(update: ViewUpdate) {
    const before = update.startState.selection.ranges.length, after = update.state.selection.ranges.length
    if (before === after) return
    const dom = this.view.dom
    dom.classList.toggle('multi-caret', after > 1)
    dom.classList.add('caret-jump')
    cancelAnimationFrame(this.frame)
    // Two frames: CodeMirror draws the cursors in the next one; the glide comes back after that.
    this.frame = requestAnimationFrame(() => { this.frame = requestAnimationFrame(() => dom.classList.remove('caret-jump')) })
  }
  destroy() { cancelAnimationFrame(this.frame) }
})

/** Scrollbars show while scrolling or when the pointer is near them, then fade away. */
const fadingScrollbars = ViewPlugin.fromClass(class {
  timer: ReturnType<typeof setTimeout> | undefined
  near = false
  constructor(readonly view: EditorView) {
    view.scrollDOM.addEventListener('scroll', this.scrolled, { passive: true })
    view.scrollDOM.addEventListener('pointermove', this.moved, { passive: true })
    view.scrollDOM.addEventListener('pointerleave', this.left)
  }
  scrolled = () => {
    this.view.scrollDOM.classList.add('is-scrolling')
    clearTimeout(this.timer)
    this.timer = setTimeout(() => this.view.scrollDOM.classList.remove('is-scrolling'), 900)
  }
  moved = (event: PointerEvent) => {
    const box = this.view.scrollDOM.getBoundingClientRect()
    const near = box.right - event.clientX < 16 || box.bottom - event.clientY < 16
    if (near !== this.near) { this.near = near; this.view.scrollDOM.classList.toggle('is-near-bar', near) }
  }
  left = () => { if (this.near) { this.near = false; this.view.scrollDOM.classList.remove('is-near-bar') } }
  destroy() {
    clearTimeout(this.timer)
    this.view.scrollDOM.removeEventListener('scroll', this.scrolled)
    this.view.scrollDOM.removeEventListener('pointermove', this.moved)
    this.view.scrollDOM.removeEventListener('pointerleave', this.left)
  }
})

/** Vertical lines at each indentation level. Drawn as part of each line's background, so they
 *  run unbroken from line to line, and blank lines inside a block carry them across. */
function indentColumns(text: string, unit: number) {
  let column = 0
  for (let index = 0; index < text.length; index++) {
    const char = text.charCodeAt(index)
    if (char === 9) column += unit - (column % unit)
    else if (char === 32) column++
    else return { column, blank: false }
  }
  return { column, blank: true }
}
/** Typewriter scrolling: typing, deleting and keyboard moves keep the caret's line in the middle. A
 *  mouse click or scrolling doesn't; the next key brings the line back to the centre. */
const centerCaret = EditorState.transactionExtender.of(transaction => {
  if (!transaction.selection && !transaction.docChanged) return null
  const keyboard = transaction.isUserEvent('input') || transaction.isUserEvent('delete') || transaction.isUserEvent('undo') || transaction.isUserEvent('redo') || transaction.isUserEvent('move')
    || (transaction.isUserEvent('select') && !transaction.isUserEvent('select.pointer'))
  return keyboard ? { effects: EditorView.scrollIntoView(transaction.newSelection.main.head, { y: 'center' }) } : null
})

/** Line guides: a thin vertical line at a column (80, 100, 120…), like other editors' rulers. They are part of the
 *  code's own background and placed in characters (ch), so they stay on their column while the code moves, when its
 *  font changes, and out of sight when wrapped lines never reach that far. */
const lineGuides = (columns: number[]) => EditorView.contentAttributes.of({
  style: `background: ${columns.map(column => `linear-gradient(var(--line-guide), var(--line-guide)) calc(14px + ${column}ch) 0 / 1px 100% no-repeat`).join(', ')}`,
})

const indentGuides = ViewPlugin.fromClass(class {
  decorations: DecorationSet
  constructor(view: EditorView) { this.decorations = this.build(view) }
  update(update: ViewUpdate) { if (update.docChanged || update.viewportChanged || update.geometryChanged) this.decorations = this.build(update.view) }
  build(view: EditorView) {
    const builder = new RangeSetBuilder<Decoration>()
    const doc = view.state.doc
    const unit = Math.max(1, getIndentUnit(view.state))
    // The indentation a blank line takes: the smaller of the lines around it (looking a little way).
    const around = (number: number, step: 1 | -1) => {
      for (let at = number + step, seen = 0; at >= 1 && at <= doc.lines && seen < 200; at += step, seen++) {
        const found = indentColumns(doc.line(at).text, unit)
        if (!found.blank) return found.column
      }
      return 0
    }
    const cache = new Map<number, Decoration>()
    for (const { from, to } of view.visibleRanges) {
      for (let position = from; position <= to;) {
        const line = doc.lineAt(position)
        const measured = indentColumns(line.text, unit)
        const column = measured.blank ? Math.min(around(line.number, -1), around(line.number, 1)) : measured.column
        const levels = Math.ceil(column / unit) - 1
        if (levels > 0) {
          let decoration = cache.get(levels)
          if (!decoration) {
            const xs = Array.from({ length: levels }, (_, index) => `calc(14px + ${(index + 1) * unit}ch)`)
            decoration = Decoration.line({ attributes: { class: 'cm-guided', style: `background-image: ${xs.map(() => 'linear-gradient(var(--indent-guide), var(--indent-guide))').join(', ')}; background-size: ${xs.map(() => '1.5px 100%').join(', ')}; background-position: ${xs.map(x => x + ' 0').join(', ')}` } })
            cache.set(levels, decoration)
          }
          builder.add(line.from, line.from, decoration)
        }
        position = line.to + 1
      }
    }
    return builder.finish()
  }
}, { decorations: plugin => plugin.decorations })

// ---- Change markers: lines added, changed or removed since the last commit ----
const setBase = StateEffect.define<string | null>()
const setChanges = StateEffect.define<RangeSet<GutterMarker>>()
class ChangeMarker extends GutterMarker {
  constructor(readonly kind: 'add' | 'mod' | 'del') { super() }
  eq(other: ChangeMarker) { return other.kind === this.kind }
  toDOM() { const node = document.createElement('div'); node.className = 'cm-change cm-change-' + this.kind; node.title = this.kind === 'add' ? 'Added since the last commit' : this.kind === 'mod' ? 'Changed since the last commit' : 'Lines removed here since the last commit'; return node }
}
const changeMarker = { add: new ChangeMarker('add'), mod: new ChangeMarker('mod'), del: new ChangeMarker('del') }
const baseText = StateField.define<Text | null>({
  create: () => null,
  update(value, transaction) {
    for (const effect of transaction.effects) if (effect.is(setBase)) return effect.value === null ? null : Text.of(effect.value.split('\n'))
    return value
  },
})
const changeMarks = StateField.define<RangeSet<GutterMarker>>({
  create: () => RangeSet.empty,
  update(value, transaction) {
    for (const effect of transaction.effects) if (effect.is(setChanges)) return effect.value
    if (transaction.effects.some(effect => effect.is(setBase)) && !transaction.state.field(baseText)) return RangeSet.empty
    return transaction.docChanged ? value.map(transaction.changes) : value
  },
})
function computeChanges(doc: Text, base: Text): RangeSet<GutterMarker> {
  const builder = new RangeSetBuilder<GutterMarker>()
  if (doc.length > 2_000_000 || base.length > 2_000_000) return builder.finish()
  for (const chunk of Chunk.build(base, doc, { scanLimit: 2000, timeout: 120 })) {
    if (chunk.fromB === chunk.toB) {
      const line = doc.lineAt(Math.min(chunk.fromB, doc.length))
      builder.add(line.from, line.from, changeMarker.del)
      continue
    }
    // Ranges in this document that were typed in (insertions) or otherwise changed.
    const inserted = chunk.changes.filter(change => change.fromA === change.toA).map(change => [chunk.fromB + change.fromB, chunk.fromB + change.toB] as const)
    const changed = chunk.changes.map(change => [chunk.fromB + change.fromB, chunk.fromB + change.toB] as const)
    const within = (position: number) => inserted.some(([from, to]) => position >= from && position < to)
    const first = doc.lineAt(chunk.fromB).number, last = doc.lineAt(Math.max(chunk.fromB, Math.min(doc.length, chunk.toB - 1))).number
    for (let number = first; number <= last; number++) {
      const line = doc.line(number)
      // A whole new line: its text and the line break before it were all inserted.
      const added = line.from > 0 && within(line.from - 1) && (line.length === 0 || (within(line.from) && within(line.to - 1)))
      const touched = changed.some(([from, to]) => from === to
        ? from >= line.from && from <= line.to
        : (from < line.to && to > line.from) || (from === line.to && doc.sliceString(from, from + 1) !== '\n') || (line.length === 0 && from === line.from && doc.sliceString(from, from + 1) !== '\n'))
      if (added) builder.add(line.from, line.from, changeMarker.add)
      else if (touched) builder.add(line.from, line.from, changeMarker.mod)
    }
  }
  return builder.finish()
}
const changeTracker = ViewPlugin.fromClass(class {
  timer: ReturnType<typeof setTimeout> | undefined
  constructor(readonly view: EditorView) { this.schedule(0) }
  update(update: ViewUpdate) {
    if (update.docChanged || update.transactions.some(transaction => transaction.effects.some(effect => effect.is(setBase)))) this.schedule(220)
  }
  schedule(delay: number) {
    clearTimeout(this.timer)
    this.timer = setTimeout(() => {
      const base = this.view.state.field(baseText, false)
      if (!base) return
      this.view.dispatch({ effects: setChanges.of(computeChanges(this.view.state.doc, base)) })
    }, delay)
  }
  destroy() { clearTimeout(this.timer) }
})
// Clicking a change marker offers to stage or revert that change (handled by the IDE).
const changeHandlers = new WeakMap<EditorView, (line: number, event: MouseEvent) => void>()
const changeGutter = [baseText, changeMarks, changeTracker, gutter({
  class: 'cm-gutter-changes', renderEmptyElements: true, markers: view => view.state.field(changeMarks, false) ?? RangeSet.empty,
  domEventHandlers: {
    mousedown: (view, line, event) => {
      let marked = false
      view.state.field(changeMarks, false)?.between(line.from, line.to, () => { marked = true })
      const handler = changeHandlers.get(view)
      if (!marked || !handler) return false
      event.preventDefault()
      handler(view.state.doc.lineAt(line.from).number, event as MouseEvent)
      return true
    },
  },
})]

// ---- Breakpoints and the paused line (debugger) ----
const setBreakpoints = StateEffect.define<{ line: number; kind?: 'condition' | 'log' }[]>()
const setDebugLine = StateEffect.define<number | null>()
class BreakpointMarker extends GutterMarker {
  constructor(readonly kind?: 'condition' | 'log') { super() }
  eq(other: BreakpointMarker) { return other.kind === this.kind }
  toDOM() {
    const node = document.createElement('div')
    node.className = 'cm-breakpoint' + (this.kind ? ' is-' + this.kind : '')
    node.title = this.kind === 'condition' ? 'Conditional breakpoint (right-click to edit)' : this.kind === 'log' ? 'Logpoint: prints a message and carries on (right-click to edit)' : 'Breakpoint (right-click for options)'
    return node
  }
}
const breakpointMarker = new BreakpointMarker()
const breakpointMarkers = { condition: new BreakpointMarker('condition'), log: new BreakpointMarker('log') }
const breakpointField = StateField.define<RangeSet<GutterMarker>>({
  create: () => RangeSet.empty,
  update(value, transaction) {
    value = value.map(transaction.changes)
    for (const effect of transaction.effects) if (effect.is(setBreakpoints)) {
      const doc = transaction.state.doc
      const builder = new RangeSetBuilder<GutterMarker>()
      const seen = new Set<number>()
      for (const { line, kind } of [...effect.value].filter(item => item.line >= 1 && item.line <= doc.lines).sort((a, b) => a.line - b.line)) {
        if (seen.has(line)) continue
        seen.add(line)
        builder.add(doc.line(line).from, doc.line(line).from, kind ? breakpointMarkers[kind] : breakpointMarker)
      }
      value = builder.finish()
    }
    return value
  },
})
export function breakpointLines(state: EditorState) {
  const lines: number[] = []
  state.field(breakpointField, false)?.between(0, state.doc.length, from => { lines.push(state.doc.lineAt(from).number) })
  return lines
}
const debugLine = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, transaction) {
    value = value.map(transaction.changes)
    for (const effect of transaction.effects) if (effect.is(setDebugLine)) {
      const line = effect.value
      value = line && line <= transaction.state.doc.lines ? Decoration.set([Decoration.line({ class: 'cm-debug-line' }).range(transaction.state.doc.line(line).from)]) : Decoration.none
    }
    return value
  },
  provide: field => EditorView.decorations.from(field),
})
function breakpointGutter(toggle: (line: number) => void, menu: (line: number, event: MouseEvent) => void) {
  return [breakpointField, debugLine, gutter({
    class: 'cm-breakpoints', renderEmptyElements: true,
    markers: view => view.state.field(breakpointField, false) ?? RangeSet.empty,
    initialSpacer: () => breakpointMarker,
    domEventHandlers: {
      mousedown: (view, line, event) => { if ((event as MouseEvent).button !== 0) return false; toggle(view.state.doc.lineAt(line.from).number); return true },
      contextmenu: (view, line, event) => { event.preventDefault(); menu(view.state.doc.lineAt(line.from).number, event as MouseEvent); return true },
    },
  })]
}

/** Marks a change copied in from the same file open in another pane. */
const synced = Annotation.define<boolean>()

/** The limits are for a large file rewritten from end to end: finding its smallest difference would freeze
 *  Still for minutes, and a coarser one does as well. */
const minimalChanges = (current: string, next: string) => textDiff(current, next, { scanLimit: 500, timeout: 200 }).map(change => ({ from: change.fromA, to: change.toA, insert: next.slice(change.fromB, change.toB) }))
/** Brings an editor up to `text` without a step in its undo history. */
const syncTo = (state: EditorState, text: string): TransactionSpec => ({ changes: minimalChanges(state.doc.toString(), normalize(text)), annotations: [synced.of(true), Transaction.addToHistory.of(false)] })
/** An outside change as transactions: first anything the editor hadn't caught up with, then the change
 *  as an undo step apart from the typing around it. Marked synced: the tab already has the text. */
function outsideTransactions(state: EditorState, { from, to }: OutsideChange) {
  const sync = state.update(syncTo(state, from))
  return [sync, sync.state.update({ changes: minimalChanges(sync.state.doc.toString(), normalize(to)), annotations: [synced.of(true), isolateHistory.of('full')] })]
}
/** Records an outside change for a tab no editor is showing, so it can be undone when the tab is back. */
export function rememberOutside(memory: EditorMemory, change: OutsideChange) {
  if (!memory.state) { memory.pending = [...(memory.pending ?? []), change]; return }
  for (const transaction of outsideTransactions(memory.state, change)) {
    memory.state = transaction.state
    memory.scroll = memory.scroll?.map(transaction.changes)
  }
}

// ---- Coverage: a thin bar beside lines the tests ran (green) and didn't (red) ----
const setCoverage = StateEffect.define<{ covered: number[]; missed: number[] } | null>()
class CoverageMarker extends GutterMarker {
  constructor(readonly covered: boolean) { super() }
  eq(other: CoverageMarker) { return other.covered === this.covered }
  toDOM() { const node = document.createElement('div'); node.className = this.covered ? 'cm-covered' : 'cm-missed'; node.title = this.covered ? 'Run by the tests' : 'Not run by the tests'; return node }
}
const coverageMarkers = { yes: new CoverageMarker(true), no: new CoverageMarker(false) }
const coverageField = StateField.define<RangeSet<GutterMarker>>({
  create: () => RangeSet.empty,
  update(value, transaction) {
    value = value.map(transaction.changes)
    for (const effect of transaction.effects) if (effect.is(setCoverage)) {
      const doc = transaction.state.doc
      const lines = new Map<number, boolean>()
      for (const line of effect.value?.covered ?? []) lines.set(line, true)
      for (const line of effect.value?.missed ?? []) lines.set(line, false)
      const builder = new RangeSetBuilder<GutterMarker>()
      for (const [line, covered] of [...lines].sort((a, b) => a[0] - b[0])) if (line >= 1 && line <= doc.lines) builder.add(doc.line(line).from, doc.line(line).from, covered ? coverageMarkers.yes : coverageMarkers.no)
      value = builder.finish()
    }
    return value
  },
})
const coverageGutter = [coverageField, EditorView.editorAttributes.compute([coverageField], state => (state.field(coverageField, false)?.size ? { class: 'has-coverage' } : {}) as Record<string, string>), gutter({ class: 'cm-coverage', renderEmptyElements: true, markers: view => view.state.field(coverageField, false) ?? RangeSet.empty })]

// ---- Tests: ▶ beside each test, ✓ or ✗ after a run ----
const setTests = StateEffect.define<{ line: number; id: string; status?: string }[]>()
class TestMarker extends GutterMarker {
  constructor(readonly id: string, readonly status: string) { super() }
  eq(other: TestMarker) { return other.id === this.id && other.status === this.status }
  toDOM() {
    const node = document.createElement('span')
    node.className = 'cm-test-marker is-' + (this.status || 'idle')
    node.textContent = this.status === 'passed' ? '✓' : this.status === 'failed' ? '✗' : this.status === 'skipped' ? '–' : '▶'
    node.title = (this.status ? this.status[0].toUpperCase() + this.status.slice(1) + ' · ' : '') + 'Run ' + this.id.split(/::|#/).at(-1)
    return node
  }
}
const testField = StateField.define<RangeSet<GutterMarker>>({
  create: () => RangeSet.empty,
  update(value, transaction) {
    value = value.map(transaction.changes)
    for (const effect of transaction.effects) if (effect.is(setTests)) {
      const doc = transaction.state.doc
      const builder = new RangeSetBuilder<GutterMarker>()
      for (const test of [...effect.value].sort((a, b) => a.line - b.line)) if (test.line <= doc.lines) builder.add(doc.line(test.line).from, doc.line(test.line).from, new TestMarker(test.id, test.status ?? ''))
      value = builder.finish()
    }
    return value
  },
})
function testGutter(run: (id: string) => void) {
  return [testField, EditorView.editorAttributes.compute([testField], state => (state.field(testField, false)?.size ? { class: 'has-tests' } : {}) as Record<string, string>), gutter({
    class: 'cm-tests', renderEmptyElements: true,
    markers: view => view.state.field(testField, false) ?? RangeSet.empty,
    domEventHandlers: {
      mousedown: (view, line) => {
        let id = ''
        view.state.field(testField, false)?.between(line.from, line.from, (_from, _to, marker) => { id = (marker as TestMarker).id })
        if (!id) return false
        run(id)
        return true
      },
    },
  })]
}

/** The whole file's syntax tree, read in short steps so typing and scrolling go on meanwhile. Null when the text
 *  changed or the file was closed before it was done, or when it takes too long. */
async function wholeTree(view: EditorView) {
  const { state } = view, end = Date.now() + 10_000
  for (;;) {
    const tree = ensureSyntaxTree(state, state.doc.length, 12)
    if (tree) {
      // What was read here also colours the code, sooner than CodeMirror would by itself.
      if (syntaxTree(view.state) !== tree) view.dispatch({})
      return tree
    }
    if (Date.now() > end) return null
    await new Promise(resolve => setTimeout(resolve))
    if (view.state.doc !== state.doc || !view.dom.isConnected) return null
  }
}

/** Lezer marks code it can't parse with error nodes; show them as syntax errors. */
async function syntaxErrors(view: EditorView): Promise<EditorDiagnostic[]> {
  // A partial tree ends with made-up errors where parsing stopped; report nothing until the whole
  // file is parsed (the linter runs again when the background parser finishes).
  const { state } = view, tree = await wholeTree(view)
  if (!tree) return []
  const found: EditorDiagnostic[] = []
  tree.iterate({
    enter: node => {
      if (found.length >= 60) return false
      if (!node.type.isError) return
      const from = node.from, to = Math.min(state.doc.length, Math.max(node.to, from + 1))
      const previous = found.at(-1)
      if (previous && from <= previous.to + 1) { previous.to = Math.max(previous.to, to); return }
      found.push({ from, to: Math.min(to, state.doc.lineAt(from).to) > from ? Math.min(to, state.doc.lineAt(from).to) : to, severity: 'error', message: 'Syntax error', source: 'parser' })
    },
  })
  return found
}

function setup(): Extension {
  return [
    highlightSpecialChars(), history(), dropCursor(), EditorState.allowMultipleSelections.of(true),
    indentOnInput(), highlighting(syntax), bracketMatching(), completionKeys, rectangularSelection(),
    crosshairCursor(), look, fadingScrollbars, remeasure, caretGuard, codeWidth,
    keymap.of([
      { key: 'F2', run: view => serverCommands.rename(view) || renameOccurrences(view) },
      { key: 'F12', run: view => { const handler = definitionHandlers.get(view); if (!handler) return false; handler(); return true } },
      ...defaultKeymap.filter(binding => binding.key !== 'Mod-Shift-k' && binding.key !== 'Mod-Enter'),
      { key: 'Mod-Shift-d', run: duplicateLine },
      // (On a Mac, Ctrl+H deletes and Cmd+H hides the app.)
      { win: 'Ctrl-h', linux: 'Ctrl-h', mac: 'Cmd-Alt-f', run: openReplace, scope: 'editor search-panel' },
      ...searchKeymap, ...historyKeymap, ...foldKeymap, ...lintKeymap, indentWithTab,
    ]),
  ]
}

/** The find panel with the keyboard in Replace, or in Find while there is nothing to look for yet. */
function openReplace(view: EditorView) {
  openSearchPanel(view)
  const field = (name: string) => view.dom.querySelector<HTMLInputElement>(`.cm-search [name="${name}"]`)
  // (Text that can only be read has no Replace.)
  if (field('search')?.value) { field('replace')?.focus(); field('replace')?.select() }
  return true
}

const definitionHandlers = new WeakMap<EditorView, () => void>()

/** Selects every use of the word under the caret, so typing renames them all in this file. */
export function renameOccurrences(view: EditorView) {
  const range = view.state.selection.main
  if (range.empty) {
    const word = view.state.wordAt(range.head)
    if (!word) return false
    view.dispatch({ selection: EditorSelection.single(word.from, word.to) })
  }
  return selectSelectionMatches(view)
}

function duplicateLine(view: EditorView) {
  const changes = view.state.selection.ranges.map(range => {
    const line = view.state.doc.lineAt(range.head)
    return { from: line.to, insert: '\n' + line.text }
  })
  view.dispatch({ changes, scrollIntoView: true, userEvent: 'input.copyline' })
  return true
}

const onCursor = (view: EditorView) => {
  const position = view.state.selection.main.head
  const line = view.state.doc.lineAt(position)
  return { line: line.number, column: position - line.from + 1, selected: Math.abs(view.state.selection.main.to - view.state.selection.main.from) }
}

export interface Cursor { line: number; column: number; selected?: number }
export type TokenKind = 'keyword' | 'string' | 'number' | 'type' | 'function' | 'variable' | 'property' | 'comment' | 'tag' | 'attribute' | 'operator' | 'plain'
export interface CodeToken { text: string; kind: TokenKind }
export interface CodeCapture { path: string; startLine: number; lines: CodeToken[][] }

// Same groups as the on-screen highlighter, but as names, so the code image can colour them itself.
const tokenNames = tagHighlighter([
  { tag: [tags.keyword, tags.operatorKeyword, tags.controlKeyword, tags.moduleKeyword, tags.definitionKeyword, tags.modifier, tags.self], class: 'keyword' },
  { tag: [tags.string, tags.special(tags.string), tags.regexp, tags.character], class: 'string' },
  { tag: [tags.number, tags.bool, tags.null, tags.atom, tags.constant(tags.variableName)], class: 'number' },
  { tag: [tags.className, tags.typeName, tags.annotation, tags.meta, tags.processingInstruction, tags.namespace], class: 'type' },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName), tags.function(tags.definition(tags.variableName)), tags.macroName], class: 'function' },
  { tag: [tags.variableName, tags.definition(tags.variableName)], class: 'variable' },
  { tag: [tags.propertyName, tags.definition(tags.propertyName)], class: 'property' },
  { tag: [tags.comment, tags.lineComment, tags.blockComment, tags.docComment], class: 'comment' },
  { tag: [tags.tagName], class: 'tag' },
  { tag: [tags.attributeName], class: 'attribute' },
  { tag: [tags.operator, tags.punctuation, tags.separator, tags.bracket], class: 'operator' },
])

/** The selected lines (whole lines) split into coloured tokens, or null when nothing is selected. */
export function captureSelection(state: EditorState, path: string): CodeCapture | null {
  let selection = state.selection.main
  if (selection.empty) {
    // Nothing selected: the whole file, if it fits on one image.
    if (state.doc.lines > 150) return null
    selection = EditorSelection.range(0, state.doc.length)
  }
  const first = state.doc.lineAt(selection.from)
  let last = state.doc.lineAt(selection.to)
  if (selection.to === last.from && last.number > first.number) last = state.doc.line(last.number - 1)
  const from = first.from, to = last.to
  if (to - from > 60000) return null
  const kinds: TokenKind[] = new Array(to - from).fill('plain')
  const tree = ensureSyntaxTree(state, to, 400) ?? syntaxTree(state)
  highlightTree(tree, tokenNames, (start, end, name) => {
    for (let index = Math.max(start, from); index < Math.min(end, to); index++) kinds[index - from] = name.split(' ')[0] as TokenKind
  }, from, to)
  const lines: CodeToken[][] = []
  for (let number = first.number; number <= last.number; number++) {
    const line = state.doc.line(number)
    const tokens: CodeToken[] = []
    for (let index = line.from; index < line.to; index++) {
      const char = state.doc.sliceString(index, index + 1)
      const kind = kinds[index - from]
      const previous = tokens.at(-1)
      if (previous && previous.kind === kind) previous.text += char
      else tokens.push({ text: char, kind })
    }
    lines.push(tokens)
  }
  return { path, startLine: first.number, lines }
}

export type EditorCommand = 'undo' | 'redo' | 'selectAll' | 'comment' | 'foldAll' | 'unfoldAll' | 'rename' | 'gotoLine' | 'selectNext' | 'find' | 'replace' | 'cut' | 'copy' | 'end' | 'lint' | 'definition' | 'references' | 'format' | 'server'
export interface CodeIssue { line: number; column: number; endLine?: number | null; endColumn?: number | null; severity: 'error' | 'warning' | 'info'; message: string }
export interface LiveIssue { line: number; column: number; severity: 'error' | 'warning' | 'info'; message: string; source: string }
export interface EditorHandle {
  focus: () => void; find: () => void; reveal: () => void; selection: () => string; jump: (line: number, column?: number, length?: number) => void; capture: () => CodeCapture | null
  command: (name: EditorCommand) => boolean; insert: (text: string) => void; word: () => { text: string; line: number } | null
  /** Replaces the text with `next` as a minimal, undoable change (the caret stays put). */
  replaceAll: (next: string) => void
  /** Scrolls so `fraction` (0–1) of the document is at the top of the view, without moving the caret. */
  scrollTo: (fraction: number) => void
  /** The language server's fixes for the caret's line (null when there's no server). */
  quickFixes: () => Promise<QuickFix[] | null>
  /** Refactorings for the selection: Still's own (extract variable or function) and the language server's. */
  refactors: () => Promise<{ title: string; run: () => void | Promise<void> }[]>
  /** One of Still's refactorings by name, for its shortcut. */
  refactor: (id: 'extract-variable' | 'extract-method' | 'inline-variable') => void
  /** Where the caret is on screen, for a menu beside it. */
  caretPoint: () => { x: number; y: number } | null
  text: () => string
  /** The file this editor changes; null when it only shows text (a diff, an old version). */
  file: string | null
  /** Makes a change that came from outside (the assistant) as one undo step of its own. */
  applyOutside: (change: OutsideChange) => void
  /** Takes the tab's new text at once, without an undo step. */
  follow: (text: string) => void
  /** Trims trailing spaces and/or ensures a final newline, in the editor (undoable); returns the new text. */
  tidy: (options: { trim: boolean; finalNewline: boolean }) => string | null
}
/** A tab's text before and after a change made outside the editor. */
export interface OutsideChange { from: string; to: string }
/** `pending`: outside changes to a file no editor has shown yet, for its first one to make undoable. */
export interface EditorMemory { state?: EditorState; top?: number; left?: number; scroll?: StateEffect<unknown>; pending?: OutsideChange[] }
interface Props {
  path: string
  text: string
  memory?: EditorMemory
  diff?: Diff
  initialLine?: number
  readOnly?: boolean
  options: EditorOptions
  diagnostics: Diagnostic[]
  /** `base`: the text this editor last had from its owner, so an edit made against older text can be told apart. */
  onEdit: (text: string, base: string) => void
  onCursor: (cursor: Cursor) => void
  onBlur?: () => void
  handle: (value: EditorHandle | null) => void
  /** The file as of the last commit; lines changed since then get a marker. */
  base?: string | null
  /** Checks the whole file (Python); when absent, the parser's syntax errors are shown. */
  check?: (text: string) => Promise<CodeIssue[]>
  onIssues?: (issues: LiveIssue[]) => void
  onContextMenu?: (event: React.MouseEvent) => void
  onDefinition?: () => void
  /** AI inline suggestions (ghost text); absent when the feature is off. */
  suggest?: Suggest
  breakpoints?: number[]
  /** Called with the new list when a breakpoint is toggled or edits move breakpoints. */
  onBreakpoints?: (lines: number[]) => void
  /** Breakpoints with a condition or a log message, by line. */
  breakpointKinds?: Record<number, 'condition' | 'log'>
  onBreakpointMenu?: (line: number, event: MouseEvent) => void
  /** A change marker in the gutter was clicked (stage or revert that change). */
  onChangeMarker?: (line: number, event: MouseEvent) => void
  /** Lines the last test run covered and missed (pytest-cov). */
  coverage?: { covered: number[]; missed: number[] } | null
  /** The line the debugger is paused on in this file. */
  debugLine?: number | null
  blame?: BlameLine[] | null
  blameMode?: 'off' | 'line' | 'all'
  tests?: { line: number; id: string; status?: string }[]
  onRunTest?: (id: string) => void
  /** Called when this editor gets focus (the split editor uses it to know which pane is current). */
  onFocus?: () => void
  /** Where the view is in the document (for the minimap): top and height as fractions of the whole. */
  onViewport?: (view: { top: number; height: number; lines: number; topLine: number }) => void
  /** The language server for this file, and the file's URI as the server knows it. */
  server?: Server | null
  serverUri?: string
}

function handleFor(editor: EditorView, path: string, lineLimit: () => number = () => 0): EditorHandle {
  const copy = () => {
    const text = editor.state.selection.ranges.map(range => editor.state.sliceDoc(range.from, range.to)).join('\n')
    if (text) void clipboard.write(text).catch(() => {})
    return text
  }
  return {
    command: name => {
      switch (name) {
        case 'undo': return undo(editor)
        case 'redo': return redo(editor)
        case 'selectAll': return selectAll(editor)
        case 'comment': return toggleComment(editor)
        case 'foldAll': return foldAll(editor)
        case 'unfoldAll': return unfoldAll(editor)
        case 'rename': return serverCommands.rename(editor) || renameOccurrences(editor)
        case 'definition': return serverCommands.definition(editor)
        case 'references': return serverCommands.references(editor)
        case 'format': return serverCommands.format(editor)
        case 'server': return serverCommands.active(editor)
        case 'gotoLine': return gotoLine(editor)
        case 'selectNext': return selectNextOccurrence(editor)
        case 'find': return openSearchPanel(editor)
        case 'replace': editor.focus(); return openReplace(editor)
        case 'end': return cursorDocEnd(editor)
        case 'lint': relint(editor); return true
        case 'copy': return Boolean(copy())
        case 'cut': {
          if (!copy() || editor.state.readOnly) return false
          editor.dispatch(editor.state.replaceSelection(''), { userEvent: 'delete.cut' })
          return true
        }
      }
    },
    text: () => editor.state.doc.toString(),
    file: editor.state.readOnly ? null : path,
    applyOutside: change => editor.dispatch(outsideTransactions(editor.state, change)),
    follow: next => editor.dispatch(syncTo(editor.state, next)),
    replaceAll: next => {
      const current = editor.state.doc.toString()
      if (current === next || editor.state.readOnly) return
      const changes = minimalChanges(current, next)
      editor.dispatch({ changes, userEvent: 'input.format' })
    },
    tidy: ({ trim, finalNewline }) => {
      if (editor.state.readOnly) return null
      const changes: { from: number; to?: number; insert?: string }[] = []
      const doc = editor.state.doc
      const heads = new Set(editor.state.selection.ranges.map(range => doc.lineAt(range.head).number))
      // Spaces at the end of a comment (or inside a multi-line string) are kept: they're text, not
      // code. A comment line that runs past the line guide is still trimmed.
      const limit = lineLimit()
      const tree = trim ? ensureSyntaxTree(editor.state, doc.length, 400) ?? syntaxTree(editor.state) : null
      const inText = (line: { from: number; to: number; length: number }) => {
        if (!tree || (limit > 0 && line.length > limit)) return false
        const node = tree.resolveInner(line.to, -1)
        if (/Comment|Docstring/.test(node.name)) return true
        return /String|Template/.test(node.name) && node.from < line.from && node.to > line.to
      }
      if (trim) for (let number = 1; number <= doc.lines; number++) {
        const line = doc.line(number)
        const match = /[ \t]+$/.exec(line.text)
        // Leave the line being typed on alone, so the caret doesn't jump back.
        // Including an empty line you just indented with Tab: its indent stays until you leave it.
        if (match && !heads.has(number) && !(match.index > 0 && inText(line))) changes.push({ from: line.from + match.index, to: line.to })
      }
      if (finalNewline && doc.length && doc.sliceString(doc.length - 1) !== '\n') changes.push({ from: doc.length, insert: '\n' })
      if (changes.length) editor.dispatch({ changes, userEvent: 'input.tidy' })
      return editor.state.doc.toString()
    },
    insert: text => { if (!editor.state.readOnly) editor.dispatch(editor.state.replaceSelection(text), { userEvent: 'input.paste', scrollIntoView: true }) },
    word: () => {
      const range = editor.state.selection.main
      const word = range.empty ? editor.state.wordAt(range.head) : range
      if (!word || word.from === word.to) return null
      return { text: editor.state.sliceDoc(word.from, word.to), line: editor.state.doc.lineAt(word.from).number }
    },
    capture: () => captureSelection(editor.state, path),
    focus: () => editor.focus(),
    find: () => { editor.focus(); openSearchPanel(editor) },
    selection: () => { const range = editor.state.selection.main; return range.empty ? '' : editor.state.sliceDoc(range.from, range.to) },
    reveal: () => editor.dispatch({ effects: EditorView.scrollIntoView(editor.state.selection.main.head, { y: 'center' }) }),
    quickFixes: () => quickFixes(editor),
    refactors: async () => {
      const language = mode(path)?.name ?? ''
      const own = builtInRefactors(editor, language, notifyRefactor)
      let server: QuickFix[] = []
      try { server = (await quickFixes(editor, true)) ?? [] } catch { server = [] }
      // The server's own extract-to-variable wins over Still's when it offers one.
      const serverExtracts = server.some(item => /extract.*(constant|variable|local)/i.test(item.title))
      return [...own.filter(item => !(serverExtracts && item.id === 'extract-variable')), ...server]
    },
    refactor: id => runRefactor(editor, mode(path)?.name ?? '', id, notifyRefactor),
    caretPoint: () => { const box = editor.coordsAtPos(editor.state.selection.main.head); return box ? { x: box.left, y: box.bottom + 4 } : null },
    scrollTo: fraction => { const scroller = editor.scrollDOM; scroller.scrollTop = fraction * (scroller.scrollHeight - scroller.clientHeight) },
    jump: (line, column = 1, length = 0) => {
      const row = editor.state.doc.line(Math.max(1, Math.min(line, editor.state.doc.lines)))
      const anchor = Math.min(row.to, row.from + Math.max(0, column - 1))
      editor.dispatch({ selection: { anchor, head: Math.min(row.to, anchor + length) }, effects: EditorView.scrollIntoView(anchor, { y: 'center' }) })
      editor.focus()
    },
  }
}

async function runChecks(view: EditorView, props: Props): Promise<EditorDiagnostic[]> {
  const state = view.state
  const doc = state.doc
  const position = (line: number, column: number) => {
    const row = doc.line(Math.max(1, Math.min(line, doc.lines)))
    return Math.min(row.to, row.from + Math.max(0, column - 1))
  }
  const found: EditorDiagnostic[] = props.diagnostics.filter(item => item.path === props.path).map(item => {
    const from = position(item.line, item.column)
    const word = state.wordAt(from)
    return { from, to: word && word.from === from ? word.to : Math.min(doc.lineAt(from).to, from + 1), severity: item.severity, message: item.message, source: 'compiler' }
  })
  const fromServer = props.options.errors !== false ? serverDiagnostics(view) : null
  if (fromServer) found.push(...fromServer)
  // Still's own checks; where the server already reports a problem at the same spot, its message wins.
  const add = (item: EditorDiagnostic) => { if (!fromServer?.some(other => other.from === item.from)) found.push(item) }
  if (props.options.errors !== false) {
    if (props.check) {
      try {
        const issues = await props.check(doc.toString())
        for (const issue of issues) {
          const from = position(issue.line, issue.column)
          let to = issue.endLine && issue.endColumn ? position(issue.endLine, issue.endColumn) : from
          if (to <= from) { const word = state.wordAt(from); to = word && word.from <= from && word.to > from ? word.to : Math.min(doc.lineAt(from).to, from + 1) }
          if (to <= from) to = Math.min(doc.length, from + 1)
          add({ from, to, severity: issue.severity, message: issue.message, source: 'python' })
        }
      } catch { /* the checker is optional */ }
    } else if (!fromServer) found.push(...await syntaxErrors(view))
  }
  if (view.state.doc === doc) props.onIssues?.(found.map(item => {
    const line = doc.lineAt(item.from)
    return { line: line.number, column: item.from - line.from + 1, severity: item.severity === 'hint' ? 'info' : item.severity, message: item.message, source: item.source ?? '' }
  }))
  return found
}

export default function Editor(props: Props) {
  const host = useRef<HTMLDivElement>(null)
  const view = useRef<EditorView | null>(null)
  const callbacks = useRef(props)
  callbacks.current = props
  const split = Boolean(props.diff) && props.options.layout === 'split'
  // The text this editor last reported; a different `text` prop came from elsewhere (the other pane).
  const emitted = useRef<string | null>(null)
  // Which server the editor is plugged into, so it is only swapped when that changes.
  const serverKey = useRef('')

  useLayoutEffect(() => {
    const current = callbacks.current
    if (!host.current) return
    const source = normalize(current.diff?.after ?? current.text)
    // A new file (or a restored state) forgets the last file's text: until the text effect below
    // catches up, an edit's base is this file's text (see onEdit).
    emitted.current = null
    const listener = EditorView.updateListener.of(update => {
      if (update.docChanged && !current.diff && !update.transactions.every(transaction => transaction.annotation(synced))) {
        const text = update.state.doc.toString()
        // The base is read before it's replaced: the text this edit was made on.
        const base = emitted.current ?? callbacks.current.text
        emitted.current = text
        callbacks.current.onEdit(text, base)
      }
      // Edits above a breakpoint move it; tell the owner where it went.
      if (update.docChanged && update.startState.field(breakpointField, false)?.size) {
        const before = breakpointLines(update.startState).join(), after = breakpointLines(update.state)
        if (before !== after.join()) callbacks.current.onBreakpoints?.(after)
      }
      if (update.focusChanged && update.view.hasFocus) callbacks.current.onFocus?.()
      if (update.selectionSet || update.docChanged || (update.focusChanged && update.view.hasFocus)) callbacks.current.onCursor(onCursor(update.view))
      if (update.focusChanged && !update.view.hasFocus) callbacks.current.onBlur?.()
    })
    const base = [setup(), configuration.of(configure(current.options, current.path)), lintGutter(),
      EditorView.contentAttributes.of({ 'aria-label': current.diff ? 'File diff' : current.path, spellcheck: 'false', autocorrect: 'off', autocapitalize: 'off' })]
    serverKey.current = (current.server?.id ?? '') + '|' + (current.serverUri ?? '') + '|' + (current.options.inlayHints !== false)
    const live = current.diff ? [] : [
      serverSlot.of(serverFor(current)),
      breakpointGutter(line => {
        const lines = view.current ? breakpointLines(view.current.state) : []
        callbacks.current.onBreakpoints?.(lines.includes(line) ? lines.filter(item => item !== line) : [...lines, line])
      }, (line, event) => callbacks.current.onBreakpointMenu?.(line, event)),
      testGutter(id => callbacks.current.onRunTest?.(id)),
      coverageGutter,
      changeGutter,
      gitLines,
      inlineSuggestions(() => callbacks.current.suggest),
      linter(view => runChecks(view, callbacks.current), { delay: 650, needsRefresh }),
      // Alt+click adds a cursor; Ctrl/Cmd+click goes to the definition, as in other editors.
      EditorView.clickAddsSelectionRange.of(event => event.altKey),
      EditorView.domEventHandlers({
        mousedown: (event, view) => {
          if (event.button !== 0 || !(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) return false
          const position = view.posAtCoords({ x: event.clientX, y: event.clientY })
          if (position === null) return false
          event.preventDefault()
          view.dispatch({ selection: { anchor: position } })
          callbacks.current.onDefinition?.()
          return true
        },
      }),
    ]
    const readOnly = [EditorState.readOnly.of(true), EditorView.editable.of(false)]

    if (current.diff && split) {
      const merge = new MergeView({
        parent: host.current, collapseUnchanged: { margin: 4, minSize: 6 }, gutter: true, highlightChanges: true,
        a: { doc: normalize(current.diff.before), extensions: [...base, ...readOnly] },
        b: { doc: source, extensions: [...base, ...readOnly, listener] },
      })
      view.current = merge.b
      current.onCursor(onCursor(merge.b))
      current.handle(handleFor(merge.b, current.path))
      return () => { merge.destroy(); view.current = null; callbacks.current.handle(null) }
    }

    const extensions: Extension[] = [...base, ...live, listener]
    if (current.diff) extensions.push(...readOnly, unifiedMergeView({ original: normalize(current.diff.before), mergeControls: false, gutter: true }))
    else if (current.readOnly) extensions.push(...readOnly)
    const line = current.initialLine ?? 1
    const initialPosition = source.split('\n').slice(0, line - 1).reduce((sum, item) => sum + item.length + 1, 0)
    const memory = current.memory
    const selection = { anchor: Math.min(initialPosition, source.length) }
    const freshState = () => {
      if (!memory?.pending) return EditorState.create({ doc: source, extensions, selection })
      // Changed by the assistant before it was first shown: start from the earlier text, so undo works.
      let state = EditorState.create({ doc: normalize(memory.pending[0].from), extensions })
      for (const change of memory.pending) for (const transaction of outsideTransactions(state, change)) state = transaction.state
      memory.pending = undefined
      state = state.update(syncTo(state, source)).state
      return state.update({ selection }).state
    }
    const editor = new EditorView({
      parent: host.current,
      state: memory?.state ?? freshState(),
      // Come back to the exact line that was at the top, not to the caret (or the end of the file).
      scrollTo: memory?.state ? memory.scroll : undefined,
    })
    if (memory?.state) {
      // Restored states keep their old configuration; bring it up to date, without scrolling.
      editor.dispatch({ effects: [configuration.reconfigure(configure(current.options, current.path)), serverSlot.reconfigure(serverFor(current)),
        ...(memory.scroll ? [memory.scroll] : [])] })
      if (!memory.scroll) {
        const top = memory.top ?? 0, left = memory.left ?? 0
        editor.scrollDOM.scrollTop = top
        editor.scrollDOM.scrollLeft = left
        // The first measure can clamp the position while line heights are still estimates.
        requestAnimationFrame(() => { if (view.current === editor) { editor.scrollDOM.scrollTop = top; editor.scrollDOM.scrollLeft = left } })
      }
    } else if (line > 1) {
      editor.dispatch({ effects: EditorView.scrollIntoView(initialPosition, { y: 'center' }) })
    }
    view.current = editor
    definitionHandlers.set(editor, () => callbacks.current.onDefinition?.())
    changeHandlers.set(editor, (line, event) => callbacks.current.onChangeMarker?.(line, event))
    let frame = 0
    // Remember where the file was scrolled to as it happens, so switching tabs never reads a
    // position from a pane that is already being torn down.
    let settled = false
    requestAnimationFrame(() => requestAnimationFrame(() => { settled = true }))
    const remember = () => {
      if (!memory || !settled || view.current !== editor) return
      memory.top = editor.scrollDOM.scrollTop
      memory.left = editor.scrollDOM.scrollLeft
      memory.scroll = editor.scrollSnapshot()
    }
    const report = () => {
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(() => {
        const scroller = editor.scrollDOM
        const total = Math.max(1, scroller.scrollHeight)
        const offset = Math.max(0, scroller.getBoundingClientRect().top - editor.documentTop)
        const topLine = editor.state.doc.lineAt(editor.lineBlockAtHeight(offset + 2).from).number
        callbacks.current.onViewport?.({ top: scroller.scrollTop / total, height: scroller.clientHeight / total, lines: editor.state.doc.lines, topLine })
      })
    }
    editor.scrollDOM.addEventListener('scroll', report, { passive: true })
    editor.scrollDOM.addEventListener('scroll', remember, { passive: true })
    const resized = new ResizeObserver(report)
    resized.observe(editor.scrollDOM)
    report()
    current.onCursor(onCursor(editor))
    current.handle(handleFor(editor, current.path, () => callbacks.current.options.rulers?.[0] ?? 0))
    return () => {
      cancelAnimationFrame(frame)
      resized.disconnect()
      editor.scrollDOM.removeEventListener('scroll', report)
      editor.scrollDOM.removeEventListener('scroll', remember)
      if (memory) memory.state = editor.state
      editor.destroy()
      view.current = null
      callbacks.current.handle(null)
    }
  }, [props.path, props.diff, props.memory, split])

  // The server starts after the editor opens (and may stop or restart); plug it in when it does.
  useEffect(() => {
    const editor = view.current
    const key = (props.server?.id ?? '') + '|' + (props.serverUri ?? '') + '|' + (props.options.inlayHints !== false)
    if (!editor || props.diff || serverKey.current === key) return
    serverKey.current = key
    editor.dispatch({ effects: serverSlot.reconfigure(serverFor(callbacks.current)) })
  }, [props.server, props.serverUri, props.options.inlayHints])

  // Keep in step with the text when it changes elsewhere: the same file in the other pane,
  // or a restored editor state that is older than the file.
  useEffect(() => {
    const editor = view.current
    if (!editor || props.diff || props.text === emitted.current) return
    // Remember it as the text in step, so the same text coming back later (a stash brought back,
    // an undo elsewhere) is applied rather than mistaken for this editor's own last edit.
    emitted.current = props.text
    if (normalize(props.text) === editor.state.doc.toString()) return
    editor.dispatch(syncTo(editor.state, props.text))
  }, [props.text, props.diff, props.path])

  const options = props.options
  const [keysReady, setKeysReady] = useState(false)
  useEffect(() => {
    const { keys } = options
    if (!keys || keys === 'default' || otherKeys[keys]) return
    let live = true
    void loadKeys(keys).then(() => { if (live) setKeysReady(true) }).catch(() => {})
    return () => { live = false; setKeysReady(false) }
  }, [options.keys])
  useEffect(() => {
    view.current?.dispatch({ effects: configuration.reconfigure(configure(props.options, props.path)) })
  }, [options.wrap, options.lineNumbers, options.highlightLine, options.tabSize, options.autocomplete, options.occurrences, options.whitespace,
    options.indentGuides, options.closeBrackets, options.scrollPastEnd, options.cursorBlink, options.folding, options.blameColumn, options.constructors, options.sticky, options.docTemplates, options.fStrings, options.continueComments, options.spellCheck, (options.rulers ?? []).join(), options.centerCaret, options.keys, keysReady])

  useEffect(() => {
    const editor = view.current
    if (!editor || props.diff) return
    editor.dispatch({ effects: setBase.of(props.options.changes === false ? null : props.base ?? null) })
  }, [props.base, props.diff, props.path, options.changes])

  useEffect(() => {
    const editor = view.current
    if (!editor || props.diff) return
    editor.dispatch({ effects: setBlame.of(props.blame && props.blameMode && props.blameMode !== 'off' ? { lines: props.blame, mode: props.blameMode } : null) })
  }, [props.blame, props.blameMode, props.diff, props.path])

  const testKey = (props.tests ?? []).map(test => test.line + test.id + (test.status ?? '')).join('|')
  useEffect(() => {
    const editor = view.current
    if (!editor || props.diff) return
    editor.dispatch({ effects: setTests.of(props.tests ?? []) })
  }, [testKey, props.diff, props.path])

  const coverageKey = props.coverage ? props.coverage.covered.length + ':' + props.coverage.missed.join(',') : ''
  useEffect(() => {
    const editor = view.current
    if (!editor || props.diff) return
    editor.dispatch({ effects: setCoverage.of(props.coverage ?? null) })
  }, [coverageKey, props.diff, props.path])

  const breakKey = (props.breakpoints ?? []).map(line => line + (props.breakpointKinds?.[line] ?? '')).join(',')
  useEffect(() => {
    const editor = view.current
    if (!editor || props.diff) return
    editor.dispatch({ effects: setBreakpoints.of((props.breakpoints ?? []).map(line => ({ line, kind: props.breakpointKinds?.[line] }))) })
  }, [breakKey, props.diff, props.path])
  useEffect(() => {
    const editor = view.current
    if (!editor || props.diff) return
    const line = props.debugLine ?? null
    editor.dispatch({ effects: [setDebugLine.of(line), ...(line && line <= editor.state.doc.lines ? [EditorView.scrollIntoView(editor.state.doc.line(line).from, { y: 'center' })] : [])] })
  }, [props.debugLine, props.diff, props.path])

  // Compiler results and the error setting feed the same checker; re-run it when they change.
  useEffect(() => { if (view.current && !props.diff) relint(view.current) }, [props.diagnostics, props.diff, props.path, options.errors])

  return <div className={'editor-host' + (split ? ' split-diff' : '')} ref={host} onContextMenu={event => {
    const editor = view.current
    // A gutter that has its own menu (breakpoints) has already handled the click.
    if (!editor || !props.onContextMenu || event.defaultPrevented) return
    const target = event.target as Element
    // Beside the text the click means the line, not the nearest word: every gutter has the breakpoints' menu.
    if (target.closest('.cm-gutters')) {
      event.preventDefault()
      if (!props.diff && !props.readOnly && !target.closest('.cm-breakpoints')) props.onBreakpointMenu?.(editor.state.doc.lineAt(editor.lineBlockAtHeight(event.clientY - editor.documentTop).from).number, event.nativeEvent)
      return
    }
    if (!target.closest('.cm-content')) return
    event.preventDefault()
    // Right-clicking outside the selection moves the caret there first.
    const position = editor.posAtCoords({ x: event.clientX, y: event.clientY })
    if (position !== null && !editor.state.selection.ranges.some(range => position >= range.from && position <= range.to)) editor.dispatch({ selection: { anchor: position } })
    editor.focus()
    props.onContextMenu(event)
  }} />
}

/** A small editor for one notebook cell: the language, Still's look and suggestions, wrapping,
 *  and keys of its own (Shift+Enter to run, and so on). */
export function cellExtensions(path: string, onChange: (text: string) => void, keys: { key: string; run: (view: EditorView) => boolean }[], onFocus?: () => void): Extension[] {
  return [
    Prec.highest(keymap.of(keys)), setup(), mode(path)?.load() ?? [], completionFor(path, true), EditorView.lineWrapping,
    indentUnit.of('    '), EditorState.tabSize.of(4),
    EditorView.updateListener.of(update => {
      if (update.docChanged) onChange(update.state.doc.toString())
      if (update.focusChanged && update.view.hasFocus) onFocus?.()
    }),
    EditorView.contentAttributes.of({ spellcheck: 'false', autocorrect: 'off', autocapitalize: 'off' }),
  ]
}

/** Coloured runs per line for the minimap: [line index, start column, end column, token class]. */
export function minimapTokens(code: string, path: string, maxLines = 6000): [number, number, number, string][] {
  const runs: [number, number, number, string][] = []
  const text = code.split('\n').slice(0, maxLines).join('\n')
  const found = mode(path)
  const loaded = found?.load()
  const parser = loaded instanceof LanguageSupport ? loaded.language.parser : loaded instanceof Language ? loaded.parser : null
  let line = 0, column = 0
  const push = (piece: string, cls: string) => {
    // Runs of non-space characters only; spaces stay empty, as in other editors' minimaps.
    for (const match of piece.matchAll(/\S+/g)) runs.push([line, column + (match.index ?? 0), column + (match.index ?? 0) + match[0].length, cls])
    column += piece.length
  }
  if (!parser) {
    for (const row of text.split('\n')) { push(row, ''); line++; column = 0 }
    return runs
  }
  highlightCode(text, parser.parse(text), tokenNames, (piece, classes) => push(piece, classes.split(' ')[0] ?? ''), () => { line++; column = 0 })
  return runs
}

/** Highlighted HTML for a code block (used by the Markdown preview). Unknown languages come back escaped and plain.
 *  `columns` leaves out the rest of longer lines, without changing how anything is coloured. */
export function highlightToHtml(code: string, languageName: string, columns = Infinity) {
  const escape = (text: string) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  const alias: Record<string, string> = { python: 'py', py: 'py', js: 'js', javascript: 'js', ts: 'ts', typescript: 'ts', tsx: 'tsx', jsx: 'jsx', java: 'java', json: 'json', html: 'html', css: 'css', rust: 'rs', rs: 'rs', go: 'go', c: 'c', cpp: 'cpp', 'c++': 'cpp', sh: 'sh', bash: 'sh', shell: 'sh', zsh: 'sh', yaml: 'yml', yml: 'yml', toml: 'toml', sql: 'sql', xml: 'xml', kotlin: 'kt', ruby: 'rb', powershell: 'ps1', md: 'md', markdown: 'md' }
  const found = mode('x.' + (alias[languageName.toLowerCase()] ?? languageName.toLowerCase()))
  const plain = () => escape(columns === Infinity ? code : code.split('\n').map(line => line.slice(0, columns)).join('\n'))
  if (!found) return plain()
  const loaded = found.load()
  const parser = loaded instanceof LanguageSupport ? loaded.language.parser : loaded instanceof Language ? loaded.parser : null
  if (!parser) return plain()
  let html = '', column = 0
  highlightCode(code, parser.parse(code), tokenNames, (piece, classes) => {
    const text = piece.slice(0, Math.max(0, columns - column))
    column += piece.length
    if (!text) return
    html += classes ? `<span class="tok-${classes.split(' ')[0]}">${escape(text)}</span>` : escape(text)
  }, () => { html += '\n'; column = 0 })
  return html
}
