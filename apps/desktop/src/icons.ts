/** 内联 SVG 图标（stroke 风格，继承 currentColor）。 */
const svg = (body: string): string =>
  `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;

export const icons: Record<string, string> = {
  "folder-open": svg(
    `<path d="M3 8a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v1"/><path d="M3 8v10a2 2 0 0 0 2 2h12.5a2 2 0 0 0 1.9-1.4L21 12H7.2a2 2 0 0 0-1.9 1.4L3.6 18"/>`,
  ),
  folder: svg(`<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>`),
  "folder-plus": svg(
    `<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M12 11v6M9 14h6"/>`,
  ),
  "file-text": svg(
    `<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/><path d="M9 13h6M9 17h4"/>`,
  ),
  "file-plus": svg(
    `<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5"/><path d="M12 12v6M9 15h6"/>`,
  ),
  save: svg(
    `<path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z"/><path d="M7 3v6h8V3"/><path d="M7 21v-7h10v7"/>`,
  ),
  search: svg(`<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>`),
  plus: svg(`<path d="M12 5v14M5 12h14"/>`),
  refresh: svg(`<path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>`),
  edit: svg(`<path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4z"/>`),
  trash: svg(
    `<path d="M3 6h18"/><path d="M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2"/><path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/><path d="M10 11v6M14 11v6"/>`,
  ),
  terminal: svg(`<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>`),
  server: svg(
    `<rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/>`,
  ),
  x: svg(`<path d="M18 6 6 18M6 6l12 12"/>`),
  "chevron-right": svg(`<path d="m9 6 6 6-6 6"/>`),
  "chevron-down": svg(`<path d="m6 9 6 6 6-6"/>`),
  "arrow-up": svg(`<path d="M12 19V5M5 12l7-7 7 7"/>`),
  check: svg(`<path d="m5 12 5 5L20 7"/>`),
  alert: svg(`<circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5h.01"/>`),
  markdown: svg(
    `<rect x="2.5" y="5" width="19" height="14" rx="2.5"/><path d="M6.5 15V9l2.5 3 2.5-3v6"/><path d="M16 9v5M14 12.5l2 2 2-2"/>`,
  ),
  key: svg(
    `<circle cx="7.5" cy="15.5" r="4.5"/><path d="m10.7 12.3 8.3-8.3M15.5 7.5l2.5 2.5M18.5 4.5 21 7"/>`,
  ),
  todo: svg(
    `<rect x="3" y="3" width="18" height="18" rx="4"/><path d="m8 12 3 3 5-6"/>`,
  ),
  clock: svg(`<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>`),
  calendar: svg(
    `<rect x="3" y="4" width="18" height="18" rx="2"/><path d="M16 2v4M8 2v4M3 10h18"/>`,
  ),
  reactivate: svg(
    `<path d="M3 12a9 9 0 1 0 2.64-6.36L3 8"/><path d="M3 3v5h5"/>`,
  ),
  layers: svg(
    `<path d="m12 3 9 5-9 5-9-5z"/><path d="m3 13 9 5 9-5"/>`,
  ),
  upload: svg(
    `<path d="M12 16V4"/><path d="m7 9 5-5 5 5"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/>`,
  ),
  download: svg(
    `<path d="M12 4v12"/><path d="m7 11 5 5 5-5"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/>`,
  ),
  "arrow-left": svg(`<path d="M19 12H5"/><path d="m12 19-7-7 7-7"/>`),
  database: svg(
    `<ellipse cx="12" cy="5" rx="8" ry="3"/><path d="M4 5v6c0 1.66 3.58 3 8 3s8-1.34 8-3V5"/><path d="M4 11v6c0 1.66 3.58 3 8 3s8-1.34 8-3v-6"/>`,
  ),
};

/** 把页面里带 data-icon 属性的占位元素替换成对应的 SVG。 */
export function hydrateIcons(root: ParentNode = document): void {
  root.querySelectorAll<HTMLElement>("[data-icon]").forEach((el) => {
    const name = el.dataset.icon ?? "";
    el.innerHTML = icons[name] ?? "";
  });
}
