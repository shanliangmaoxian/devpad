import hljs from "highlight.js/lib/common";

import { api, type TocItem } from "./api";

function escapeHtml(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

function tocHtml(toc: TocItem[]): string {
  if (toc.length < 2) return "";
  const items = toc
    .map((t) => `<li class="toc-l${t.level}"><a href="#${escapeHtml(t.id)}">${escapeHtml(t.text)}</a></li>`)
    .join("");
  return `<details class="toc" open><summary>目录</summary><ul>${items}</ul></details>`;
}

/** Markdown 预览：Rust 侧渲染 HTML，前端只负责代码高亮与目录跳转。 */
export class Preview {
  private timer: number | undefined;
  private seq = 0;

  constructor(private readonly el: HTMLElement) {
    this.el.addEventListener("click", (ev) => {
      const target = ev.target as HTMLElement | null;
      const anchor = target?.closest('a[href^="#"]') as HTMLAnchorElement | null;
      if (!anchor) return;
      ev.preventDefault();
      const id = decodeURIComponent(anchor.getAttribute("href")!.slice(1));
      const heading = this.el.querySelector(`[id="${CSS.escape(id)}"]`);
      heading?.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  }

  /** 防抖更新，输入时不必每个字符都跨 IPC 渲染。 */
  update(source: string): void {
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => void this.render(source), 120);
  }

  async render(source: string): Promise<void> {
    const seq = ++this.seq;
    try {
      const rendered = await api.renderMarkdown(source);
      if (seq !== this.seq) return; // 已有更新的渲染请求
      const scrollTop = this.el.scrollTop;
      this.el.innerHTML = tocHtml(rendered.toc) + rendered.html;
      this.highlightCodeBlocks();
      this.el.scrollTop = scrollTop;
    } catch (err) {
      console.error("render markdown failed", err);
    }
  }

  clear(): void {
    this.seq++;
    window.clearTimeout(this.timer);
    this.el.innerHTML = "";
  }

  private highlightCodeBlocks(): void {
    this.el.querySelectorAll<HTMLElement>("pre code").forEach((block) => {
      const lang = block.parentElement?.getAttribute("lang");
      if (lang && !block.className.includes("language-")) {
        block.classList.add(`language-${lang}`);
      }
      try {
        hljs.highlightElement(block);
      } catch {
        // 未知语言时 highlight.js 会抛错，保留纯文本即可
      }
    });
  }
}
