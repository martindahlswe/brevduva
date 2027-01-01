import { forwardRef, useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";
import { hintFor } from "./commands.ts";
import { withHint } from "./shortcuts.ts";
import { EditorContent, Extension, Mark, Node, useEditor, useEditorState, type CommandProps, type Editor, type EditorOptions } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import type { EditorView } from "@tiptap/pm/view";
import { Icon } from "./icons.tsx";
import { usePhone } from "./phone.tsx";
import { isInlinePicture, picturesIn, preparePicture, type PictureLimits } from "./pictures.ts";
import { HtmlSignature, pastedSignatureHtml } from "./htmlSignature.ts";
import { COLORS, FONTS, SIZES, fontKey, toHexColor } from "./plainText.ts";
import { t, useLang } from "./i18n.ts";

/** Pasted text this long goes in unchecked (uncheckedPaste): checking it would hold up the window for a noticeable while. */
const LONG_PASTE = 5_000;

export interface EditorValue { html: string; text: string }

/** A signature lives in its own block so it can be found again: swapped when the sender changes, or removed. */
const Signature = Node.create({
  name: "signature",
  group: "block",
  content: "block+",
  defining: true,
  parseHTML: () => [{ tag: "div[data-signature]" }],
  renderHTML: () => ["div", { "data-signature": "true" }, 0],
});

/**
 * A picture in the text. Only data: URLs are accepted, so quoted or pasted HTML can never make the composer load
 * something from the internet; the server sends them as inline (cid:) parts.
 */
const Picture = Node.create({
  name: "image",
  group: "inline",
  inline: true,
  atom: true,
  draggable: true,
  addAttributes: () => ({
    src: { default: null },
    alt: { default: null },
    width: { default: null, parseHTML: (el) => Number(el.getAttribute("width")) || null },
  }),
  parseHTML: () => [{ tag: "img[src]", getAttrs: (el) => (isInlinePicture((el as HTMLElement).getAttribute("src") ?? "") ? null : false) }],
  renderHTML: ({ HTMLAttributes }) => ["img", HTMLAttributes],
});

/**
 * Font, size and colour of a run of text, written as a <span> with an inline style: other mail programs show it without
 * any style sheet of ours. Quoted mail keeps its text plain here, as before (its colours were made for another page).
 */
const TextStyle = Mark.create({
  name: "textStyle",
  priority: 101,
  addAttributes: () => ({
    fontFamily: { default: null, parseHTML: (el) => el.style.fontFamily || null, renderHTML: (a) => (a.fontFamily ? { style: `font-family: ${a.fontFamily}` } : {}) },
    fontSize: { default: null, parseHTML: (el) => el.style.fontSize || null, renderHTML: (a) => (a.fontSize ? { style: `font-size: ${a.fontSize}` } : {}) },
    color: { default: null, parseHTML: (el) => el.style.color || null, renderHTML: (a) => (a.color ? { style: `color: ${a.color}` } : {}) },
  }),
  parseHTML: () => [{
    tag: "span[style]",
    getAttrs: (el) => {
      const st = (el as HTMLElement).style;
      return (st.fontFamily || st.fontSize || st.color) && !(el as HTMLElement).closest("blockquote") ? null : false;
    },
  }],
  renderHTML: ({ HTMLAttributes }) => ["span", HTMLAttributes, 0],
});

/** Centred or right-aligned paragraphs and headings (text-align in their style; left is no style at all). */
const TextAlign = Extension.create({
  name: "textAlign",
  addGlobalAttributes: () => [{
    types: ["paragraph", "heading"],
    attributes: {
      textAlign: {
        default: null,
        parseHTML: (el) => {
          const v = (el.style.textAlign || el.getAttribute("align") || "").toLowerCase();
          return (v === "center" || v === "right") && !el.closest("blockquote") ? v : null;
        },
        renderHTML: (a) => (a.textAlign ? { style: `text-align: ${a.textAlign}` } : {}),
      },
    },
  }],
});

/** After a style is taken off: spans left with no style at all are removed (and so is a stored one at the cursor). */
const dropEmptyStyles = ({ tr, state }: CommandProps) => {
  const type = state.schema.marks.textStyle;
  if (!type) return true;
  const empty = (attrs: Record<string, unknown>) => Object.values(attrs).every((v) => v == null || v === "");
  const stored = tr.storedMarks?.find((m) => m.type === type);
  if (stored && empty(stored.attrs)) tr.removeStoredMark(type);
  const { from, to } = tr.selection;
  tr.doc.nodesBetween(from, to, (node, pos) => {
    if (!node.isText) return;
    for (const m of node.marks) if (m.type === type && empty(m.attrs)) tr.removeMark(Math.max(pos, from), Math.min(pos + node.nodeSize, to), m);
  });
  return true;
};

/** A signature block for the message: editable text, or (`asHtml`) the HTML kept as it is (see htmlSignature.ts). */
export const sigBlock = (html: string, asHtml = false) => `<div data-signature="${asHtml ? "html" : "true"}">${html}</div>`;

export interface EditorHandle {
  /** Replace the signature block (or remove it when `html` is empty). If there is none, insert one only when asked to. */
  setSignature: (html: string, insertIfMissing: boolean, asHtml?: boolean) => void;
  /** Insert HTML where the cursor is (a template); the editor keeps only what its schema allows. */
  insertHtml: (html: string) => void;
  /** The text as it is now (null before the editor exists or after it is gone). Read when needed, not on every keystroke. */
  getValue: () => EditorValue | null;
  /** What writing help works on: the selected text and where it is, or (nothing selected) what was written above the
   *  signature and the quoted message. */
  written: () => { text: string; from: number; to: number; selection: boolean } | null;
  /** Puts `html` where [from, to) was (a range `written` gave). */
  replaceRange: (from: number, to: number, html: string) => void;
}

const valueOf = (editor: Editor): EditorValue => ({ html: editor.getHTML(), text: editor.getText({ blockSeparator: "\n" }) });

/** HTML without its style attributes. */
const unstyled = (html: string) => {
  if (!/\sstyle\s*=/i.test(html)) return html;
  const d = new DOMParser().parseFromString(html, "text/html");
  d.querySelectorAll("[style]").forEach((n) => n.removeAttribute("style"));
  return d.body.innerHTML;
};

/** "example.com" -> "https://example.com"; keeps mailto:/tel:/http(s) as typed. */
const normalizeUrl = (u: string) => (/^(https?:|mailto:|tel:)/i.test(u) ? u : /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(u) ? `mailto:${u}` : `https://${u}`);

/** A toolbar button. Defined here, not inside the editor: a component made anew on every render would remount each
 *  update, and the button that had the keyboard focus would lose it. */
function Btn({ label, title, active, disabled, onClick }: { label: React.ReactNode; title: string; active?: boolean; disabled?: boolean; onClick: () => void }) {
  return (
    <button type="button" className={`tb${active ? " on" : ""}`} title={title} aria-label={title} aria-pressed={active} disabled={disabled}
      onMouseDown={(e) => e.preventDefault()} onClick={onClick}>{label}</button>
  );
}

export const RichEditor = forwardRef<EditorHandle, {
  initialHtml: string; autofocus?: "start" | false; compact?: boolean;
  /** Every change, with the whole text (serialised on each keystroke: for small editors). */
  onChange?: (v: EditorValue) => void;
  /** Every change, without the text (read it with getValue() when needed). */
  onEdit?: () => void;
  /** Allow pictures in the text (pasted, dropped or from the Picture button), within these limits. */
  pictures?: PictureLimits;
  onError?: (message: string) => void;
  /** Pasted HTML this editor would flatten (tables, styles, or HTML source pasted as text). Return true to take it over. */
  onPasteHtml?: (html: string) => boolean;
}>(function RichEditor({ initialHtml, autofocus = false, compact, onChange, onEdit, pictures, onError, onPasteHtml }, ref) {
  const lang = useLang();
  // the editor's handlers are created once, so they read the current props through a ref
  const props = useRef({ pictures, onError, onPasteHtml, onChange, onEdit });
  props.current = { pictures, onError, onPasteHtml, onChange, onEdit };
  const insertPictures = useRef(async (view: EditorView, files: File[], at?: number) => {
    const { pictures: limits, onError: fail } = props.current;
    if (!limits) return;
    for (const f of files) {
      try {
        const p = await preparePicture(f, limits);
        const node = view.state.schema.nodes.image!.create({ src: p.src, width: p.width, alt: f.name.replace(/\.[^.]+$/, "") || null });
        const tr = at === undefined ? view.state.tr.replaceSelectionWith(node) : view.state.tr.insert(Math.min(at, view.state.doc.content.size), node);
        view.dispatch(tr);
      } catch (e: any) { fail?.(e.message); }
    }
  }).current;
  /**
   * A long paste goes in without spell checking: WebKit (Safari's engine, the Mac's web view) checks pasted text on the
   * main thread, about a second for 100,000 characters, where Chromium does it in the background. Checking is off on
   * the editor until the paste is drawn and on again after, so what is typed afterwards is checked as before; the
   * pasted text, usually someone else's, keeps no red underlines.
   */
  const uncheckedPaste = (view: EditorView, data: DataTransfer | null) => {
    if ((data?.getData("text/plain").length ?? 0) < LONG_PASTE) return;
    const dom = view.dom as HTMLElement;
    dom.spellcheck = false;
    requestAnimationFrame(() => requestAnimationFrame(() => { dom.spellcheck = true; }));
  };
  // Made once: TipTap compares the options on every render, and new objects here would reconfigure the editor on each keystroke.
  const extensions = useMemo(() => [StarterKit.configure({ link: { openOnClick: false, autolink: true, defaultProtocol: "https" } }), TextStyle, TextAlign, Signature, HtmlSignature, Picture], []);
  const editorProps = useMemo((): EditorOptions["editorProps"] => ({
    attributes: { "aria-label": t("Message"), class: "editor-body" },
    // text pasted from elsewhere comes without its fonts, sizes and colours, as before they could be chosen here (a page's
    // white text on its dark background would be invisible in a message); copied within the editor, it keeps them
    transformPastedHTML: (html) => (html.includes("data-pm-slice") ? html : unstyled(html)),
    handlePaste: (view, e) => {
      const rich = props.current.onPasteHtml ? pastedSignatureHtml(e.clipboardData) : null;
      if (rich && props.current.onPasteHtml!(rich)) { e.preventDefault(); return true; }
      const files = props.current.pictures ? picturesIn(e.clipboardData) : [];
      if (!files.length) { uncheckedPaste(view, e.clipboardData); return false; }
      e.preventDefault(); insertPictures(view, files);
      return true;
    },
    // pictures dropped on the text go into the text; anything else falls through and is attached
    handleDrop: (view, e, _slice, moved) => {
      const files = !moved && props.current.pictures ? picturesIn(e.dataTransfer) : [];
      if (!files.length || files.length !== (e.dataTransfer?.files.length ?? 0)) return false;
      e.preventDefault();
      insertPictures(view, files, view.posAtCoords({ left: e.clientX, top: e.clientY })?.pos);
      return true;
    },
    handleKeyDown: (_v, e) => { if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") { e.preventDefault(); window.dispatchEvent(new Event("brevduva:editor-link")); return true; } return false; },
  }), [lang]);
  const editor = useEditor({
    extensions,
    content: initialHtml,
    autofocus,
    editorProps,
    onUpdate: ({ editor }) => { const p = props.current; p.onEdit?.(); p.onChange?.(valueOf(editor)); },
  });
  const s = useEditorState({
    editor,
    selector: ({ editor }) => ({
      bold: !!editor?.isActive("bold"), italic: !!editor?.isActive("italic"), underline: !!editor?.isActive("underline"),
      strike: !!editor?.isActive("strike"), bullet: !!editor?.isActive("bulletList"), ordered: !!editor?.isActive("orderedList"),
      quote: !!editor?.isActive("blockquote"), link: !!editor?.isActive("link"), linkHref: (editor?.getAttributes("link").href as string | undefined) ?? "",
      canUndo: !!editor?.can().undo(), canRedo: !!editor?.can().redo(),
      font: (editor?.getAttributes("textStyle").fontFamily as string | undefined) ?? "",
      size: (editor?.getAttributes("textStyle").fontSize as string | undefined) ?? "",
      color: (editor?.getAttributes("textStyle").color as string | undefined) ?? "",
      align: editor?.isActive({ textAlign: "center" }) ? "center" : editor?.isActive({ textAlign: "right" }) ? "right" : "left",
    }),
  });
  const [linkOpen, setLinkOpen] = useState(false);
  const [colorOpen, setColorOpen] = useState(false);
  const pickRef = useRef<HTMLInputElement>(null);
  const [url, setUrl] = useState("");

  useImperativeHandle(ref, () => ({
    setSignature(html, insertIfMissing, asHtml = false) {
      if (!editor) return;
      let from = -1, size = 0, quoteAt = -1;
      editor.state.doc.descendants((n, pos) => {
        if ((n.type.name === "signature" || n.type.name === "htmlSignature") && from < 0) { from = pos; size = n.nodeSize; return false; }
        if (n.type.name === "blockquote" && quoteAt < 0) quoteAt = pos;
        return true;
      });
      if (from >= 0) {
        if (html) editor.chain().insertContentAt({ from, to: from + size }, sigBlock(html, asHtml)).run();
        else editor.chain().deleteRange({ from, to: from + size }).run();
      } else if (insertIfMissing && html) {
        editor.chain().insertContentAt(quoteAt >= 0 ? quoteAt : editor.state.doc.content.size, sigBlock(html, asHtml)).run();
      }
    },
    insertHtml(html) {
      editor?.chain().focus().insertContent(html).run();
    },
    getValue: () => (editor && !editor.isDestroyed ? valueOf(editor) : null),
    written() {
      if (!editor || editor.isDestroyed) return null;
      const { from, to, empty } = editor.state.selection;
      if (!empty) return { text: editor.state.doc.textBetween(from, to, "\n"), from, to, selection: true };
      // the top-level blocks before the signature or the quote
      // (a reply's "On …, … wrote:" line just above its quote belongs to the quote)
      const size = editor.state.doc.content.size;
      let end = size, prev: { pos: number; text: string } | null = null;
      editor.state.doc.forEach((n, pos) => {
        if (end !== size) return;
        if (["signature", "htmlSignature"].includes(n.type.name)) end = pos;
        else if (n.type.name === "blockquote") end = prev && prev.text.trim().endsWith(":") ? prev.pos : pos;
        prev = { pos, text: n.textContent };
      });
      return { text: editor.state.doc.textBetween(0, end, "\n"), from: 0, to: end, selection: false };
    },
    replaceRange(from, to, html) {
      editor?.chain().focus().insertContentAt({ from, to }, html).run();
    },
  }), [editor]);

  const openLinkRef = useRef(() => {});
  useEffect(() => { const h = () => openLinkRef.current(); window.addEventListener("brevduva:editor-link", h); return () => window.removeEventListener("brevduva:editor-link", h); }, []);
  if (!editor || !s) return <div className="editor" />;

  const run = () => editor.chain().focus();
  const openLink = () => { setUrl(s.linkHref); setLinkOpen(true); };
  openLinkRef.current = openLink;
  // the colour picker keeps the focus while it is open (moving it to the text would close the picker in some browsers)
  const setStyle = (attrs: Record<string, string | null>, focus = true) => (focus ? run() : editor.chain()).setMark("textStyle", attrs).command(dropEmptyStyles).run();
  const setAlign = (a: "left" | "center" | "right") => {
    const textAlign = a === "left" ? null : a;
    run().updateAttributes("paragraph", { textAlign }).updateAttributes("heading", { textAlign }).run();
  };
  const pickColor = (c: string | null) => { setStyle({ color: c }); setColorOpen(false); };
  const sizeShown = SIZES.some((x) => x.value === s.size) ? s.size : "";
  const applyLink = () => {
    const v = url.trim();
    if (!v) run().extendMarkRange("link").unsetLink().run();
    else run().extendMarkRange("link").setLink({ href: normalizeUrl(v) }).run();
    setLinkOpen(false);
  };

  const phone = usePhone();
  return (
    <div className={`editor${compact ? " compact" : ""}`}>
      <div className="toolbar-rt" role="toolbar" aria-label={t("Formatting")}>
        <Btn label={<b>B</b>} title={withHint(t("Bold"), hintFor("bold"))} active={s.bold} onClick={() => run().toggleBold().run()} />
        <Btn label={<i>I</i>} title={withHint(t("Italic"), hintFor("italic"))} active={s.italic} onClick={() => run().toggleItalic().run()} />
        <Btn label={<u>U</u>} title={withHint(t("Underline"), hintFor("underline"))} active={s.underline} onClick={() => run().toggleUnderline().run()} />
        {/* a phone has room for one row: fonts, colours and alignment are left to wider windows */}
        {!phone && <>
          <Btn label={<s>S</s>} title={t("Strikethrough")} active={s.strike} onClick={() => run().toggleStrike().run()} />
          <span className="tb-sep" />
          <select className="tb-select" aria-label={t("Font")} title={t("Font")} value={fontKey(s.font)} onChange={(e) => setStyle({ fontFamily: e.target.value || null })}>
            {FONTS.map((f) => <option key={f.label} value={f.value}>{t(f.label)}</option>)}
          </select>
          <select className="tb-select" aria-label={t("Text size")} title={t("Text size")} value={sizeShown} onChange={(e) => setStyle({ fontSize: e.target.value || null })}>
            {SIZES.map((x) => <option key={x.label} value={x.value}>{t(x.label)}</option>)}
          </select>
          <Btn label={<span className="tb-color"><span>A</span><span className="tb-color-bar" style={{ background: s.color || "currentColor" }} /></span>}
            title={t("Text colour")} active={colorOpen} onClick={() => setColorOpen(!colorOpen)} />
          <span className="tb-sep" />
          <Btn label={<Icon name="alignLeft" />} title={t("Align left")} active={s.align === "left"} onClick={() => setAlign("left")} />
          <Btn label={<Icon name="alignCenter" />} title={t("Centre")} active={s.align === "center"} onClick={() => setAlign("center")} />
          <Btn label={<Icon name="alignRight" />} title={t("Align right")} active={s.align === "right"} onClick={() => setAlign("right")} />
          <span className="tb-sep" />
        </>}
        <Btn label={<Icon name="list" />} title={t("Bulleted list")} active={s.bullet} onClick={() => run().toggleBulletList().run()} />
        <Btn label={<Icon name="listOrdered" />} title={t("Numbered list")} active={s.ordered} onClick={() => run().toggleOrderedList().run()} />
        <Btn label={<Icon name="quote" size={15} />} title={t("Quote")} active={s.quote} onClick={() => run().toggleBlockquote().run()} />
        {!phone && <span className="tb-sep" />}
        <Btn label={<Icon name="link" />} title={t("Add or edit link")} active={s.link} onClick={openLink} />
        {pictures && <Btn label={<Icon name="image" />} title={t("Insert a picture (you can also paste or drop one into the text)")} onClick={() => pickRef.current?.click()} />}
        {!phone && <>
          <Btn label={<Icon name="eraser" />} title={t("Clear formatting")} onClick={() => run().unsetAllMarks().clearNodes().updateAttributes("paragraph", { textAlign: null }).updateAttributes("heading", { textAlign: null }).run()} />
          <span className="tb-grow" />
          <Btn label={<Icon name="undo" size={15} />} title={t("Undo")} disabled={!s.canUndo} onClick={() => run().undo().run()} />
          <Btn label={<Icon name="redo" size={15} />} title={t("Redo")} disabled={!s.canRedo} onClick={() => run().redo().run()} />
        </>}
      </div>
      {linkOpen && (
        <div className="link-row">
          <input aria-label={t("Link address")} placeholder={t("https://… or name@example.com")} value={url} autoFocus
            onChange={(e) => setUrl(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); applyLink(); } if (e.key === "Escape") setLinkOpen(false); }} />
          <button type="button" className="btn primary" onClick={applyLink}>{url.trim() ? t("Apply") : t("Remove link")}</button>
          <button type="button" className="btn" onClick={() => setLinkOpen(false)}>{t("Cancel")}</button>
        </div>
      )}
      {colorOpen && (
        <div className="color-row" role="group" aria-label={t("Text colour")}>
          <button type="button" className={`btn sm${!s.color ? " on" : ""}`} onMouseDown={(e) => e.preventDefault()} onClick={() => pickColor(null)}>{t("Automatic")}</button>
          {COLORS.map((c) => (
            <button key={c.value} type="button" className={`swatch${toHexColor(s.color) === c.value ? " on" : ""}`} style={{ background: c.value }} title={t(c.label)} aria-label={t(c.label)}
              onMouseDown={(e) => e.preventDefault()} onClick={() => pickColor(c.value)} />
          ))}
          <label className="swatch-custom" title={t("Another colour")}>
            <span className="hint">{t("Other")}</span>
            <input type="color" aria-label={t("Another colour")} value={toHexColor(s.color) ?? "#000000"} onChange={(e) => setStyle({ color: e.target.value }, false)} />
          </label>
          <span className="tb-grow" />
          <button type="button" className="btn sm ghost" onClick={() => setColorOpen(false)}>{t("Done")}</button>
        </div>
      )}
      {pictures && <input ref={pickRef} type="file" accept="image/png,image/jpeg,image/gif,image/webp" multiple hidden
        onChange={(e) => { const files = Array.from(e.target.files ?? []); e.target.value = ""; editor.commands.focus(); insertPictures(editor.view, files); }} />}
      <EditorContent editor={editor} />
    </div>
  );
});
