// Copyright 2026 The Fuchsia Authors
//
// Licensed under a BSD-style license <LICENSE-BSD>, Apache License, Version 2.0
// <LICENSE-APACHE or https://www.apache.org/licenses/LICENSE-2.0>, or the MIT
// license <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your option.
// This file may not be copied, modified, or distributed except according to
// those terms.

import { EditorState, RangeSetBuilder, StateField } from "@codemirror/state";
import {
  Decoration,
  EditorView,
  drawSelection,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import {
  HighlightStyle,
  StreamLanguage,
  bracketMatching,
  indentOnInput,
  syntaxHighlighting,
} from "@codemirror/language";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { autocompletion } from "@codemirror/autocomplete";
import { setDiagnostics, lintGutter } from "@codemirror/lint";
import { tags as t } from "@lezer/highlight";

export { setDiagnostics };

const LEAN_KEYWORDS = new Set([
  "theorem", "lemma", "def", "example", "axiom", "structure", "inductive",
  "where", "by", "exact", "rfl", "simp", "decide", "induction", "cases",
  "with", "have", "let", "in", "fun", "match", "if", "then", "else",
  "import", "open", "namespace", "section", "end", "variable", "universe",
  "module", "prelude", "public", "intro", "intros", "refine", "apply", "rw",
  "Prop", "Type", "Sort", "Nat", "Int", "Bool", "List", "Option", "true", "false",
]);

const LEAN_ALERT = new Set(["sorry", "admit"]);

export const leanLanguage = StreamLanguage.define({
  startState() {
    return { blockComment: 0 };
  },
  token(stream, state) {
    if (state.blockComment > 0) {
      while (!stream.eol()) {
        if (stream.match("/-")) {
          state.blockComment++;
        } else if (stream.match("-/")) {
          state.blockComment--;
          if (state.blockComment === 0) break;
        } else {
          stream.next();
        }
      }
      return "comment";
    }
    if (stream.eatSpace()) return null;
    if (stream.match("--")) {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.match("/-")) {
      state.blockComment++;
      return "comment";
    }
    if (stream.match(/^#[a-zA-Z_][a-zA-Z0-9_]*/)) {
      return "meta";
    }
    if (stream.match(/^"(?:[^"\\]|\\.)*"/)) {
      return "string";
    }
    if (stream.match(/^[0-9]+/)) {
      return "number";
    }
    if (stream.match(/^[a-zA-Z_'][a-zA-Z0-9_'.]*/)) {
      const w = stream.current();
      if (LEAN_ALERT.has(w)) return "invalid";
      if (LEAN_KEYWORDS.has(w)) return "keyword";
      if (/^[A-Z]/.test(w)) return "typeName";
      return "variableName";
    }
    if (stream.match(/^(?:→|←|↔|≤|≥|≠|∀|∃|∧|∨|¬|λ|⟨|⟩|:=|=>|->|<-|<->)/)) {
      return "operator";
    }
    stream.next();
    return null;
  },
});

const RUST_KEYWORDS = new Set([
  "pub", "fn", "let", "mut", "const", "static", "struct", "enum", "trait",
  "impl", "for", "while", "loop", "if", "else", "match", "return", "use",
  "mod", "as", "in", "where", "type", "self", "Self", "true", "false",
  "requires", "safety_requires", "ensures", "modifies", "after_expiry",
  "may_panic", "may_abort", "may_diverge", "may_unwind", "math", "old",
]);

const RUST_UNSAFE = new Set(["unsafe"]);

export const rustAnnealLanguage = StreamLanguage.define({
  startState() {
    return { blockComment: 0 };
  },
  token(stream, state) {
    if (state.blockComment > 0) {
      while (!stream.eol()) {
        if (stream.match("/*")) state.blockComment++;
        else if (stream.match("*/")) {
          state.blockComment--;
          if (state.blockComment === 0) break;
        } else stream.next();
      }
      return "comment";
    }
    if (stream.eatSpace()) return null;
    if (stream.match("///")) {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.match("//")) {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.match("/*")) {
      state.blockComment++;
      return "comment";
    }
    if (stream.match(/^#!?\[/)) {
      return "meta";
    }
    if (stream.match(/^"(?:[^"\\]|\\.)*"/)) {
      return "string";
    }
    if (stream.match(/^(?:0x[0-9a-fA-F_]+|[0-9][0-9_]*)(?:u8|u16|u32|u64|u128|usize|i8|i16|i32|i64|i128|isize)?/)) {
      return "number";
    }
    if (stream.match(/^[a-zA-Z_][a-zA-Z0-9_]*!/)) {
      return "meta";
    }
    if (stream.match(/^[a-zA-Z_][a-zA-Z0-9_]*/)) {
      const w = stream.current();
      if (RUST_UNSAFE.has(w)) return "invalid";
      if (RUST_KEYWORDS.has(w)) return "keyword";
      if (/^(?:u8|u16|u32|u64|u128|usize|i8|i16|i32|i64|i128|isize|bool|char|Option|Result|Some|None)$/.test(w)) {
        return "typeName";
      }
      if (/^[A-Z]/.test(w)) return "typeName";
      return "variableName";
    }
    if (stream.match(/^(?:==|!=|<=|>=|<==>|==>|&&|\|\||->|=>|::)/)) {
      return "operator";
    }
    stream.next();
    return null;
  },
});

const UNICODE_ABBREVS = [
  ["\\to", "→"], ["\\r", "→"], ["\\->", "→"],
  ["\\from", "←"], ["\\l", "←"],
  ["\\iff", "↔"], ["\\lr", "↔"],
  ["\\le", "≤"], ["\\<=", "≤"],
  ["\\ge", "≥"], ["\\>=", "≥"],
  ["\\ne", "≠"], ["\\!=", "≠"],
  ["\\forall", "∀"], ["\\all", "∀"],
  ["\\exists", "∃"], ["\\ex", "∃"],
  ["\\and", "∧"], ["\\or", "∨"], ["\\not", "¬"], ["\\neg", "¬"],
  ["\\fun", "λ"], ["\\lam", "λ"],
  ["\\la", "⟨"], ["\\<", "⟨"], ["\\ra", "⟩"], ["\\>", "⟩"],
  ["\\N", "ℕ"], ["\\nat", "ℕ"], ["\\Z", "ℤ"], ["\\int", "ℤ"],
  ["\\in", "∈"], ["\\notin", "∉"], ["\\sub", "⊆"],
  ["\\times", "×"], ["\\cdot", "·"], ["\\circ", "∘"],
  ["\\alpha", "α"], ["\\beta", "β"], ["\\gamma", "γ"], ["\\delta", "δ"],
  ["\\sigma", "σ"], ["\\tau", "τ"], ["\\phi", "φ"], ["\\psi", "ψ"],
  ["\\top", "⊤"], ["\\bot", "⊥"], ["\\vdash", "⊢"], ["\\equiv", "≡"],
];

function leanUnicodeCompletions(context) {
  const match = context.matchBefore(/\\[a-zA-Z<>=!-]*/);
  if (!match || (match.from === match.to && !context.explicit)) return null;
  return {
    from: match.from,
    options: UNICODE_ABBREVS.map(([abbr, sym]) => ({
      label: abbr,
      detail: sym,
      apply: sym,
    })),
  };
}

/**
 * Convert a 1-based Unicode scalar column (as emitted by `anneal-spec-lower`'s
 * `SrcSpan`) on `lineText` into a 0-based UTF-16 code-unit offset for CM6.
 */
export function scalarColToUtf16(lineText, col1Based) {
  let scalars = 0;
  let utf16 = 0;
  const target = Math.max(0, Number(col1Based || 1) - 1);
  for (const ch of String(lineText || "")) {
    if (scalars >= target) break;
    scalars++;
    utf16 += ch.length;
  }
  return utf16;
}

// Monograph ink syntax palette on paper (#faf9f6 / #ffffff)
const monographHighlight = HighlightStyle.define([
  { tag: t.keyword, color: "#111111", fontWeight: "700" },
  { tag: t.comment, color: "#5c5a54", fontStyle: "italic" },
  { tag: t.typeName, color: "#2b4c7e" },
  { tag: t.meta, color: "#2b4c7e", fontWeight: "600" },
  { tag: t.string, color: "#6b3a1f" },
  { tag: t.number, color: "#6b3a1f" },
  { tag: t.operator, color: "#2b4c7e" },
  { tag: t.invalid, color: "#9e2a1c", fontWeight: "700", textDecoration: "underline" },
]);

const monographTheme = EditorView.theme({
  "&": {
    backgroundColor: "#faf9f6",
    color: "#111111",
    fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
    fontSize: "0.84rem",
    lineHeight: "1.58",
  },
  ".cm-content": {
    caretColor: "#111111",
    padding: "0.5rem 0",
  },
  ".cm-gutters": {
    backgroundColor: "#f4f2ec",
    color: "rgba(17, 17, 17, 0.48)",
    borderRight: "1px solid rgba(17, 17, 17, 0.16)",
    fontVariantNumeric: "tabular-nums",
  },
  ".cm-activeLine": {
    backgroundColor: "rgba(17, 17, 17, 0.03)",
  },
  ".cm-activeLineGutter": {
    backgroundColor: "rgba(17, 17, 17, 0.06)",
    color: "#111111",
  },
  ".cm-locked-line": {
    backgroundColor: "rgba(17, 17, 17, 0.05)",
    color: "rgba(17, 17, 17, 0.68)",
  },
  "&.cm-focused": {
    outline: "2px solid #2b4c7e",
    outlineOffset: "-2px",
  },
});

const lockedLineDeco = Decoration.line({ class: "cm-locked-line" });

function makeLockedDecoField(preambleLines, epilogueLines) {
  return StateField.define({
    create(state) {
      return buildLockedDecos(state.doc, preambleLines, epilogueLines);
    },
    update(decos, tr) {
      if (!tr.docChanged) return decos;
      return buildLockedDecos(tr.state.doc, preambleLines, epilogueLines);
    },
    provide: (f) => EditorView.decorations.from(f),
  });
}

function buildLockedDecos(doc, preambleLines, epilogueLines) {
  const builder = new RangeSetBuilder();
  const total = doc.lines;
  for (let i = 1; i <= total; i++) {
    const inPre = preambleLines > 0 && i <= preambleLines;
    const inEpi = epilogueLines > 0 && i > total - epilogueLines;
    if (inPre || inEpi) {
      builder.add(doc.line(i).from, doc.line(i).from, lockedLineDeco);
    }
  }
  return builder.finish();
}

/**
 * Create a CM6 transaction filter + line decoration extension locking
 * specific prefix/suffix character spans (e.g., locked Rust signature + body).
 */
export function createLockedRangeFilter({
  lockedPrefixLen = 0,
  lockedSuffixLen = 0,
  onBlocked = null,
}) {
  return EditorState.transactionFilter.of((tr) => {
    if (!tr.docChanged) return tr;
    const docLen = tr.startState.doc.length;
    const lockStartEnd = lockedPrefixLen;
    const lockEndStart = docLen - lockedSuffixLen;
    let blocked = false;
    tr.changes.iterChangedRanges((fromA, toA) => {
      if (fromA < lockStartEnd || toA > lockEndStart) {
        blocked = true;
      }
    });
    if (blocked) {
      if (onBlocked) onBlocked();
      return [];
    }
    return tr;
  });
}

export function createLeanEditor({
  parent,
  lockedPreamble = "",
  editableBody = "",
  lockedEpilogue = "",
  onRun,
  onChange,
  onEscape,
  onLockedEdit,
}) {
  const preText = lockedPreamble ? `${lockedPreamble}\n` : "";
  const epiText = lockedEpilogue ? `\n${lockedEpilogue.replace(/^\n+/, "")}` : "";
  const preLines = preText ? preText.split("\n").length - 1 : 0;
  const epiLines = epiText ? epiText.trimEnd().split("\n").length : 0;
  const initialDoc = `${preText}${editableBody}${epiText}`;

  const keys = keymap.of([
    {
      key: "Mod-Enter",
      run: () => {
        if (onRun) onRun();
        return true;
      },
    },
    {
      key: "Escape",
      run: (view) => {
        view.contentDOM.blur();
        if (onEscape) onEscape();
        return true;
      },
    },
    indentWithTab,
    ...defaultKeymap,
    ...historyKeymap,
  ]);

  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: initialDoc,
      extensions: [
        lineNumbers(),
        highlightActiveLineGutter(),
        highlightActiveLine(),
        drawSelection(),
        history(),
        bracketMatching(),
        indentOnInput(),
        leanLanguage,
        syntaxHighlighting(monographHighlight),
        monographTheme,
        autocompletion({ override: [leanUnicodeCompletions] }),
        lintGutter(),
        makeLockedDecoField(preLines, epiLines),
        createLockedRangeFilter({
          lockedPrefixLen: preText.length,
          lockedSuffixLen: epiText.length,
          onBlocked: onLockedEdit,
        }),
        keys,
        EditorView.updateListener.of((u) => {
          if (u.docChanged && onChange) {
            onChange(getEditableBody());
          }
        }),
      ],
    }),
  });

  function getEditableBody() {
    const full = view.state.doc.toString();
    const end = epiText.length > 0 ? full.length - epiText.length : full.length;
    return full.slice(preText.length, Math.max(preText.length, end));
  }

  function setEditableBody(newBody) {
    const full = view.state.doc.toString();
    const end = epiText.length > 0 ? full.length - epiText.length : full.length;
    view.dispatch({
      changes: { from: preText.length, to: Math.max(preText.length, end), insert: newBody },
    });
  }

  function setLeanDiagnostics(diags) {
    const doc = view.state.doc;
    const mapped = [];
    for (const d of diags || []) {
      const lineNo = Math.max(1, Math.min(doc.lines, Number(d.line || 1)));
      const line = doc.line(lineNo);
      const col = Math.max(0, Number(d.col || 0));
      const from = Math.min(line.to, line.from + col);
      const to = Math.min(line.to, Math.max(from + 1, line.to));
      mapped.push({
        from,
        to,
        severity: d.severity === "warning" ? "warning" : d.severity === "information" ? "info" : "error",
        message: String(d.message || ""),
      });
    }
    view.dispatch(setDiagnostics(view.state, mapped));
  }

  return {
    view,
    getEditableBody,
    setEditableBody,
    setLeanDiagnostics,
    getFullText: () => view.state.doc.toString(),
    destroy: () => view.destroy(),
  };
}

/**
 * Create a Rust inline-specification editor (`editable_mode: "spec_only"`).
 * Locks `lockedHeader` (optional imports/module header) and `lockedFnBody`
 * (both `fn` signature and body pinned to pre-captured MIR), leaving the
 * contiguous `#[anneal::spec(...)]` / `#[anneal::pure]` / `/// # Safety`
 * region completely live-editable with real-time UTF-16-mapped diagnostics.
 */
export function createRustSpecEditor({
  parent,
  lockedHeader = "",
  editableSpec = "",
  lockedFnBody = "",
  onRun,
  onChange,
  onEscape,
  onLockedEdit,
}) {
  const preText = lockedHeader ? `${lockedHeader}\n` : "";
  const sufText = lockedFnBody ? `\n${lockedFnBody}` : "";
  const preLines = preText ? preText.split("\n").length - 1 : 0;
  const sufLines = sufText ? sufText.slice(1).split("\n").length : 0;
  const initialDoc = `${preText}${editableSpec}${sufText}`;

  const keys = keymap.of([
    {
      key: "Mod-Enter",
      run: () => {
        if (onRun) onRun();
        return true;
      },
    },
    {
      key: "Escape",
      run: (view) => {
        view.contentDOM.blur();
        if (onEscape) onEscape();
        return true;
      },
    },
    indentWithTab,
    ...defaultKeymap,
    ...historyKeymap,
  ]);

  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: initialDoc,
      extensions: [
        lineNumbers(),
        highlightActiveLineGutter(),
        highlightActiveLine(),
        drawSelection(),
        history(),
        bracketMatching(),
        indentOnInput(),
        rustAnnealLanguage,
        syntaxHighlighting(monographHighlight),
        monographTheme,
        lintGutter(),
        makeLockedDecoField(preLines, sufLines),
        createLockedRangeFilter({
          lockedPrefixLen: preText.length,
          lockedSuffixLen: sufText.length,
          onBlocked: onLockedEdit,
        }),
        keys,
        EditorView.updateListener.of((u) => {
          if (u.docChanged && onChange) {
            onChange(view.state.doc.toString());
          }
        }),
      ],
    }),
  });

  function setEditableSpec(newSpec) {
    const full = view.state.doc.toString();
    const end = sufText.length > 0 ? full.length - sufText.length : full.length;
    view.dispatch({
      changes: { from: preText.length, to: Math.max(preText.length, end), insert: newSpec },
    });
  }

  function setSpecDiagnostics(diags) {
    const doc = view.state.doc;
    const mapped = [];
    for (const d of diags || []) {
      const loLineNo = Math.max(1, Math.min(doc.lines, Number(d.lo_line || 1)));
      const hiLineNo = Math.max(loLineNo, Math.min(doc.lines, Number(d.hi_line || loLineNo)));
      const loLine = doc.line(loLineNo);
      const hiLine = doc.line(hiLineNo);
      const from = Math.min(loLine.to, loLine.from + scalarColToUtf16(loLine.text, d.lo_col || 1));
      let to = Math.min(hiLine.to, hiLine.from + scalarColToUtf16(hiLine.text, d.hi_col || 1));
      if (to <= from) to = Math.min(doc.length, from + 1);
      const help = d.help ? `\nhelp: ${d.help}` : "";
      mapped.push({
        from,
        to,
        severity: d.severity === "warning" ? "warning" : "error",
        message: `[${d.code || "ANNEAL"}] ${d.message || ""}${help}`,
      });
    }
    view.dispatch(setDiagnostics(view.state, mapped));
  }

  return {
    view,
    getFullText: () => view.state.doc.toString(),
    getEditableSpec: () => {
      const full = view.state.doc.toString();
      const end = sufText.length > 0 ? full.length - sufText.length : full.length;
      return full.slice(preText.length, Math.max(preText.length, end));
    },
    setEditableSpec,
    setSpecDiagnostics,
    destroy: () => view.destroy(),
  };
}
