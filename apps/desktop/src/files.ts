import {
  api,
  type FsEntry,
  type FsHit,
  type FsListing,
  type FsLocation,
  type FsPreview,
  type WorkspaceFile,
} from "./api";
import { askText, confirmAction } from "./dialog";
import { hydrateIcons, icons } from "./icons";

export interface ToastAction {
  label: string;
  onClick: () => void;
}

export interface FilePanelDeps {
  toast: (message: string, action?: ToastAction) => void;
  /** 用笔记编辑器打开工作区内的文件 */
  onOpenInNotes: (file: WorkspaceFile) => void | Promise<void>;
}

type SortKey = "name" | "size" | "modified" | "type";

interface RowItem {
  name: string;
  key: string;
  isDir: boolean;
  isSymlink: boolean;
  size: number | null;
  modifiedMs: number | null;
  createdMs: number | null;
  mode: string;
  relDir: string;
  fromSearch: boolean;
}

interface Favorite {
  key: string;
  display: string;
  label: string;
}

interface ClipboardState {
  mode: "copy" | "cut";
  items: { key: string; name: string }[];
  sourceDirKey: string;
}

/** 单个标签页的浏览状态（目录、历史、选中与搜索互不影响）。 */
interface FileTab {
  id: number;
  key: string;
  display: string;
  listing: FsListing | null;
  history: { key: string; display: string }[];
  historyIndex: number;
  selected: Set<string>;
  lastSelectedIndex: number;
  searchHits: FsHit[] | null;
  searchQuery: string;
  searchSeq: number;
  loadSeq: number;
  scrollTop: number;
  /** 其他标签页里的操作可能改变了该目录内容，下次激活时静默刷新 */
  stale: boolean;
}

const LAST_DIR_KEY = "devpad.files.lastDir";
const TABS_KEY = "devpad.files.tabs";
const HIDDEN_KEY = "devpad.files.hidden";
const SORT_KEY = "devpad.files.sort";
const FAVORITES_KEY = "devpad.files.favorites";
const MAX_TABS = 16;

const LOC_ICONS: Record<string, string> = {
  home: "home",
  desktop: "monitor",
  downloads: "download",
  documents: "file-text",
  workspace: "folder-open",
  favorite: "star",
};

const SORT_LABELS: Record<SortKey, string> = {
  name: "名称",
  size: "大小",
  modified: "修改时间",
  type: "类型",
};

const EXT_TYPES: Record<string, string> = {
  md: "Markdown",
  markdown: "Markdown",
  mdx: "MDX",
  txt: "文本",
  rs: "Rust",
  ts: "TypeScript",
  tsx: "TypeScript",
  js: "JavaScript",
  jsx: "JavaScript",
  json: "JSON",
  toml: "TOML",
  yaml: "YAML",
  yml: "YAML",
  html: "HTML",
  css: "CSS",
  sh: "Shell",
  zsh: "Shell",
  bash: "Shell",
  py: "Python",
  go: "Go",
  java: "Java",
  c: "C",
  h: "C/C++ 头文件",
  cpp: "C++",
  png: "PNG 图片",
  jpg: "JPEG 图片",
  jpeg: "JPEG 图片",
  gif: "GIF 图片",
  webp: "WebP 图片",
  svg: "SVG 图片",
  bmp: "BMP 图片",
  ico: "图标",
  avif: "AVIF 图片",
  pdf: "PDF",
  zip: "ZIP 压缩包",
  tar: "TAR 压缩包",
  gz: "GZIP 压缩包",
  dmg: "磁盘映像",
  app: "应用程序",
  mp3: "音频",
  mp4: "视频",
  lock: "锁文件",
};

const IMAGE_EXTS = new Set(["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"]);

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function fmtSize(bytes: number | null): string {
  if (bytes == null) return "—";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  const text = value >= 100 ? value.toFixed(0) : value >= 10 ? value.toFixed(1) : value.toFixed(2);
  return `${text} ${units[unit]}`;
}

function fmtTime(ms: number | null): string {
  if (ms == null) return "—";
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

function fmtTimeFull(ms: number | null): string {
  if (ms == null) return "—";
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

function extOf(name: string): string {
  const idx = name.lastIndexOf(".");
  return idx > 0 ? name.slice(idx + 1).toLowerCase() : "";
}

function isImageName(name: string): boolean {
  return IMAGE_EXTS.has(extOf(name));
}

function isMarkdown(name: string): boolean {
  const ext = extOf(name);
  return ext === "md" || ext === "markdown" || ext === "mdx";
}

function typeLabel(item: { name: string; isDir: boolean }): string {
  if (item.isDir) return "文件夹";
  const ext = extOf(item.name);
  if (!ext) return "文件";
  return EXT_TYPES[ext] ?? `${ext.toUpperCase()} 文件`;
}

function iconFor(item: { name: string; isDir: boolean; isSymlink: boolean }): string {
  if (item.isDir) return "folder";
  if (isImageName(item.name)) return "image";
  if (item.isSymlink) return "external-link";
  const ext = extOf(item.name);
  if (
    ["md", "markdown", "mdx", "txt", "rs", "ts", "tsx", "js", "jsx", "json", "toml", "yaml", "yml", "html", "css", "sh", "py"].includes(
      ext,
    )
  ) {
    return "file-text";
  }
  return "file";
}

function joinDisplay(base: string, sub: string): string {
  if (!sub) return base;
  if (!base) return sub;
  if (base === "/") return `/${sub}`;
  return base.endsWith("/") ? `${base}${sub}` : `${base}/${sub}`;
}

function lastSegment(display: string): string {
  const trimmed = display.replace(/\/+$/, "");
  if (!trimmed) return "/";
  const idx = trimmed.lastIndexOf("/");
  return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

/** 本地文件管理面板：目录浏览、预览、搜索、复制 / 移动、回收站与收藏。 */
export class FilePanel {
  private readonly root: HTMLElement;
  private readonly locationsEl: HTMLElement;
  private readonly tabsEl: HTMLElement;
  private readonly pathEl: HTMLElement;
  private readonly pathInput: HTMLInputElement;
  private readonly searchInput: HTMLInputElement;
  private readonly listEl: HTMLElement;
  private readonly previewEl: HTMLElement;
  private readonly statusEl: HTMLElement;
  private readonly clipboardEl: HTMLElement;
  private readonly headRowEl: HTMLElement;
  private readonly btnBack: HTMLButtonElement;
  private readonly btnForward: HTMLButtonElement;
  private readonly btnUp: HTMLButtonElement;
  private readonly btnHidden: HTMLButtonElement;
  private readonly btnNewFolder: HTMLButtonElement;
  private readonly btnNewFile: HTMLButtonElement;
  private readonly btnRefresh: HTMLButtonElement;
  private readonly btnAddFav: HTMLButtonElement;
  private readonly btnNewTab: HTMLButtonElement;

  private tabs: FileTab[] = [];
  private activeTabId = 0;
  private nextTabId = 0;
  private locations: FsLocation[] = [];
  private favorites: Favorite[] = [];
  private clipboard: ClipboardState | null = null;
  private searchTimer: number | undefined;
  private previewSeq = 0;
  private includeHidden = false;
  private sortKey: SortKey = "name";
  private sortAsc = true;
  private dragPayload: { keys: string[]; sourceDirKey: string } | null = null;
  private menuEl: HTMLElement | null = null;
  private menuCleanup: (() => void) | null = null;
  private initPromise: Promise<void> | null = null;

  // 当前标签页状态的快捷访问（读写都落到活动标签上）
  private get activeTab(): FileTab {
    const tab = this.tabs.find((t) => t.id === this.activeTabId);
    if (!tab) throw new Error("没有活动的文件标签页");
    return tab;
  }

  private get listing(): FsListing | null {
    return this.tabs.find((t) => t.id === this.activeTabId)?.listing ?? null;
  }

  private get history(): { key: string; display: string }[] {
    return this.activeTab.history;
  }

  private set history(value: { key: string; display: string }[]) {
    this.activeTab.history = value;
  }

  private get historyIndex(): number {
    return this.activeTab.historyIndex;
  }

  private set historyIndex(value: number) {
    this.activeTab.historyIndex = value;
  }

  private get selected(): Set<string> {
    return this.activeTab.selected;
  }

  private get lastSelectedIndex(): number {
    return this.activeTab.lastSelectedIndex;
  }

  private set lastSelectedIndex(value: number) {
    this.activeTab.lastSelectedIndex = value;
  }

  private get searchHits(): FsHit[] | null {
    return this.activeTab.searchHits;
  }

  private set searchHits(value: FsHit[] | null) {
    this.activeTab.searchHits = value;
  }

  private get searchQuery(): string {
    return this.activeTab.searchQuery;
  }

  private set searchQuery(value: string) {
    this.activeTab.searchQuery = value;
  }

  private get searchSeq(): number {
    return this.activeTab.searchSeq;
  }

  private set searchSeq(value: number) {
    this.activeTab.searchSeq = value;
  }

  constructor(
    root: HTMLElement,
    private readonly deps: FilePanelDeps,
  ) {
    this.root = root;
    const get = <T extends HTMLElement>(id: string): T => {
      const node = root.querySelector<T>(`#${id}`);
      if (!node) throw new Error(`缺少界面元素 #${id}`);
      return node;
    };
    this.locationsEl = get("files-locations");
    this.tabsEl = get("files-tabs");
    this.pathEl = get("files-path");
    this.pathInput = get<HTMLInputElement>("files-path-input");
    this.searchInput = get<HTMLInputElement>("files-search");
    this.listEl = get("files-list");
    this.previewEl = get("files-preview");
    this.statusEl = get("files-status");
    this.clipboardEl = get("files-clipboard");
    this.headRowEl = get("files-head-row");
    this.btnBack = get<HTMLButtonElement>("btn-files-back");
    this.btnForward = get<HTMLButtonElement>("btn-files-forward");
    this.btnUp = get<HTMLButtonElement>("btn-files-up");
    this.btnHidden = get<HTMLButtonElement>("btn-files-hidden");
    this.btnNewFolder = get<HTMLButtonElement>("btn-files-new-folder");
    this.btnNewFile = get<HTMLButtonElement>("btn-files-new-file");
    this.btnRefresh = get<HTMLButtonElement>("btn-files-refresh");
    this.btnAddFav = get<HTMLButtonElement>("btn-files-add-fav");
    this.btnNewTab = get<HTMLButtonElement>("btn-files-new-tab");

    hydrateIcons(root);
    this.restorePrefs();
    this.bindEvents();
    this.updateHiddenButton();
    this.renderLocations();
    this.renderHeader();
  }

  /** 首次展示时初始化：加载快捷位置并进入上次目录（或主目录）。 */
  init(): Promise<void> {
    if (this.initPromise) return this.initPromise;
    this.initPromise = this.doInit();
    return this.initPromise;
  }

  /** 每次切换到文件页时调用：刷新快捷位置（工作区可能变化）并聚焦列表。 */
  onShow(): void {
    if (!this.initPromise) {
      void this.init();
      return;
    }
    void this.refreshLocations();
    if (!this.listing) void this.init();
    this.listEl.focus({ preventScroll: true });
  }

  private makeTab(key: string, display: string): FileTab {
    return {
      id: ++this.nextTabId,
      key,
      display,
      listing: null,
      history: [],
      historyIndex: -1,
      selected: new Set(),
      lastSelectedIndex: -1,
      searchHits: null,
      searchQuery: "",
      searchSeq: 0,
      loadSeq: 0,
      scrollTop: 0,
      stale: false,
    };
  }

  private readSavedTabs(): { active: number; tabs: { key: string; display: string }[] } | null {
    try {
      const raw = localStorage.getItem(TABS_KEY);
      if (!raw) return null;
      const parsed: unknown = JSON.parse(raw);
      if (!parsed || typeof parsed !== "object") return null;
      const obj = parsed as { active?: unknown; tabs?: unknown };
      if (!Array.isArray(obj.tabs)) return null;
      const tabs = obj.tabs
        .filter(
          (t): t is { key: string; display: string } =>
            !!t &&
            typeof t === "object" &&
            typeof (t as { key?: unknown }).key === "string" &&
            (t as { key: string }).key.length > 0 &&
            typeof (t as { display?: unknown }).display === "string",
        )
        .slice(0, MAX_TABS);
      if (tabs.length === 0) return null;
      const rawActive = typeof obj.active === "number" ? Math.floor(obj.active) : 0;
      const active = Math.min(Math.max(0, rawActive), tabs.length - 1);
      return { active, tabs };
    } catch {
      return null;
    }
  }

  private saveTabs(): void {
    try {
      const persisted = this.tabs.filter((tab) => tab.key);
      if (persisted.length === 0) return;
      const activeIdx = persisted.findIndex((tab) => tab.id === this.activeTabId);
      localStorage.setItem(
        TABS_KEY,
        JSON.stringify({
          active: activeIdx < 0 ? 0 : activeIdx,
          tabs: persisted.map((tab) => ({ key: tab.key, display: tab.display })),
        }),
      );
    } catch {
      // 忽略本地存储失败
    }
  }

  private async doInit(): Promise<void> {
    await this.refreshLocations();
    const saved = this.readSavedTabs();
    if (saved) {
      for (const item of saved.tabs) this.tabs.push(this.makeTab(item.key, item.display));
      const active = Math.min(Math.max(0, saved.active), this.tabs.length - 1);
      this.activeTabId = this.tabs[active].id;
      this.showActiveTab();
      const results = await Promise.all(
        this.tabs.map((tab) => this.load({ pathKey: tab.key }, {}, tab)),
      );
      const failed = this.tabs.filter((_, index) => !results[index]);
      if (failed.length > 0) {
        const activeFailed = failed.some((tab) => tab.id === this.activeTabId);
        this.tabs = this.tabs.filter((tab) => !failed.includes(tab));
        if (this.tabs.length === 0) {
          const tab = this.makeTab("", "");
          this.tabs.push(tab);
          this.activeTabId = tab.id;
          const fallback = this.locations[0]?.key;
          this.showActiveTab();
          await this.load(fallback ? { pathKey: fallback } : {});
        } else if (activeFailed) {
          this.activeTabId = this.tabs[0].id;
          this.showActiveTab();
          const fallback = this.locations[0]?.key;
          await this.load(fallback ? { pathKey: fallback } : {});
        } else {
          this.renderTabs();
          this.saveTabs();
        }
      }
      return;
    }
    let lastKey: string | null = null;
    try {
      lastKey = localStorage.getItem(LAST_DIR_KEY);
    } catch {
      // 忽略本地存储失败
    }
    const tab = this.makeTab("", "");
    this.tabs.push(tab);
    this.activeTabId = tab.id;
    const ok = lastKey ? await this.load({ pathKey: lastKey }) : false;
    if (!ok) {
      const fallback = this.locations[0]?.key;
      await this.load(fallback ? { pathKey: fallback } : {});
    }
  }

  private restorePrefs(): void {
    try {
      this.includeHidden = localStorage.getItem(HIDDEN_KEY) === "1";
      const savedSort = localStorage.getItem(SORT_KEY);
      if (savedSort) {
        const [key, dir] = savedSort.split(":");
        if (key === "name" || key === "size" || key === "modified" || key === "type") {
          this.sortKey = key;
          this.sortAsc = dir !== "desc";
        }
      }
      const favRaw = localStorage.getItem(FAVORITES_KEY);
      if (favRaw) {
        const parsed: unknown = JSON.parse(favRaw);
        if (Array.isArray(parsed)) {
          this.favorites = parsed
            .filter(
              (f): f is Favorite =>
                !!f &&
                typeof f === "object" &&
                typeof (f as Favorite).key === "string" &&
                typeof (f as Favorite).display === "string",
            )
            .map((f) => ({
              key: f.key,
              display: f.display,
              label: typeof f.label === "string" && f.label ? f.label : lastSegment(f.display),
            }));
        }
      }
    } catch {
      // 忽略本地存储失败
    }
  }

  private bindEvents(): void {
    this.btnBack.addEventListener("click", () => this.goBack());
    this.btnForward.addEventListener("click", () => this.goForward());
    this.btnUp.addEventListener("click", () => this.goUp());
    this.btnRefresh.addEventListener("click", () => void this.refresh());
    this.btnNewFolder.addEventListener("click", () => void this.createEntry(true));
    this.btnNewFile.addEventListener("click", () => void this.createEntry(false));
    this.btnHidden.addEventListener("click", () => this.toggleHidden());
    this.btnAddFav.addEventListener("click", () => this.addFavorite());
    this.btnNewTab.addEventListener("click", () => this.newTab());

    this.headRowEl.querySelectorAll<HTMLButtonElement>("[data-sort]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const key = btn.dataset.sort;
        if (key === "name" || key === "size" || key === "modified" || key === "type") {
          this.setSort(key);
        }
      });
    });

    this.pathEl.addEventListener("dblclick", () => this.startPathEdit());
    this.pathEl.addEventListener("click", (ev) => {
      if (ev.target === this.pathEl) this.startPathEdit();
    });
    this.pathInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        ev.stopPropagation();
        this.commitPathEdit();
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        this.cancelPathEdit();
      }
    });
    this.pathInput.addEventListener("blur", () => {
      if (!this.pathInput.hidden) this.cancelPathEdit();
    });

    this.searchInput.addEventListener("input", () => this.onSearchInput());
    this.searchInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        void this.runSearch();
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        this.clearSearch();
        this.searchInput.blur();
        this.listEl.focus({ preventScroll: true });
      }
    });

    this.listEl.addEventListener("contextmenu", (ev) => {
      const target = ev.target as HTMLElement | null;
      if (target?.closest(".files-row")) return;
      ev.preventDefault();
      if (this.selected.size > 0) {
        this.selected.clear();
        this.updateSelectionUi();
      }
      this.showBlankMenu(ev);
    });

    // 拖到列表空白处：移动到当前目录
    this.listEl.addEventListener("dragover", (ev) => {
      if (!this.dragPayload) return;
      const target = ev.target as HTMLElement | null;
      if (target?.closest(".files-row")) return;
      ev.preventDefault();
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = ev.altKey ? "copy" : "move";
      this.listEl.classList.add("drop-target");
    });
    this.listEl.addEventListener("dragleave", (ev) => {
      if (!this.listEl.contains(ev.relatedTarget as Node | null)) {
        this.listEl.classList.remove("drop-target");
      }
    });
    this.listEl.addEventListener("drop", (ev) => {
      if (!this.dragPayload) return;
      const target = ev.target as HTMLElement | null;
      if (target?.closest(".files-row")) return;
      ev.preventDefault();
      this.listEl.classList.remove("drop-target");
      if (this.listing) void this.performDrop(this.listing.key, ev.altKey);
    });

    window.addEventListener("keydown", (ev) => this.onKeyDown(ev));
  }

  // ---------- 数据加载与导航 ----------

  private async refreshLocations(): Promise<void> {
    try {
      this.locations = await api.fsLocations();
    } catch {
      // 保持旧列表
    }
    this.renderLocations();
    if (this.tabs.length > 0) this.renderTabs();
  }

  private async load(
    params: { pathKey?: string; typedPath?: string },
    opts: { push?: boolean; selectKey?: string } = {},
    tab: FileTab = this.activeTab,
  ): Promise<boolean> {
    const seq = ++tab.loadSeq;
    try {
      const res = await api.fsList({ ...params, includeHidden: this.includeHidden });
      if (seq !== tab.loadSeq) return false;
      tab.key = res.key;
      tab.display = res.display;
      tab.listing = res;
      tab.searchSeq++;
      tab.searchHits = null;
      tab.searchQuery = "";
      tab.selected.clear();
      tab.lastSelectedIndex = -1;
      tab.stale = false;
      if (opts.selectKey && res.entries.some((e) => e.key === opts.selectKey)) {
        tab.selected.add(opts.selectKey);
      }
      if (opts.push !== false) {
        this.pushHistoryTo(tab, res.key, res.display);
        tab.scrollTop = 0;
      }
      if (tab === this.activeTab) {
        this.saveLastDir(res.key);
        window.clearTimeout(this.searchTimer);
        this.cancelPathEdit();
        this.searchInput.value = tab.searchQuery;
        this.renderAll();
        this.listEl.scrollTop = tab.scrollTop;
        if (opts.selectKey) this.scrollSelectedIntoView();
      } else if (this.tabs.includes(tab)) {
        this.renderTabs();
      }
      this.saveTabs();
      return true;
    } catch (err) {
      if (seq === tab.loadSeq && tab === this.activeTab) this.deps.toast(String(err));
      return false;
    }
  }

  private pushHistoryTo(tab: FileTab, key: string, display: string): void {
    if (tab.history[tab.historyIndex]?.key === key) return;
    tab.history = tab.history.slice(0, tab.historyIndex + 1);
    tab.history.push({ key, display });
    if (tab.history.length > 100) tab.history.shift();
    tab.historyIndex = tab.history.length - 1;
  }

  private saveLastDir(key: string): void {
    try {
      localStorage.setItem(LAST_DIR_KEY, key);
    } catch {
      // 忽略本地存储失败
    }
  }

  private goBack(): void {
    if (this.historyIndex <= 0) return;
    this.historyIndex--;
    const entry = this.history[this.historyIndex];
    void this.load({ pathKey: entry.key }, { push: false });
  }

  private goForward(): void {
    if (this.historyIndex >= this.history.length - 1) return;
    this.historyIndex++;
    const entry = this.history[this.historyIndex];
    void this.load({ pathKey: entry.key }, { push: false });
  }

  private goUp(): void {
    const parent = this.listing?.parentKey;
    if (parent) void this.load({ pathKey: parent });
  }

  private async refresh(selectKey?: string): Promise<void> {
    const tab = this.activeTab;
    if (!tab.listing) return;
    tab.scrollTop = this.listEl.scrollTop;
    if (tab.searchQuery.trim()) {
      await this.searchInTab(tab, tab.searchQuery);
      return;
    }
    await this.load(
      { pathKey: tab.listing.key },
      { push: false, selectKey: selectKey ?? this.singleSelectedKey() ?? undefined },
    );
  }

  // ---------- 标签页 ----------

  private showActiveTab(): void {
    const tab = this.activeTab;
    this.closeMenu();
    this.cancelPathEdit();
    this.searchInput.value = tab.searchQuery;
    this.renderAll();
    this.listEl.scrollTop = tab.scrollTop;
  }

  private syncTabContent(tab: FileTab): void {
    if (tab.id !== this.activeTabId) return;
    if (!tab.key) return;
    if (tab.listing === null) {
      void this.load({ pathKey: tab.key }, {}, tab);
    } else if (tab.stale) {
      tab.stale = false;
      if (tab.searchQuery.trim()) void this.searchInTab(tab, tab.searchQuery);
      else void this.load({ pathKey: tab.key }, { push: false }, tab);
    }
  }

  private switchTab(id: number): void {
    if (id === this.activeTabId) {
      this.listEl.focus({ preventScroll: true });
      return;
    }
    const next = this.tabs.find((tab) => tab.id === id);
    if (!next) return;
    const prev = this.activeTab;
    prev.scrollTop = this.listEl.scrollTop;
    window.clearTimeout(this.searchTimer);
    this.previewSeq++;
    this.activeTabId = id;
    this.showActiveTab();
    if (next.key) this.saveLastDir(next.key);
    this.syncTabContent(next);
    this.saveTabs();
    this.listEl.focus({ preventScroll: true });
  }

  private closedFallback(): void {
    const next = this.tabs.find((tab) => tab.id === this.activeTabId);
    if (!next) return;
    this.showActiveTab();
    this.syncTabContent(next);
    if (next.key) this.saveLastDir(next.key);
  }

  private closeTab(id: number): void {
    if (this.tabs.length <= 1) return;
    const idx = this.tabs.findIndex((tab) => tab.id === id);
    if (idx < 0) return;
    const closing = this.tabs[idx];
    if (closing.id === this.activeTabId) {
      this.tabs.splice(idx, 1);
      const next = this.tabs[Math.min(idx, this.tabs.length - 1)];
      this.activeTabId = next.id;
      window.clearTimeout(this.searchTimer);
      this.previewSeq++;
      this.closedFallback();
      this.listEl.focus({ preventScroll: true });
    } else {
      closing.loadSeq++;
      this.tabs.splice(idx, 1);
      this.renderTabs();
    }
    this.saveTabs();
  }

  private closeActiveTab(): void {
    this.closeTab(this.activeTabId);
  }

  private cycleTab(delta: number): void {
    if (this.tabs.length <= 1) return;
    const idx = this.tabs.findIndex((tab) => tab.id === this.activeTabId);
    const next = (idx + delta + this.tabs.length) % this.tabs.length;
    this.switchTab(this.tabs[next].id);
  }

  private newTab(): void {
    if (this.tabs.length >= MAX_TABS) {
      this.deps.toast(`最多同时打开 ${MAX_TABS} 个标签页`);
      return;
    }
    const cur = this.activeTab;
    cur.scrollTop = this.listEl.scrollTop;
    window.clearTimeout(this.searchTimer);
    const tab = this.makeTab("", "");
    this.tabs.push(tab);
    const fromKey = cur.key;
    this.activeTabId = tab.id;
    this.showActiveTab();
    this.saveTabs();
    void this.load(fromKey ? { pathKey: fromKey } : {}, {}, tab);
    this.listEl.focus({ preventScroll: true });
  }

  /** 在新标签页打开目录；activate=false 时在后台打开（中键） */
  private openInNewTab(pathKey: string, activate = true): void {
    if (this.tabs.length >= MAX_TABS) {
      this.deps.toast(`最多同时打开 ${MAX_TABS} 个标签页`);
      return;
    }
    const cur = this.activeTab;
    if (!cur.listing) {
      void this.load({ pathKey });
      return;
    }
    if (activate) cur.scrollTop = this.listEl.scrollTop;
    window.clearTimeout(this.searchTimer);
    const tab = this.makeTab("", "");
    this.tabs.push(tab);
    if (activate) {
      this.activeTabId = tab.id;
      this.showActiveTab();
    }
    void this.load({ pathKey }, {}, tab);
    this.renderTabs();
    this.saveTabs();
    if (activate) this.listEl.focus({ preventScroll: true });
  }

  private markTabsStale(keys: string[]): void {
    const affected = new Set(keys);
    for (const tab of this.tabs) {
      if (tab.id !== this.activeTabId && tab.listing && affected.has(tab.listing.key)) {
        tab.stale = true;
      }
    }
  }

  private markAllTabsStale(): void {
    for (const tab of this.tabs) {
      if (tab.id !== this.activeTabId && tab.listing) tab.stale = true;
    }
  }

  private tabLabel(tab: FileTab): string {
    if (!tab.key) return "新标签页";
    const loc = this.locations.find((l) => l.key === tab.key);
    if (loc) return loc.label;
    const fav = this.favorites.find((f) => f.key === tab.key);
    if (fav) return fav.label;
    if (!tab.display) return "…";
    return lastSegment(tab.display) || tab.display;
  }

  private tabIcon(tab: FileTab): string {
    const loc = this.locations.find((l) => l.key === tab.key);
    if (loc) return LOC_ICONS[loc.id] ?? "folder";
    if (this.favorites.some((f) => f.key === tab.key)) return "star";
    return "folder";
  }

  private renderTabs(): void {
    this.tabsEl.innerHTML = "";
    for (const tab of this.tabs) {
      const el = document.createElement("div");
      el.className = "files-tab" + (tab.id === this.activeTabId ? " active" : "");
      el.dataset.tabId = String(tab.id);
      el.setAttribute("role", "tab");
      el.setAttribute("aria-selected", tab.id === this.activeTabId ? "true" : "false");
      el.title = tab.display || "新标签页";
      const ico = document.createElement("span");
      ico.className = "ico";
      ico.innerHTML = icons[this.tabIcon(tab)] ?? "";
      const label = document.createElement("span");
      label.className = "files-tab-label";
      label.textContent = this.tabLabel(tab);
      el.append(ico, label);
      if (this.tabs.length > 1) {
        const close = document.createElement("button");
        close.className = "files-tab-close";
        close.type = "button";
        close.title = "关闭标签页 (⌘W)";
        close.textContent = "×";
        close.addEventListener("click", (ev) => {
          ev.stopPropagation();
          this.closeTab(tab.id);
        });
        el.append(close);
      }
      el.addEventListener("click", () => this.switchTab(tab.id));
      el.addEventListener("mousedown", (ev) => {
        if (ev.button === 1) ev.preventDefault();
      });
      el.addEventListener("auxclick", (ev) => {
        if (ev.button === 1) {
          ev.preventDefault();
          this.closeTab(tab.id);
        }
      });
      el.addEventListener("dragover", (ev) => {
        if (!this.dragPayload || !tab.key) return;
        ev.preventDefault();
        if (ev.dataTransfer) ev.dataTransfer.dropEffect = ev.altKey ? "copy" : "move";
        el.classList.add("drop-target");
      });
      el.addEventListener("dragleave", () => el.classList.remove("drop-target"));
      el.addEventListener("drop", (ev) => {
        if (!this.dragPayload || !tab.key) return;
        ev.preventDefault();
        ev.stopPropagation();
        el.classList.remove("drop-target");
        void this.performDrop(tab.key, ev.altKey);
      });
      this.tabsEl.append(el);
    }
  }

  // ---------- 渲染 ----------

  private renderAll(): void {
    this.renderLocations();
    this.renderTabs();
    this.renderPath();
    this.renderHeader();
    this.renderList();
    this.renderPreview();
    this.renderStatus();
    this.updateToolbar();
  }

  private renderLocations(): void {
    this.locationsEl.innerHTML = "";
    const sectionTitle = (text: string): HTMLElement => {
      const el = document.createElement("div");
      el.className = "files-loc-section";
      el.textContent = text;
      return el;
    };
    if (this.locations.length > 0) {
      this.locationsEl.append(sectionTitle("快捷位置"));
      for (const loc of this.locations) {
        this.locationsEl.append(this.locationButton(loc.label, loc.key, loc.id, loc.display));
      }
    }
    if (this.favorites.length > 0) {
      this.locationsEl.append(sectionTitle("收藏"));
      for (const fav of this.favorites) {
        this.locationsEl.append(this.locationButton(fav.label, fav.key, "favorite", fav.display));
      }
    }
  }

  private locationButton(
    label: string,
    key: string,
    iconId: string,
    display: string,
  ): HTMLButtonElement {
    const btn = document.createElement("button");
    btn.className = "files-loc";
    btn.dataset.key = key;
    btn.classList.toggle("active", this.listing?.key === key);
    btn.title = display;
    const ico = document.createElement("span");
    ico.className = "ico";
    ico.innerHTML = icons[LOC_ICONS[iconId] ?? "folder"] ?? "";
    const text = document.createElement("span");
    text.className = "files-loc-label";
    text.textContent = label;
    btn.append(ico, text);

    btn.addEventListener("click", (ev) => {
      if (ev.metaKey || ev.ctrlKey) this.openInNewTab(key);
      else void this.load({ pathKey: key });
    });
    btn.addEventListener("mousedown", (ev) => {
      if (ev.button === 1) ev.preventDefault();
    });
    btn.addEventListener("auxclick", (ev) => {
      if (ev.button === 1) {
        ev.preventDefault();
        this.openInNewTab(key, false);
      }
    });
    btn.addEventListener("contextmenu", (ev) => {
      ev.preventDefault();
      this.showLocationMenu(ev, { key, display, label }, iconId === "favorite");
    });
    btn.addEventListener("dragover", (ev) => {
      if (!this.dragPayload) return;
      ev.preventDefault();
      if (ev.dataTransfer) ev.dataTransfer.dropEffect = ev.altKey ? "copy" : "move";
      btn.classList.add("drop-target");
    });
    btn.addEventListener("dragleave", () => btn.classList.remove("drop-target"));
    btn.addEventListener("drop", (ev) => {
      if (!this.dragPayload) return;
      ev.preventDefault();
      btn.classList.remove("drop-target");
      void this.performDrop(key, ev.altKey);
    });
    return btn;
  }

  private renderPath(): void {
    if (!this.pathInput.hidden) return;
    this.pathEl.innerHTML = "";
    const listing = this.listing;
    if (!listing) return;
    listing.crumbs.forEach((crumb, index) => {
      if (index > 0) {
        const sep = document.createElement("span");
        sep.className = "files-crumb-sep";
        sep.innerHTML = icons["chevron-right"] ?? "";
        this.pathEl.append(sep);
      }
      const btn = document.createElement("button");
      btn.className = "files-crumb";
      btn.dataset.key = crumb.key;
      btn.textContent = crumb.name;
      btn.title = crumb.name;
      btn.addEventListener("click", () => void this.load({ pathKey: crumb.key }));
      btn.addEventListener("dragover", (ev) => {
        if (!this.dragPayload) return;
        ev.preventDefault();
        if (ev.dataTransfer) ev.dataTransfer.dropEffect = ev.altKey ? "copy" : "move";
        btn.classList.add("drop-target");
      });
      btn.addEventListener("dragleave", () => btn.classList.remove("drop-target"));
      btn.addEventListener("drop", (ev) => {
        if (!this.dragPayload) return;
        ev.preventDefault();
        btn.classList.remove("drop-target");
        void this.performDrop(crumb.key, ev.altKey);
      });
      this.pathEl.append(btn);
    });
  }

  private renderHeader(): void {
    this.headRowEl.querySelectorAll<HTMLButtonElement>("[data-sort]").forEach((btn) => {
      const key = btn.dataset.sort as SortKey;
      const active = key === this.sortKey;
      btn.classList.toggle("active", active);
      btn.textContent = SORT_LABELS[key];
      if (active) {
        const arrow = document.createElement("span");
        arrow.className = "sort-arrow";
        arrow.textContent = this.sortAsc ? "↑" : "↓";
        btn.append(arrow);
      }
    });
  }

  private sortedEntries(): FsEntry[] {
    const entries = [...(this.listing?.entries ?? [])];
    const dir = this.sortAsc ? 1 : -1;
    const byName = (a: { name: string }, b: { name: string }): number =>
      a.name.localeCompare(b.name, "zh-CN", { numeric: true, sensitivity: "base" });
    entries.sort((a, b) => {
      if (a.isDir !== b.isDir) return a.isDir ? -1 : 1;
      let cmp = 0;
      switch (this.sortKey) {
        case "size":
          cmp = (a.size ?? 0) - (b.size ?? 0);
          break;
        case "modified":
          cmp = (a.modifiedMs ?? 0) - (b.modifiedMs ?? 0);
          break;
        case "type":
          cmp = extOf(a.name).localeCompare(extOf(b.name));
          break;
        default:
          cmp = 0;
      }
      if (cmp === 0) cmp = byName(a, b);
      return cmp * dir;
    });
    return entries;
  }

  private items(): RowItem[] {
    if (this.searchHits !== null) {
      return this.searchHits.map((hit) => ({
        name: hit.name,
        key: hit.key,
        isDir: hit.isDir,
        isSymlink: false,
        size: hit.size,
        modifiedMs: hit.modifiedMs,
        createdMs: null,
        mode: "",
        relDir: hit.relDir,
        fromSearch: true,
      }));
    }
    return this.sortedEntries().map((entry) => ({
      name: entry.name,
      key: entry.key,
      isDir: entry.isDir,
      isSymlink: entry.isSymlink,
      size: entry.size,
      modifiedMs: entry.modifiedMs,
      createdMs: entry.createdMs,
      mode: entry.mode,
      relDir: "",
      fromSearch: false,
    }));
  }

  private renderList(): void {
    this.closeMenu();
    this.listEl.innerHTML = "";
    const items = this.items();
    if (items.length === 0) {
      const empty = document.createElement("div");
      empty.className = "files-empty";
      const ico = document.createElement("span");
      ico.className = "ico big";
      ico.innerHTML = icons[this.searchHits !== null ? "search" : "folder"] ?? "";
      const text = document.createElement("div");
      if (this.searchHits !== null) {
        text.textContent = `没有找到匹配“${this.searchQuery}”的文件或文件夹`;
      } else if (this.listing) {
        text.textContent = "这个文件夹是空的";
      } else {
        text.textContent = "正在读取…";
      }
      empty.append(ico, text);
      this.listEl.append(empty);
      return;
    }
    const frag = document.createDocumentFragment();
    items.forEach((item, index) => frag.append(this.buildRow(item, index)));
    this.listEl.append(frag);
  }

  private buildRow(item: RowItem, index: number): HTMLElement {
    const row = document.createElement("div");
    row.className =
      "files-row" + (item.isDir ? " dir" : "") + (!item.isDir && isImageName(item.name) ? " image" : "");
    row.dataset.key = item.key;
    row.dataset.index = String(index);
    row.draggable = true;
    row.title = item.name;
    if (this.selected.has(item.key)) row.classList.add("selected");
    if (this.clipboard?.mode === "cut" && this.clipboard.items.some((c) => c.key === item.key)) {
      row.classList.add("cut");
    }

    const nameCell = document.createElement("div");
    nameCell.className = "files-name-cell";
    const ico = document.createElement("span");
    ico.className = "ico";
    ico.innerHTML = icons[iconFor(item)] ?? "";
    const wrap = document.createElement("div");
    wrap.className = "files-name-wrap";
    const name = document.createElement("span");
    name.className = "files-name";
    name.textContent = item.name;
    wrap.append(name);
    if (item.fromSearch && item.relDir) {
      const rel = document.createElement("span");
      rel.className = "files-rel";
      rel.textContent = item.relDir;
      wrap.append(rel);
    }
    nameCell.append(ico, wrap);

    const size = document.createElement("div");
    size.className = "files-size";
    size.textContent = fmtSize(item.size);
    const modified = document.createElement("div");
    modified.className = "files-modified";
    modified.textContent = fmtTime(item.modifiedMs);
    const type = document.createElement("div");
    type.className = "files-type";
    type.textContent = typeLabel(item);
    row.append(nameCell, size, modified, type);

    row.addEventListener("click", (ev) => this.onRowClick(ev, index, item));
    row.addEventListener("dblclick", () => this.openEntry(item));
    if (item.isDir) {
      row.addEventListener("mousedown", (ev) => {
        if (ev.button === 1) ev.preventDefault();
      });
      row.addEventListener("auxclick", (ev) => {
        if (ev.button === 1) {
          ev.preventDefault();
          this.openInNewTab(item.key, false);
        }
      });
    }
    row.addEventListener("contextmenu", (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      if (!this.selected.has(item.key)) {
        this.selected.clear();
        this.selected.add(item.key);
        this.lastSelectedIndex = index;
        this.updateSelectionUi();
      }
      this.showItemMenu(ev, item);
    });

    row.addEventListener("dragstart", (ev) => {
      if (!this.selected.has(item.key)) {
        this.selected.clear();
        this.selected.add(item.key);
        this.lastSelectedIndex = index;
        this.updateSelectionUi();
      }
      const keys = [...this.selected];
      this.dragPayload = { keys, sourceDirKey: this.listing?.key ?? "" };
      row.classList.add("dragging");
      if (ev.dataTransfer) {
        ev.dataTransfer.effectAllowed = "copyMove";
        ev.dataTransfer.setData("application/x-devpad-files", "1");
        ev.dataTransfer.setData("text/plain", item.name);
      }
    });
    row.addEventListener("dragend", () => {
      this.dragPayload = null;
      row.classList.remove("dragging");
      this.clearDropStyles();
    });

    if (item.isDir) {
      row.addEventListener("dragover", (ev) => {
        if (!this.dragPayload) return;
        ev.preventDefault();
        ev.stopPropagation();
        if (ev.dataTransfer) ev.dataTransfer.dropEffect = ev.altKey ? "copy" : "move";
        row.classList.add("drop-target");
      });
      row.addEventListener("dragleave", (ev) => {
        if (!row.contains(ev.relatedTarget as Node | null)) row.classList.remove("drop-target");
      });
      row.addEventListener("drop", (ev) => {
        if (!this.dragPayload) return;
        ev.preventDefault();
        ev.stopPropagation();
        row.classList.remove("drop-target");
        void this.performDrop(item.key, ev.altKey);
      });
    }
    return row;
  }

  private renderPreview(): void {
    const seq = ++this.previewSeq;
    this.previewEl.innerHTML = "";
    const chosen = this.selectedItems();

    if (chosen.length === 0) {
      const listing = this.listing;
      this.previewEl.append(
        this.previewHead("folder", listing ? lastSegment(listing.display) : "本地文件", "文件夹", "dir"),
      );
      if (listing) {
        const meta = document.createElement("div");
        meta.className = "files-preview-meta";
        this.addMeta(meta, "项目", `${listing.entries.length} 项`);
        this.addMeta(meta, "路径", listing.display, true);
        this.previewEl.append(meta);
      }
      const content = document.createElement("div");
      content.className = "files-preview-content";
      const hint = document.createElement("div");
      hint.className = "files-preview-placeholder";
      hint.textContent =
        "选择一个文件查看预览与详细信息；双击文件用系统默认应用打开，双击文件夹进入。\n\n右键可新建、重命名、复制、粘贴、移到废纸篓等。";
      content.append(hint);
      this.previewEl.append(content);
      return;
    }

    if (chosen.length > 1) {
      const total = chosen.reduce((sum, i) => sum + (i.isDir ? 0 : (i.size ?? 0)), 0);
      const hasDir = chosen.some((i) => i.isDir);
      this.previewEl.append(
        this.previewHead(
          "layers",
          `已选择 ${chosen.length} 项`,
          total > 0 ? `合计 ${fmtSize(total)}${hasDir ? "（含文件夹）" : ""}` : "含文件夹",
          "",
        ),
      );
      const content = document.createElement("div");
      content.className = "files-preview-content";
      const list = document.createElement("div");
      list.className = "files-preview-list";
      for (const item of chosen.slice(0, 60)) {
        const row = document.createElement("div");
        row.className = "files-preview-list-item";
        const ico = document.createElement("span");
        ico.className = "ico";
        ico.innerHTML = icons[iconFor(item)] ?? "";
        const name = document.createElement("span");
        name.textContent = item.name;
        row.append(ico, name);
        list.append(row);
      }
      content.append(list);
      if (chosen.length > 60) {
        const more = document.createElement("div");
        more.className = "files-preview-placeholder";
        more.textContent = `…以及其余 ${chosen.length - 60} 项`;
        content.append(more);
      }
      this.previewEl.append(content);
      return;
    }

    const item = chosen[0];
    const iconClass = item.isDir ? "dir" : isImageName(item.name) ? "image" : "";
    this.previewEl.append(this.previewHead(iconFor(item), item.name, typeLabel(item), iconClass));

    const meta = document.createElement("div");
    meta.className = "files-preview-meta";
    this.addMeta(meta, "类型", typeLabel(item) + (item.isSymlink ? "（符号链接）" : ""));
    this.addMeta(meta, "大小", item.isDir ? "—" : fmtSize(item.size));
    this.addMeta(meta, "修改时间", fmtTimeFull(item.modifiedMs));
    if (item.createdMs != null) this.addMeta(meta, "创建时间", fmtTimeFull(item.createdMs));
    if (item.mode) this.addMeta(meta, "权限", item.mode, true);
    this.addMeta(meta, "位置", this.itemDirDisplay(item), true);
    this.previewEl.append(meta);

    const content = document.createElement("div");
    content.className = "files-preview-content";
    this.previewEl.append(content);

    if (item.isDir) {
      const hint = document.createElement("div");
      hint.className = "files-preview-placeholder";
      hint.textContent = "文件夹。双击或按 Enter 打开。";
      content.append(hint);
      return;
    }

    const loading = document.createElement("div");
    loading.className = "files-preview-placeholder";
    loading.textContent = "读取预览中…";
    content.append(loading);

    void api
      .fsPreview(item.key)
      .then((p) => {
        if (seq !== this.previewSeq) return;
        content.innerHTML = "";
        this.renderPreviewBody(content, p, item);
      })
      .catch((err) => {
        if (seq !== this.previewSeq) return;
        content.innerHTML = "";
        const fail = document.createElement("div");
        fail.className = "files-preview-placeholder";
        fail.textContent = `无法预览：${String(err)}`;
        content.append(fail);
      });
  }

  private previewHead(
    iconName: string,
    title: string,
    sub: string,
    iconClass: string,
  ): HTMLElement {
    const head = document.createElement("div");
    head.className = "files-preview-head";
    const ico = document.createElement("span");
    ico.className = "files-preview-ico" + (iconClass ? ` ${iconClass}` : "");
    const inner = document.createElement("span");
    inner.className = "ico";
    inner.innerHTML = icons[iconName] ?? "";
    ico.append(inner);
    const text = document.createElement("div");
    text.className = "files-preview-headtext";
    const t = document.createElement("div");
    t.className = "files-preview-title";
    t.textContent = title;
    const s = document.createElement("div");
    s.className = "files-preview-sub";
    s.textContent = sub;
    text.append(t, s);
    head.append(ico, text);
    return head;
  }

  private addMeta(meta: HTMLElement, label: string, value: string, mono = false): void {
    const l = document.createElement("span");
    l.className = "files-meta-label";
    l.textContent = label;
    const v = document.createElement("span");
    v.className = "files-meta-value" + (mono ? " mono" : "");
    v.textContent = value;
    meta.append(l, v);
  }

  private renderPreviewBody(container: HTMLElement, p: FsPreview, item: RowItem): void {
    if (p.kind === "image") {
      if (p.dataUrl) {
        const img = document.createElement("img");
        img.className = "files-preview-img";
        img.src = p.dataUrl;
        img.alt = item.name;
        container.append(img);
      } else {
        const note = document.createElement("div");
        note.className = "files-preview-placeholder";
        note.textContent = `图片较大（${fmtSize(p.size)}），超过 4 MB 无法预览。双击用系统应用打开。`;
        container.append(note);
      }
      return;
    }
    if (p.kind === "binary") {
      const note = document.createElement("div");
      note.className = "files-preview-placeholder";
      note.textContent = `二进制文件（${fmtSize(p.size)}），无法预览内容。双击用系统默认应用打开。`;
      container.append(note);
      return;
    }
    if (p.kind === "text") {
      const enc = p.encoding ? `${p.encoding}${p.hasBom ? "（带 BOM）" : ""}` : "";
      const noteText = p.truncated ? `${enc} · 文件较大，仅显示前 64 KB` : enc;
      if (noteText) {
        const note = document.createElement("div");
        note.className = "files-preview-note" + (p.truncated ? " warn" : "");
        note.textContent = noteText;
        container.append(note);
      }
      const text = p.text ?? "";
      if (text.length === 0) {
        const empty = document.createElement("div");
        empty.className = "files-preview-placeholder";
        empty.textContent = "空文件";
        container.append(empty);
      } else {
        const pre = document.createElement("pre");
        pre.className = "files-preview-text";
        pre.textContent = text;
        container.append(pre);
      }
      return;
    }
    const note = document.createElement("div");
    note.className = "files-preview-placeholder";
    note.textContent = "文件夹，双击打开。";
    container.append(note);
  }

  private itemDirDisplay(item: RowItem): string {
    const base = this.listing?.display ?? "";
    if (!item.fromSearch) return base || "/";
    return item.relDir ? joinDisplay(base, item.relDir) : base || "/";
  }

  private itemPath(item: RowItem): string {
    return joinDisplay(this.itemDirDisplay(item), item.name);
  }

  private renderStatus(): void {
    const items = this.items();
    let text =
      this.searchHits !== null
        ? `搜索“${this.searchQuery}”：${items.length} 个结果`
        : `${items.length} 个项目`;
    if (this.selected.size > 0) {
      const chosen = this.selectedItems();
      const total = chosen.reduce((sum, i) => sum + (i.isDir ? 0 : (i.size ?? 0)), 0);
      const hasDir = chosen.some((i) => i.isDir);
      text += ` · 已选择 ${chosen.length} 项`;
      if (total > 0) text += `（${fmtSize(total)}${hasDir ? "，含文件夹" : ""}）`;
      else if (hasDir) text += "（含文件夹）";
    }
    this.statusEl.textContent = text;
    this.clipboardEl.textContent = this.clipboard
      ? `剪贴板：${this.clipboard.mode === "copy" ? "复制" : "剪切"} ${this.clipboard.items.length} 项`
      : "";
  }

  private updateToolbar(): void {
    this.btnBack.disabled = this.historyIndex <= 0;
    this.btnForward.disabled = this.historyIndex >= this.history.length - 1;
    this.btnUp.disabled = !this.listing?.parentKey;
  }

  private updateHiddenButton(): void {
    this.btnHidden.innerHTML = icons[this.includeHidden ? "eye-off" : "eye"] ?? "";
    this.btnHidden.classList.toggle("active", this.includeHidden);
    this.btnHidden.title = this.includeHidden ? "隐藏隐藏文件" : "显示隐藏文件";
  }

  private updateSelectionUi(): void {
    this.listEl.querySelectorAll<HTMLElement>(".files-row").forEach((row) => {
      row.classList.toggle("selected", this.selected.has(row.dataset.key ?? ""));
    });
    this.renderPreview();
    this.renderStatus();
  }

  private scrollSelectedIntoView(): void {
    const key = this.singleSelectedKey();
    if (!key) return;
    const row = this.listEl.querySelector<HTMLElement>(`.files-row[data-key="${key}"]`);
    row?.scrollIntoView({ block: "nearest" });
  }

  // ---------- 选择 ----------

  private selectedItems(): RowItem[] {
    return this.items().filter((item) => this.selected.has(item.key));
  }

  private singleSelected(): RowItem | null {
    const items = this.selectedItems();
    return items.length === 1 ? items[0] : null;
  }

  private singleSelectedKey(): string | null {
    if (this.selected.size !== 1) return null;
    return [...this.selected][0] ?? null;
  }

  private onRowClick(ev: MouseEvent, index: number, item: RowItem): void {
    if (ev.shiftKey && this.lastSelectedIndex >= 0) {
      const items = this.items();
      const anchor = Math.min(this.lastSelectedIndex, items.length - 1);
      const [a, b] = [Math.min(anchor, index), Math.max(anchor, index)];
      if (!(ev.metaKey || ev.ctrlKey)) this.selected.clear();
      for (let i = a; i <= b; i++) this.selected.add(items[i].key);
    } else if (ev.metaKey || ev.ctrlKey) {
      if (this.selected.has(item.key)) this.selected.delete(item.key);
      else this.selected.add(item.key);
      this.lastSelectedIndex = index;
    } else {
      this.selected.clear();
      this.selected.add(item.key);
      this.lastSelectedIndex = index;
    }
    this.updateSelectionUi();
  }

  private selectAll(): void {
    const items = this.items();
    this.selected.clear();
    for (const item of items) this.selected.add(item.key);
    this.lastSelectedIndex = items.length - 1;
    this.updateSelectionUi();
  }

  private moveSelection(delta: number, extend: boolean): void {
    const items = this.items();
    if (items.length === 0) return;
    let index = this.lastSelectedIndex;
    if (index < 0 && this.selected.size === 1) {
      index = items.findIndex((i) => this.selected.has(i.key));
    }
    const next =
      index < 0
        ? delta > 0
          ? 0
          : items.length - 1
        : Math.max(0, Math.min(items.length - 1, index + delta));
    if (extend && this.lastSelectedIndex >= 0) {
      const anchor = this.lastSelectedIndex;
      const [a, b] = [Math.min(anchor, next), Math.max(anchor, next)];
      this.selected.clear();
      for (let i = a; i <= b; i++) this.selected.add(items[i].key);
    } else {
      this.selected.clear();
      this.selected.add(items[next].key);
      this.lastSelectedIndex = next;
    }
    this.updateSelectionUi();
    this.scrollSelectedIntoView();
  }

  // ---------- 文件操作 ----------

  private openEntry(item: RowItem): void {
    if (item.isDir) {
      void this.load({ pathKey: item.key });
    } else {
      void this.runAction(() => api.fsOpen(item.key));
    }
  }

  private async runAction(action: () => Promise<void>): Promise<void> {
    try {
      await action();
    } catch (err) {
      this.deps.toast(String(err));
    }
  }

  private async createEntry(isDir: boolean): Promise<void> {
    if (!this.listing) return;
    const dirKey = this.listing.key;
    const name = await askText({
      title: isDir ? "新建文件夹" : "新建文件",
      label: "名称",
      value: isDir ? "新建文件夹" : "untitled.txt",
      placeholder: isDir ? "文件夹名称" : "文件名，例如 note.md",
      confirmText: "创建",
    });
    if (name === null) return;
    const trimmed = name.trim();
    if (!trimmed) return;
    try {
      const created = await api.fsCreate(dirKey, trimmed, isDir);
      this.markTabsStale([dirKey]);
      if (this.searchQuery.trim()) await this.runSearch();
      else await this.refresh(created.key);
      this.deps.toast(isDir ? `已创建文件夹：${created.name}` : `已创建文件：${created.name}`);
    } catch (err) {
      this.deps.toast(String(err));
    }
  }

  private async renameItem(item: RowItem): Promise<void> {
    const dirKey = this.listing?.key ?? "";
    const name = await askText({
      title: "重命名",
      label: "新名称",
      value: item.name,
      confirmText: "重命名",
    });
    if (name === null) return;
    const trimmed = name.trim();
    if (!trimmed || trimmed === item.name) return;
    try {
      const renamed = await api.fsRename(item.key, trimmed);
      if (dirKey) this.markTabsStale([dirKey]);
      if (this.searchQuery.trim()) await this.runSearch();
      else await this.refresh(renamed.key);
      this.deps.toast(`已重命名为：${renamed.name}`);
    } catch (err) {
      this.deps.toast(String(err));
    }
  }

  private setClipboard(mode: "copy" | "cut"): void {
    const items = this.selectedItems();
    if (items.length === 0 || !this.listing) return;
    this.clipboard = {
      mode,
      items: items.map((i) => ({ key: i.key, name: i.name })),
      sourceDirKey: this.listing.key,
    };
    this.renderList();
    this.renderStatus();
    this.deps.toast(mode === "copy" ? `已复制 ${items.length} 项` : `已剪切 ${items.length} 项`);
  }

  private async pasteTo(destDirKey: string): Promise<void> {
    const clip = this.clipboard;
    if (!clip) return;
    const run = (overwrite: boolean) =>
      clip.mode === "copy"
        ? api.fsCopy(
            clip.items.map((i) => i.key),
            destDirKey,
            overwrite,
          )
        : api.fsMove(
            clip.items.map((i) => i.key),
            destDirKey,
            overwrite,
          );
    try {
      let created: FsEntry[];
      try {
        created = await run(false);
      } catch (err) {
        if (!String(err).includes("已存在同名项目")) throw err;
        const names =
          clip.items
            .slice(0, 3)
            .map((i) => i.name)
            .join("、") + (clip.items.length > 3 ? " 等" : "");
        const ok = await confirmAction({
          title: "覆盖同名项目",
          message: `目标文件夹已存在同名项目（${names}），是否覆盖？覆盖后原有内容将无法恢复。`,
          confirmText: "覆盖",
          danger: true,
        });
        if (!ok) return;
        created = await run(true);
      }
      if (clip.mode === "cut") this.clipboard = null;
      this.markTabsStale([destDirKey, clip.sourceDirKey]);
      if (created.length === 0) {
        this.renderStatus();
        this.deps.toast("文件已在当前文件夹中");
        return;
      }
      if (this.searchQuery.trim()) await this.runSearch();
      else await this.refresh(created.length === 1 ? created[0].key : undefined);
      this.deps.toast(clip.mode === "copy" ? `已粘贴 ${created.length} 项` : `已移动 ${created.length} 项`);
    } catch (err) {
      this.deps.toast(String(err));
    }
  }

  private async performDrop(destDirKey: string, copy: boolean): Promise<void> {
    const payload = this.dragPayload;
    this.dragPayload = null;
    this.clearDropStyles();
    if (!payload || payload.keys.length === 0) return;
    const run = (overwrite: boolean) =>
      copy
        ? api.fsCopy(payload.keys, destDirKey, overwrite)
        : api.fsMove(payload.keys, destDirKey, overwrite);
    try {
      let created: FsEntry[];
      try {
        created = await run(false);
      } catch (err) {
        if (!String(err).includes("已存在同名项目")) throw err;
        const ok = await confirmAction({
          title: "覆盖同名项目",
          message: "目标文件夹已存在同名项目，是否覆盖？覆盖后原有内容将无法恢复。",
          confirmText: "覆盖",
          danger: true,
        });
        if (!ok) return;
        created = await run(true);
      }
      if (created.length === 0) return;
      this.markTabsStale([destDirKey, payload.sourceDirKey]);
      if (this.searchQuery.trim()) await this.runSearch();
      else await this.refresh(created.length === 1 ? created[0].key : undefined);
      this.deps.toast(copy ? `已复制 ${created.length} 项` : `已移动 ${created.length} 项`);
    } catch (err) {
      this.deps.toast(String(err));
    }
  }

  private async trashSelected(permanent: boolean): Promise<void> {
    const items = this.selectedItems();
    if (items.length === 0) return;
    const dirKey = this.listing?.key ?? "";
    if (permanent) {
      const single = items.length === 1;
      const ok = await confirmAction({
        title: "永久删除",
        message: single
          ? `确定永久删除“${items[0].name}”吗？${items[0].isDir ? "文件夹内的全部内容" : "此文件"}会被直接删除，不进入废纸篓，无法恢复。`
          : `确定永久删除选中的 ${items.length} 项吗？它们会被直接删除，不进入废纸篓，无法恢复。`,
        confirmText: "永久删除",
        danger: true,
      });
      if (!ok) return;
    }
    try {
      const keys = items.map((i) => i.key);
      if (permanent) await api.fsDelete(keys);
      else await api.fsTrash(keys);
      const removed = new Set(keys);
      if (this.clipboard) {
        const left = this.clipboard.items.filter((i) => !removed.has(i.key));
        this.clipboard = left.length > 0 ? { ...this.clipboard, items: left } : null;
      }
      this.selected.clear();
      this.lastSelectedIndex = -1;
      if (dirKey) this.markTabsStale([dirKey]);
      if (this.searchQuery.trim()) await this.runSearch();
      else await this.refresh();
      this.deps.toast(
        permanent ? `已永久删除 ${items.length} 项` : `已移到废纸篓（${items.length} 项）`,
      );
    } catch (err) {
      this.deps.toast(String(err));
    }
  }

  private async openInNotes(item: RowItem): Promise<void> {
    try {
      const file = await api.fsWorkspaceFile(item.key);
      if (!file) {
        this.deps.toast("该文件不在当前笔记工作区内，请先在笔记页打开它所在的文件夹");
        return;
      }
      await this.deps.onOpenInNotes(file);
    } catch (err) {
      this.deps.toast(String(err));
    }
  }

  private async copyText(text: string): Promise<void> {
    try {
      if (!navigator.clipboard?.writeText) throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(text);
      this.deps.toast("已复制路径");
    } catch {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.append(ta);
      ta.select();
      try {
        document.execCommand("copy");
        this.deps.toast("已复制路径");
      } catch {
        this.deps.toast("复制失败");
      }
      ta.remove();
    }
  }

  // ---------- 搜索 / 隐藏文件 / 排序 ----------

  private onSearchInput(): void {
    window.clearTimeout(this.searchTimer);
    const tab = this.activeTab;
    const q = this.searchInput.value.trim();
    tab.searchQuery = q;
    this.searchTimer = window.setTimeout(() => void this.searchInTab(tab, q), 220);
  }

  private async runSearch(): Promise<void> {
    const tab = this.activeTab;
    const q = this.searchInput.value.trim();
    await this.searchInTab(tab, q);
  }

  private async searchInTab(tab: FileTab, q: string): Promise<void> {
    window.clearTimeout(this.searchTimer);
    tab.searchQuery = q;
    const listing = tab.listing;
    if (!listing) return;
    if (!q) {
      tab.searchHits = null;
      tab.selected.clear();
      tab.lastSelectedIndex = -1;
      if (tab === this.activeTab) {
        if (this.searchInput.value !== "") this.searchInput.value = "";
        this.renderAll();
      }
      return;
    }
    const dirKey = listing.key;
    const seq = ++tab.searchSeq;
    try {
      const hits = await api.fsSearch(dirKey, q, this.includeHidden);
      if (seq !== tab.searchSeq || tab.listing?.key !== dirKey) return;
      tab.searchHits = hits;
      tab.selected.clear();
      tab.lastSelectedIndex = -1;
      if (tab === this.activeTab) this.renderAll();
    } catch (err) {
      if (seq === tab.searchSeq && tab === this.activeTab) this.deps.toast(String(err));
    }
  }

  private clearSearch(): void {
    window.clearTimeout(this.searchTimer);
    this.searchSeq++;
    this.searchInput.value = "";
    this.searchQuery = "";
    this.searchHits = null;
    this.selected.clear();
    this.lastSelectedIndex = -1;
    this.renderAll();
  }

  private toggleHidden(): void {
    this.includeHidden = !this.includeHidden;
    try {
      localStorage.setItem(HIDDEN_KEY, this.includeHidden ? "1" : "0");
    } catch {
      // 忽略本地存储失败
    }
    this.updateHiddenButton();
    this.markAllTabsStale();
    if (!this.listing) return;
    if (this.searchQuery.trim()) void this.runSearch();
    else void this.load({ pathKey: this.listing.key }, { push: false });
  }

  private setSort(key: SortKey): void {
    if (this.sortKey === key) {
      this.sortAsc = !this.sortAsc;
    } else {
      this.sortKey = key;
      this.sortAsc = key !== "modified";
    }
    try {
      localStorage.setItem(SORT_KEY, `${this.sortKey}:${this.sortAsc ? "asc" : "desc"}`);
    } catch {
      // 忽略本地存储失败
    }
    this.selected.clear();
    this.lastSelectedIndex = -1;
    this.renderHeader();
    this.renderList();
    this.renderPreview();
    this.renderStatus();
  }

  // ---------- 收藏 ----------

  private addFavorite(): void {
    if (!this.listing) return;
    this.addFavoriteAt(this.listing.key, this.listing.display, lastSegment(this.listing.display));
  }

  private addFavoriteAt(key: string, display: string, label: string): void {
    if (this.favorites.some((f) => f.key === key)) {
      this.deps.toast("该位置已在收藏中");
      return;
    }
    const finalLabel = label || lastSegment(display);
    this.favorites.push({ key, display, label: finalLabel });
    this.persistFavorites();
    this.renderLocations();
    this.deps.toast(`已收藏：${finalLabel}`);
  }

  private removeFavorite(key: string): void {
    const before = this.favorites.length;
    this.favorites = this.favorites.filter((f) => f.key !== key);
    if (this.favorites.length === before) return;
    this.persistFavorites();
    this.renderLocations();
    this.deps.toast("已取消收藏");
  }

  private persistFavorites(): void {
    try {
      localStorage.setItem(FAVORITES_KEY, JSON.stringify(this.favorites));
    } catch {
      // 忽略本地存储失败
    }
  }

  // ---------- 路径编辑 ----------

  private startPathEdit(): void {
    if (!this.listing) return;
    this.pathEl.hidden = true;
    this.pathInput.hidden = false;
    this.pathInput.value = this.listing.display;
    this.pathInput.focus();
    this.pathInput.select();
  }

  private cancelPathEdit(): void {
    this.pathInput.hidden = true;
    this.pathEl.hidden = false;
  }

  private commitPathEdit(): void {
    const text = this.pathInput.value.trim();
    this.cancelPathEdit();
    if (text) void this.load({ typedPath: text });
  }

  // ---------- 右键菜单 ----------

  private openMenu(ev: MouseEvent, build: (menu: HTMLElement) => void): void {
    this.closeMenu();
    const menu = document.createElement("div");
    menu.className = "files-menu";
    build(menu);
    document.body.append(menu);
    const rect = menu.getBoundingClientRect();
    const x = Math.min(ev.clientX, window.innerWidth - rect.width - 8);
    const y = Math.min(ev.clientY, window.innerHeight - rect.height - 8);
    menu.style.left = `${Math.max(8, x)}px`;
    menu.style.top = `${Math.max(8, y)}px`;
    this.menuEl = menu;

    const onDown = (e: MouseEvent): void => {
      if (menu.contains(e.target as Node)) return;
      this.closeMenu();
    };
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        this.closeMenu();
      }
    };
    const onResize = (): void => this.closeMenu();
    const timer = window.setTimeout(() => {
      document.addEventListener("mousedown", onDown, true);
      window.addEventListener("resize", onResize);
    }, 0);
    document.addEventListener("keydown", onKey, true);
    this.menuCleanup = () => {
      window.clearTimeout(timer);
      document.removeEventListener("mousedown", onDown, true);
      window.removeEventListener("resize", onResize);
      document.removeEventListener("keydown", onKey, true);
    };
  }

  private closeMenu(): void {
    this.menuCleanup?.();
    this.menuCleanup = null;
    this.menuEl?.remove();
    this.menuEl = null;
  }

  private menuItem(
    label: string,
    icon: string,
    action: () => void,
    opts: { danger?: boolean; disabled?: boolean; shortcut?: string } = {},
  ): HTMLButtonElement {
    const btn = document.createElement("button");
    btn.className = "files-menu-item" + (opts.danger ? " danger" : "");
    btn.disabled = opts.disabled ?? false;
    const ico = document.createElement("span");
    ico.className = "ico";
    ico.innerHTML = icons[icon] ?? "";
    const text = document.createElement("span");
    text.textContent = label;
    btn.append(ico, text);
    if (opts.shortcut) {
      const sc = document.createElement("span");
      sc.className = "files-menu-shortcut";
      sc.textContent = opts.shortcut;
      btn.append(sc);
    }
    btn.addEventListener("click", () => {
      this.closeMenu();
      action();
    });
    return btn;
  }

  private menuSep(): HTMLElement {
    const sep = document.createElement("div");
    sep.className = "files-menu-sep";
    return sep;
  }

  private showItemMenu(ev: MouseEvent, item: RowItem): void {
    this.openMenu(ev, (menu) => {
      menu.append(
        this.menuItem(
          item.isDir ? "打开文件夹" : "用默认应用打开",
          item.isDir ? "folder" : "external-link",
          () => this.openEntry(item),
        ),
      );
      if (!item.isDir && isMarkdown(item.name)) {
        menu.append(this.menuItem("用笔记打开", "markdown", () => void this.openInNotes(item)));
      }
      if (item.isDir) {
        menu.append(
          this.menuItem("在新标签页打开", "plus", () => this.openInNewTab(item.key)),
        );
      }
      menu.append(
        this.menuItem("在访达中显示", "folder-open", () => {
          void this.runAction(() => api.fsReveal(item.key));
        }),
      );
      if (item.isDir) {
        menu.append(
          this.menuItem("在终端中打开", "terminal", () => {
            void this.runAction(() => api.fsOpenTerminal(item.key));
          }),
        );
      }
      menu.append(this.menuItem("复制路径", "copy", () => void this.copyText(this.itemPath(item))));
      menu.append(this.menuSep());
      menu.append(this.menuItem("重命名", "edit", () => void this.renameItem(item), { shortcut: "F2" }));
      menu.append(this.menuItem("复制", "copy", () => this.setClipboard("copy"), { shortcut: "⌘C" }));
      menu.append(this.menuItem("剪切", "cut", () => this.setClipboard("cut"), { shortcut: "⌘X" }));
      if (item.isDir) {
        menu.append(
          this.menuItem("粘贴到此处", "clipboard", () => void this.pasteTo(item.key), {
            disabled: !this.clipboard,
            shortcut: "⌘V",
          }),
        );
      }
      menu.append(this.menuSep());
      menu.append(
        this.menuItem("移到废纸篓", "trash", () => void this.trashSelected(false), {
          shortcut: "⌘⌫",
        }),
      );
      menu.append(
        this.menuItem("永久删除", "trash", () => void this.trashSelected(true), {
          danger: true,
          shortcut: "⌥⌘⌫",
        }),
      );
    });
  }

  private showBlankMenu(ev: MouseEvent): void {
    this.openMenu(ev, (menu) => {
      menu.append(
        this.menuItem("新建文件夹", "folder-plus", () => void this.createEntry(true), {
          shortcut: "⌘⇧N",
        }),
      );
      menu.append(this.menuItem("新建文件", "file-plus", () => void this.createEntry(false)));
      menu.append(this.menuSep());
      const listing = this.listing;
      if (listing) {
        menu.append(
          this.menuItem("粘贴", "clipboard", () => void this.pasteTo(listing.key), {
            disabled: !this.clipboard,
            shortcut: "⌘V",
          }),
        );
      }
      menu.append(this.menuItem("刷新", "refresh", () => void this.refresh(), { shortcut: "⌘R" }));
      menu.append(this.menuSep());
      menu.append(
        this.menuItem(
          this.includeHidden ? "不显示隐藏文件" : "显示隐藏文件",
          this.includeHidden ? "eye-off" : "eye",
          () => this.toggleHidden(),
        ),
      );
      if (listing) {
        menu.append(
          this.menuItem("在访达中显示当前目录", "folder-open", () => {
            void this.runAction(() => api.fsReveal(listing.key));
          }),
        );
        menu.append(
          this.menuItem("在终端中打开当前目录", "terminal", () => {
            void this.runAction(() => api.fsOpenTerminal(listing.key));
          }),
        );
        menu.append(
          this.menuItem("复制当前路径", "copy", () => void this.copyText(listing.display)),
        );
        const isFav = this.favorites.some((f) => f.key === listing.key);
        menu.append(
          this.menuItem(isFav ? "取消收藏当前目录" : "收藏当前目录", "star", () => {
            if (isFav) this.removeFavorite(listing.key);
            else this.addFavorite();
          }),
        );
      }
    });
  }

  private showLocationMenu(
    ev: MouseEvent,
    loc: { key: string; display: string; label: string },
    isFavorite: boolean,
  ): void {
    this.openMenu(ev, (menu) => {
      menu.append(
        this.menuItem("打开", "folder-open", () => void this.load({ pathKey: loc.key })),
      );
      menu.append(
        this.menuItem("在新标签页打开", "plus", () => this.openInNewTab(loc.key)),
      );
      menu.append(this.menuItem("复制路径", "copy", () => void this.copyText(loc.display)));
      menu.append(this.menuSep());
      const isFav = isFavorite || this.favorites.some((f) => f.key === loc.key);
      if (isFav) {
        menu.append(this.menuItem("取消收藏", "star", () => this.removeFavorite(loc.key)));
      } else {
        menu.append(
          this.menuItem("收藏此位置", "star", () =>
            this.addFavoriteAt(loc.key, loc.display, loc.label),
          ),
        );
      }
    });
  }

  private clearDropStyles(): void {
    this.root.querySelectorAll(".drop-target").forEach((el) => el.classList.remove("drop-target"));
    this.listEl.classList.remove("drop-target");
  }

  // ---------- 键盘 ----------

  private onKeyDown(ev: KeyboardEvent): void {
    if (this.root.hidden) return;
    if (this.menuEl) return;
    if (document.querySelector(".modal:not([hidden]), .dialog-overlay")) return;
    const target = ev.target as HTMLElement | null;
    if (target) {
      const tag = target.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable) {
        if (target === this.searchInput) {
          const inputMod = ev.metaKey || ev.ctrlKey;
          const inputLower = ev.key.toLowerCase();
          if (inputMod && !ev.shiftKey && /^[1-9]$/.test(ev.key)) {
            const tab = this.tabs[Number(ev.key) - 1];
            if (tab) {
              ev.preventDefault();
              this.switchTab(tab.id);
            }
            return;
          }
          if (inputMod && !ev.shiftKey && (inputLower === "t" || inputLower === "w")) {
            ev.preventDefault();
            if (inputLower === "t") this.newTab();
            else this.closeActiveTab();
            return;
          }
          if (ev.key === "Escape") {
            ev.preventDefault();
            if (this.searchInput.value) this.clearSearch();
            this.searchInput.blur();
            this.listEl.focus({ preventScroll: true });
          } else if (ev.key === "ArrowDown") {
            ev.preventDefault();
            this.searchInput.blur();
            this.listEl.focus({ preventScroll: true });
          }
        }
        return;
      }
    }

    const mod = ev.metaKey || ev.ctrlKey;
    const key = ev.key;
    const lower = key.toLowerCase();

    if (ev.ctrlKey && key === "Tab") {
      ev.preventDefault();
      this.cycleTab(ev.shiftKey ? -1 : 1);
      return;
    }
    if (mod && !ev.shiftKey && lower === "t") {
      ev.preventDefault();
      this.newTab();
      return;
    }
    if (mod && !ev.shiftKey && lower === "w") {
      ev.preventDefault();
      this.closeActiveTab();
      return;
    }
    if (mod && !ev.shiftKey && /^[1-9]$/.test(key)) {
      const tab = this.tabs[Number(key) - 1];
      if (tab) {
        ev.preventDefault();
        this.switchTab(tab.id);
      }
      return;
    }
    if (mod && !ev.shiftKey && lower === "a") {
      ev.preventDefault();
      this.selectAll();
      return;
    }
    if (mod && !ev.shiftKey && lower === "c") {
      ev.preventDefault();
      this.setClipboard("copy");
      return;
    }
    if (mod && !ev.shiftKey && lower === "x") {
      ev.preventDefault();
      this.setClipboard("cut");
      return;
    }
    if (mod && !ev.shiftKey && lower === "v") {
      ev.preventDefault();
      if (this.listing) void this.pasteTo(this.listing.key);
      return;
    }
    if (mod && !ev.shiftKey && lower === "f") {
      ev.preventDefault();
      this.searchInput.focus();
      this.searchInput.select();
      return;
    }
    if (mod && !ev.shiftKey && lower === "l") {
      ev.preventDefault();
      this.startPathEdit();
      return;
    }
    if (mod && !ev.shiftKey && lower === "r") {
      ev.preventDefault();
      void this.refresh();
      return;
    }
    if (mod && ev.shiftKey && lower === "n") {
      ev.preventDefault();
      void this.createEntry(true);
      return;
    }
    if (mod && key === "[") {
      ev.preventDefault();
      this.goBack();
      return;
    }
    if (mod && key === "]") {
      ev.preventDefault();
      this.goForward();
      return;
    }
    if (mod && key === "ArrowUp") {
      ev.preventDefault();
      this.goUp();
      return;
    }
    if (mod && key === "Backspace") {
      ev.preventDefault();
      void this.trashSelected(ev.altKey);
      return;
    }
    if (key === "Delete") {
      ev.preventDefault();
      void this.trashSelected(ev.altKey);
      return;
    }
    if (key === "F2") {
      ev.preventDefault();
      const single = this.singleSelected();
      if (single) void this.renameItem(single);
      return;
    }
    if (key === "Enter") {
      const single = this.singleSelected();
      if (single) {
        ev.preventDefault();
        this.openEntry(single);
      }
      return;
    }
    if (key === "ArrowDown" || key === "ArrowUp") {
      ev.preventDefault();
      this.moveSelection(key === "ArrowDown" ? 1 : -1, ev.shiftKey);
      return;
    }
    if (key === "Backspace") {
      ev.preventDefault();
      this.goUp();
      return;
    }
    if (key === "Escape") {
      if (this.selected.size > 0) {
        this.selected.clear();
        this.updateSelectionUi();
      } else if (this.searchQuery) {
        this.clearSearch();
      }
      return;
    }
    if (key === "/") {
      ev.preventDefault();
      this.searchInput.focus();
    }
  }
}
