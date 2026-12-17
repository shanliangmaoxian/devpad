import { api, type BrowseEntry, type BrowseResult } from "./api";
import { icons } from "./icons";

export interface LocalPickResult {
  /** 当前所在目录（选择文件夹时即所选目录） */
  dirKey: string;
  dirDisplay: string;
  /** 选中的本地文件（选择文件模式） */
  file?: { key: string; name: string };
}

export interface LocalPickerOptions {
  title: string;
  confirmText: string;
  /** 是否列出并允许选择文件；false 时只能选择当前文件夹 */
  includeFiles: boolean;
  /** 起始目录路径键；为空时从用户主目录开始 */
  startKey?: string;
}

/** 本地文件 / 文件夹选择弹窗（上传选文件、下载选保存目录），样式沿用应用内目录选择器。 */
export function pickLocal(options: LocalPickerOptions): Promise<LocalPickResult | null> {
  return new Promise((resolve) => {
    const overlay = document.createElement("div");
    overlay.className = "modal";
    const card = document.createElement("div");
    card.className = "modal-card picker-card";
    card.setAttribute("role", "dialog");
    card.setAttribute("aria-modal", "true");

    const head = document.createElement("div");
    head.className = "modal-head";
    const title = document.createElement("div");
    title.className = "modal-title";
    title.textContent = options.title;
    const closeBtn = document.createElement("button");
    closeBtn.className = "icon-btn";
    closeBtn.title = "关闭";
    closeBtn.innerHTML = icons.x ?? "";
    head.append(title, closeBtn);

    const pathBar = document.createElement("div");
    pathBar.className = "picker-path";
    const upBtn = document.createElement("button");
    upBtn.className = "icon-btn";
    upBtn.title = "上一级目录";
    upBtn.innerHTML = icons["arrow-up"] ?? "";
    const input = document.createElement("input");
    input.placeholder = "输入路径后回车，支持 ~";
    input.autocomplete = "off";
    input.spellcheck = false;
    const goBtn = document.createElement("button");
    goBtn.className = "btn small";
    goBtn.textContent = "前往";
    pathBar.append(upBtn, input, goBtn);

    const listEl = document.createElement("div");
    listEl.className = "picker-list";

    const actions = document.createElement("div");
    actions.className = "modal-actions";
    const hint = document.createElement("span");
    hint.className = "picker-hint";
    const cancelBtn = document.createElement("button");
    cancelBtn.className = "btn ghost";
    cancelBtn.textContent = "取消";
    const confirmBtn = document.createElement("button");
    confirmBtn.className = "btn primary";
    confirmBtn.textContent = options.confirmText;
    actions.append(hint, cancelBtn, confirmBtn);

    card.append(head, pathBar, listEl, actions);
    overlay.append(card);
    document.body.append(overlay);

    let current: BrowseResult | null = null;
    let selected: BrowseEntry | null = null;

    const finish = (value: LocalPickResult | null): void => {
      document.removeEventListener("keydown", onKey, true);
      overlay.remove();
      resolve(value);
    };

    const updateActions = (): void => {
      if (options.includeFiles) {
        confirmBtn.disabled = !selected;
        hint.textContent = selected
          ? `已选择：${selected.name}`
          : current
            ? `${current.display}（点击选择文件）`
            : "";
      } else {
        confirmBtn.disabled = !current;
        hint.textContent = current?.display ?? "";
      }
    };

    const submit = (): void => {
      if (!current) return;
      if (options.includeFiles) {
        if (!selected) return;
        finish({
          dirKey: current.key,
          dirDisplay: current.display,
          file: { key: selected.key, name: selected.name },
        });
      } else {
        finish({ dirKey: current.key, dirDisplay: current.display });
      }
    };

    const renderEntries = (res: BrowseResult): void => {
      listEl.innerHTML = "";
      if (res.entries.length === 0) {
        const empty = document.createElement("div");
        empty.className = "empty-hint";
        empty.textContent = options.includeFiles
          ? "这个目录下没有文件或子文件夹。"
          : "此目录下没有子文件夹，可以直接点击“选择此文件夹”。";
        listEl.append(empty);
        return;
      }
      for (const entry of res.entries) {
        const row = document.createElement("button");
        row.className = "picker-row";
        row.dataset.key = entry.key;
        row.title = entry.name;
        const ico = document.createElement("span");
        ico.className = "ico";
        ico.innerHTML = icons[entry.isDir ? "folder" : "file-text"] ?? "";
        const label = document.createElement("span");
        label.textContent = entry.name;
        row.append(ico, label);
        if (!entry.isDir && selected?.key === entry.key) {
          row.classList.add("selected");
        }
        row.addEventListener("click", () => {
          if (entry.isDir) {
            void browse({ pathKey: entry.key });
          } else {
            selected = entry;
            // 只更新选中样式，不重建列表，保证双击能连续触发
            listEl.querySelectorAll<HTMLElement>(".picker-row").forEach((node) => {
              node.classList.toggle("selected", node.dataset.key === entry.key);
            });
            updateActions();
          }
        });
        row.addEventListener("dblclick", () => {
          if (!entry.isDir && options.includeFiles) {
            selected = entry;
            submit();
          }
        });
        listEl.append(row);
      }
    };

    async function browse(params: { pathKey?: string; typedPath?: string }): Promise<void> {
      try {
        const res = await api.browseDir({ ...params, includeFiles: options.includeFiles });
        current = res;
        selected = null;
        input.value = res.display;
        upBtn.disabled = !res.parentKey;
        upBtn.dataset.parent = res.parentKey ?? "";
        renderEntries(res);
        updateActions();
      } catch (err) {
        hint.textContent = String(err);
      }
    }

    const goTyped = (): void => {
      const text = input.value.trim();
      if (!text) return;
      void browse({ typedPath: text });
    };

    upBtn.addEventListener("click", () => {
      const parent = upBtn.dataset.parent;
      if (parent) void browse({ pathKey: parent });
    });
    goBtn.addEventListener("click", goTyped);
    input.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        goTyped();
      }
    });
    confirmBtn.addEventListener("click", submit);
    cancelBtn.addEventListener("click", () => finish(null));
    closeBtn.addEventListener("click", () => finish(null));
    overlay.addEventListener("mousedown", (ev) => {
      if (ev.target === overlay) finish(null);
    });
    const onKey = (ev: KeyboardEvent): void => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        finish(null);
      }
    };
    document.addEventListener("keydown", onKey, true);

    updateActions();
    void (async () => {
      let startKey = options.startKey;
      if (!startKey) {
        try {
          startKey = (await api.defaultWorkspaceDir()).key;
        } catch (err) {
          hint.textContent = String(err);
          return;
        }
      }
      await browse({ pathKey: startKey });
    })();
  });
}
