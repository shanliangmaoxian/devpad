import { Channel } from "@tauri-apps/api/core";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";

import { api, type SshOptions, type TerminalMessage } from "./api";
import { icons } from "./icons";

function base64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    bytes[i] = bin.charCodeAt(i);
  }
  return bytes;
}

/** 终端字体栈：优先 Nerd Font（Powerlevel10k / Starship 等提示符图标需要），
 *  与 iTerm2 等终端的字体选择保持一致；未安装时回退到系统等宽字体。 */
const TERMINAL_FONT_FAMILY = [
  '"MesloLGS NF"',
  '"MesloLGS NF Regular"',
  '"JetBrainsMono Nerd Font"',
  '"JetBrainsMono Nerd Font Mono"',
  '"FiraCode Nerd Font"',
  '"FiraCode Nerd Font Mono"',
  '"Hack Nerd Font"',
  '"Hack Nerd Font Mono"',
  '"SauceCodePro Nerd Font"',
  '"Symbols Nerd Font"',
  '"SF Mono"',
  "Menlo",
  "Monaco",
  '"Cascadia Code"',
  "monospace",
].join(", ");

interface Session {
  id: number;
  term: Terminal;
  fit: FitAddon;
  el: HTMLDivElement;
  tab: HTMLDivElement;
  /** 标签页显示名（去重后的名称），关闭按钮不在其中 */
  label: string;
  exited: boolean;
  closing: boolean;
  /** SSH 会话的连接信息（本地终端为 null），供远程文件面板使用 */
  ssh: { opts: SshOptions; label: string } | null;
}

/** 终端标签页管理：本地 PTY 与 SSH 会话共用同一套界面与数据通道。 */
export class TerminalManager {
  private sessions: Session[] = [];
  private activeId: number | null = null;
  /** 当前活动会话变化时通知外部（远程文件面板据此切换连接） */
  onActiveChange?: () => void;

  constructor(
    private readonly container: HTMLElement,
    private readonly tabsEl: HTMLElement,
    private readonly emptyEl: HTMLElement,
    private readonly onError: (message: string) => void,
  ) {
    // 面板拖拽调高、窗口缩放都会改变容器尺寸
    const observer = new ResizeObserver(() => this.fitActive());
    observer.observe(this.container);
  }

  private get active(): Session | null {
    return this.sessions.find((s) => s.id === this.activeId) ?? null;
  }

  /** 当前活动 SSH 会话的连接信息；本地终端或没有会话时返回 null。 */
  activeSsh(): { opts: SshOptions; label: string } | null {
    return this.active?.ssh ?? null;
  }

  async openLocal(): Promise<void> {
    await this.create("本地终端", (cols, rows, channel) => api.terminalOpenLocal(cols, rows, channel), null);
  }

  async openSsh(opts: SshOptions, label?: string): Promise<void> {
    const name = label?.trim() || `SSH ${opts.user ? `${opts.user}@` : ""}${opts.host}`;
    await this.create(
      name,
      (cols, rows, channel) => api.terminalOpenSsh(opts, cols, rows, channel),
      opts,
    );
  }

  /** 标签页重名时追加序号，避免多个会话无法区分。 */
  private uniqueLabel(name: string): string {
    const taken = new Set(this.sessions.map((s) => s.label));
    if (!taken.has(name)) return name;
    let n = 2;
    while (taken.has(`${name} ${n}`)) n++;
    return `${name} ${n}`;
  }

  private async create(
    name: string,
    spawn: (cols: number, rows: number, channel: Channel<TerminalMessage>) => Promise<number>,
    sshOpts: SshOptions | null,
  ): Promise<void> {
    const el = document.createElement("div");
    el.className = "term-instance";
    this.container.appendChild(el);

    const term = new Terminal({
      fontFamily: TERMINAL_FONT_FAMILY,
      fontSize: 13,
      cursorBlink: true,
      scrollback: 5000,
      theme: {
        background: "#0b0f17",
        foreground: "#d6deeb",
        cursor: "#7aa2f7",
        selectionBackground: "#2d3f5e",
      },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    fit.fit();

    let session: Session | null = null;
    const pending: TerminalMessage[] = [];
    const handle = (target: Session, msg: TerminalMessage): void => {
      if (msg.type === "data") {
        target.term.write(base64ToBytes(msg.data));
        return;
      }
      target.exited = true;
      target.tab.classList.add("exited");
      target.term.write("\r\n\x1b[90m[会话已结束]\x1b[0m\r\n");
    };

    const channel = new Channel<TerminalMessage>();
    channel.onmessage = (msg) => {
      if (session) handle(session, msg);
      else pending.push(msg);
    };

    let id: number;
    try {
      id = await spawn(term.cols || 80, term.rows || 24, channel);
    } catch (err) {
      term.dispose();
      el.remove();
      this.onError(String(err));
      return;
    }

    const tab = document.createElement("div");
    tab.className = "term-tab";
    tab.setAttribute("role", "tab");
    const label = this.uniqueLabel(name);
    tab.title = label;
    const labelEl = document.createElement("span");
    labelEl.className = "term-tab-label";
    labelEl.textContent = label;
    const closeBtn = document.createElement("button");
    closeBtn.className = "term-tab-close";
    closeBtn.title = "关闭会话";
    closeBtn.setAttribute("aria-label", `关闭 ${label}`);
    closeBtn.innerHTML = icons.x ?? "";
    closeBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void this.close(id);
    });
    tab.append(labelEl, closeBtn);
    tab.addEventListener("click", () => this.activate(id));
    // 中键点击标签页也可关闭，和浏览器习惯一致
    tab.addEventListener("auxclick", (ev) => {
      if (ev.button === 1) {
        ev.preventDefault();
        void this.close(id);
      }
    });
    this.tabsEl.appendChild(tab);

    session = {
      id,
      term,
      fit,
      el,
      tab,
      label,
      exited: false,
      closing: false,
      ssh: sshOpts ? { opts: sshOpts, label } : null,
    };
    this.sessions.push(session);
    for (const msg of pending.splice(0)) handle(session, msg);

    term.onData((data) => {
      if (session.exited || session.closing) return;
      void api.terminalWrite(id, data).catch((err) => this.onError(String(err)));
    });
    term.onResize(({ cols, rows }) => {
      if (session.exited || session.closing) return;
      void api.terminalResize(id, cols, rows).catch(() => {});
    });

    this.emptyEl.hidden = true;
    this.activate(id);
  }

  activate(id: number): void {
    this.activeId = id;
    for (const s of this.sessions) {
      const on = s.id === id;
      s.el.classList.toggle("active", on);
      s.el.style.display = on ? "block" : "none";
      s.tab.classList.toggle("active", on);
    }
    requestAnimationFrame(() => {
      this.fitActive();
      this.active?.term.focus();
    });
    this.onActiveChange?.();
  }

  fitActive(): void {
    const s = this.active;
    if (!s || this.container.clientWidth === 0 || this.container.clientHeight === 0) return;
    try {
      s.fit.fit();
    } catch {
      // 容器尚未完成布局
    }
  }

  async close(id: number): Promise<void> {
    const s = this.sessions.find((x) => x.id === id);
    if (!s || s.closing) return;
    s.closing = true;
    try {
      await api.terminalClose(s.id);
    } catch (err) {
      this.onError(String(err));
    }
    s.term.dispose();
    s.el.remove();
    s.tab.remove();
    const index = this.sessions.findIndex((x) => x.id === id);
    this.sessions = this.sessions.filter((x) => x.id !== id);
    // 关闭的是当前活动标签时才需要切换；优先激活左侧相邻标签
    if (this.activeId === id) {
      const next = this.sessions[index - 1] ?? this.sessions[index] ?? null;
      if (next) {
        this.activate(next.id);
      } else {
        this.activeId = null;
        this.emptyEl.hidden = false;
        this.onActiveChange?.();
      }
    }
  }
}
