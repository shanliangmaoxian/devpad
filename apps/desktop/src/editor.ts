import { basicSetup } from "codemirror";
import { markdown } from "@codemirror/lang-markdown";
import { EditorState, Prec } from "@codemirror/state";
import { oneDark } from "@codemirror/theme-one-dark";
import { EditorView, keymap } from "@codemirror/view";

export interface EditorHandle {
  getValue(): string;
  setValue(value: string): void;
  focus(): void;
}

export interface EditorOptions {
  onChange: (value: string) => void;
  onSave: () => void;
}

export function createEditor(parent: HTMLElement, opts: EditorOptions): EditorHandle {
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: "",
      extensions: [
        basicSetup,
        markdown(),
        oneDark,
        Prec.highest(
          keymap.of([
            {
              key: "Mod-s",
              run: () => {
                opts.onSave();
                return true;
              },
            },
          ]),
        ),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) {
            opts.onChange(update.state.doc.toString());
          }
        }),
        EditorView.theme({
          "&": { height: "100%", fontSize: "14px", backgroundColor: "transparent" },
          "&.cm-focused": { outline: "none" },
          ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.7" },
          ".cm-content": { paddingTop: "16px", paddingBottom: "60px" },
          ".cm-gutters": { backgroundColor: "transparent", border: "none", color: "#3d4a63", paddingLeft: "8px" },
          ".cm-activeLine": { backgroundColor: "rgba(124, 156, 255, 0.05)" },
          ".cm-activeLineGutter": { backgroundColor: "transparent", color: "#8ea6e6" },
          ".cm-selectionBackground, &.cm-focused .cm-selectionBackground": {
            backgroundColor: "rgba(124, 156, 255, 0.24) !important",
          },
          ".cm-cursor": { borderLeftColor: "#b9ccff" },
        }),
      ],
    }),
  });

  return {
    getValue: () => view.state.doc.toString(),
    setValue: (value: string) => {
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: value },
      });
    },
    focus: () => view.focus(),
  };
}
