import { api, type ImportMode, type ImportOutcome } from "./api";
import { askForm } from "./dialog";
import { pickLocal } from "./filepicker";
import { icons } from "./icons";

export interface DataModalDeps {
  toast: (message: string) => void;
  /** 导入完成且无需刷新页面时，通知外部重新加载待办 / SSH 面板。 */
  onImported: () => void | Promise<void>;
}

const NOTICE_KEY = "devpad.importNotice";
const MODAL_ID = "data-modal-overlay";

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

/** 导出文件名：devpad-backup-YYYYMMDD-HHmmss.json（本地时间）。 */
function exportFileName(): string {
  const d = new Date();
  return `devpad-backup-${d.getFullYear()}${pad2(d.getMonth() + 1)}${pad2(d.getDate())}-${pad2(
    d.getHours(),
  )}${pad2(d.getMinutes())}${pad2(d.getSeconds())}.json`;
}

/** 收集界面偏好：localStorage 中所有 devpad. 前缀的键值，随备份一起导出。 */
export function collectPreferences(): Record<string, string> {
  const prefs: Record<string, string> = {};
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (!key || !key.startsWith("devpad.") || key.length > 80) continue;
      const value = localStorage.getItem(key);
      if (value !== null && value.length <= 4096) prefs[key] = value;
    }
  } catch {
    // 忽略本地存储读取失败
  }
  return prefs;
}

function formatSummary(outcome: ImportOutcome): string {
  const s = outcome.summary;
  if (s.mode === "replace") {
    return `已覆盖导入：${s.todosAdded} 条待办、${s.connectionsAdded} 个 SSH 连接`;
  }
  const skipped: string[] = [];
  if (s.todosSkipped > 0) skipped.push(`${s.todosSkipped} 条待办`);
  if (s.connectionsSkipped > 0) skipped.push(`${s.connectionsSkipped} 个连接`);
  const skipText = skipped.length > 0 ? `（跳过已存在的 ${skipped.join("、")}）` : "";
  return `已合并导入：新增 ${s.todosAdded} 条待办、${s.connectionsAdded} 个 SSH 连接${skipText}`;
}

/** 打开“数据与版本”弹窗：查看版本与数据目录、导出 / 导入全部应用数据。 */
export function openDataModal(deps: DataModalDeps): void {
  if (document.getElementById(MODAL_ID)) return;

  const overlay = document.createElement("div");
  overlay.className = "modal";
  overlay.id = MODAL_ID;

  const card = document.createElement("div");
  card.className = "modal-card data-card";
  card.setAttribute("role", "dialog");
  card.setAttribute("aria-modal", "true");

  const head = document.createElement("div");
  head.className = "modal-head";
  const title = document.createElement("div");
  title.className = "modal-title";
  title.textContent = "数据与版本";
  const closeBtn = document.createElement("button");
  closeBtn.className = "icon-btn";
  closeBtn.title = "关闭";
  closeBtn.innerHTML = icons.x ?? "";
  head.append(title, closeBtn);

  const body = document.createElement("div");
  body.className = "data-body";

  // 版本与数据目录
  const info = document.createElement("div");
  info.className = "data-info";
  const versionValue = document.createElement("span");
  versionValue.className = "data-value";
  versionValue.textContent = "读取中…";
  const dirValue = document.createElement("span");
  dirValue.className = "data-value mono";
  dirValue.textContent = "读取中…";
  const addInfoRow = (label: string, valueEl: HTMLElement): void => {
    const row = document.createElement("div");
    row.className = "data-row";
    const labelEl = document.createElement("span");
    labelEl.className = "data-label";
    labelEl.textContent = label;
    row.append(labelEl, valueEl);
    info.append(row);
  };
  addInfoRow("版本", versionValue);
  addInfoRow("数据目录", dirValue);
  const infoHint = document.createElement("div");
  infoHint.className = "data-hint";
  infoHint.textContent =
    "待办、SSH 连接配置、加密密码与备份都保存在上面的数据目录；笔记是工作区文件夹里的普通文件，不在这里。";
  info.append(infoHint);
  body.append(info);

  let busy = false;
  let exportBtn: HTMLButtonElement;
  let importBtn: HTMLButtonElement;

  const setBusy = (value: boolean): void => {
    busy = value;
    exportBtn.disabled = value;
    importBtn.disabled = value;
  };

  // 导出
  const exportSection = document.createElement("div");
  exportSection.className = "data-section";
  const exportTitle = document.createElement("h4");
  exportTitle.textContent = "导出数据";
  const exportDesc = document.createElement("p");
  exportDesc.textContent =
    "把待办（分组、子任务与完整时间流）、SSH 连接配置和界面偏好保存为一个 JSON 备份文件。出于安全考虑不包含 SSH 密码，也不包含工作区里的笔记文件。";
  const exportActions = document.createElement("div");
  exportActions.className = "data-section-actions";
  exportBtn = document.createElement("button");
  exportBtn.className = "btn primary small";
  exportBtn.id = "btn-export-data";
  exportBtn.textContent = "导出数据…";
  exportActions.append(exportBtn);
  const exportStatus = document.createElement("div");
  exportStatus.className = "data-status";
  exportStatus.id = "export-status";
  exportSection.append(exportTitle, exportDesc, exportActions, exportStatus);

  // 导入
  const importSection = document.createElement("div");
  importSection.className = "data-section";
  const importTitle = document.createElement("h4");
  importTitle.textContent = "导入数据";
  const importDesc = document.createElement("p");
  importDesc.textContent =
    "从之前导出的备份文件恢复数据。导入前会自动把当前的待办与 SSH 配置备份到数据目录下的 backups 文件夹；选择“合并”只追加备份中新增的条目，选择“覆盖”会用备份替换现有数据。SSH 密码需要重新保存。";
  const importActions = document.createElement("div");
  importActions.className = "data-section-actions";
  importBtn = document.createElement("button");
  importBtn.className = "btn small";
  importBtn.id = "btn-import-data";
  importBtn.textContent = "导入数据…";
  importActions.append(importBtn);
  const importStatus = document.createElement("div");
  importStatus.className = "data-status";
  importStatus.id = "import-status";
  importSection.append(importTitle, importDesc, importActions, importStatus);

  body.append(exportSection, importSection);
  card.append(head, body);
  overlay.append(card);
  document.body.append(overlay);

  const close = (): void => {
    document.removeEventListener("keydown", onKey, true);
    overlay.remove();
  };
  const onKey = (ev: KeyboardEvent): void => {
    if (ev.key !== "Escape") return;
    // 上方还有目录选择器 / 表单弹窗时，由它们自己处理 Esc
    if (document.querySelector(".dialog-overlay")) return;
    const otherModals = [...document.querySelectorAll<HTMLElement>(".modal")].some(
      (node) => node.id !== MODAL_ID && !node.hidden,
    );
    if (otherModals) return;
    ev.preventDefault();
    close();
  };
  document.addEventListener("keydown", onKey, true);
  closeBtn.addEventListener("click", close);
  overlay.addEventListener("mousedown", (ev) => {
    if (ev.target === overlay) close();
  });

  void (async () => {
    try {
      const infoData = await api.appInfo();
      versionValue.textContent = `v${infoData.version}`;
      dirValue.textContent = infoData.dataDir;
      dirValue.title = infoData.dataDir;
    } catch (err) {
      versionValue.textContent = "—";
      dirValue.textContent = String(err);
    }
  })();

  const setStatus = (el: HTMLElement, text: string, kind: "ok" | "error" | "" = ""): void => {
    el.textContent = text;
    el.classList.toggle("ok", kind === "ok");
    el.classList.toggle("error", kind === "error");
  };

  exportBtn.addEventListener("click", () => {
    void (async () => {
      if (busy) return;
      setBusy(true);
      setStatus(exportStatus, "正在选择导出位置…");
      try {
        const pick = await pickLocal({
          title: "选择导出位置",
          confirmText: "导出到此文件夹",
          includeFiles: false,
        });
        if (!pick) {
          setStatus(exportStatus, "");
          return;
        }
        setStatus(exportStatus, "正在导出…");
        const outcome = await api.exportData(pick.dirKey, exportFileName(), collectPreferences());
        setStatus(
          exportStatus,
          `已导出 ${outcome.todos} 条待办、${outcome.connections} 个 SSH 连接 → ${outcome.path}`,
          "ok",
        );
        deps.toast(`已导出到 ${outcome.path}`);
      } catch (err) {
        setStatus(exportStatus, String(err), "error");
        deps.toast(String(err));
      } finally {
        setBusy(false);
      }
    })();
  });

  importBtn.addEventListener("click", () => {
    void (async () => {
      if (busy) return;
      setBusy(true);
      setStatus(importStatus, "正在选择备份文件…");
      try {
        const pick = await pickLocal({
          title: "选择 DevPad 备份文件",
          confirmText: "下一步",
          includeFiles: true,
        });
        if (!pick?.file) {
          setStatus(importStatus, "");
          return;
        }
        const values = await askForm({
          title: "导入备份文件",
          fields: [
            {
              name: "mode",
              label: "导入方式",
              type: "select",
              value: "merge",
              options: [
                { label: "合并：保留现有数据，只追加备份中新增的条目", value: "merge" },
                { label: "覆盖：用备份完全替换现有待办与 SSH 配置", value: "replace" },
              ],
              hint: `文件：${pick.file.name}。导入前会自动备份当前数据；重复导入同一份备份不会产生重复数据。`,
            },
          ],
          confirmText: "导入",
        });
        if (!values) {
          setStatus(importStatus, "");
          return;
        }
        const mode: ImportMode = values.mode === "replace" ? "replace" : "merge";
        setStatus(importStatus, "正在导入…");
        const outcome = await api.importData(pick.file.key, mode);
        let message = formatSummary(outcome);
        if (outcome.backupDir) message += `；导入前数据已备份到 ${outcome.backupDir}`;
        setStatus(importStatus, message, "ok");

        // 应用备份中的界面偏好；有偏好变化时刷新页面让各面板重新读取
        let applied = 0;
        for (const [key, value] of Object.entries(outcome.preferences ?? {})) {
          if (!key.startsWith("devpad.") || key.length > 80 || value.length > 4096) continue;
          try {
            localStorage.setItem(key, value);
            applied++;
          } catch {
            // 忽略本地存储写入失败
          }
        }
        if (applied > 0) {
          try {
            sessionStorage.setItem(NOTICE_KEY, message);
          } catch {
            // 忽略会话存储失败
          }
          window.location.reload();
          return;
        }
        deps.toast(message);
        await deps.onImported();
      } catch (err) {
        setStatus(importStatus, String(err), "error");
        deps.toast(String(err));
      } finally {
        setBusy(false);
      }
    })();
  });
}
