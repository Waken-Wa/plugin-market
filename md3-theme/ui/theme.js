const VALID_SCHEMES = new Set(["violet", "blue", "sage", "terracotta", "teal"]);
const VALID_APPEARANCES = new Set(["light", "dark", "system"]);
const VALID_SHAPES = new Set(["standard", "expressive"]);

const SWATCHES = [
  {
    key: "primary",
    label: { "zh-CN": "主色", "en-US": "Primary" },
    bg: "var(--md-sys-color-primary)",
    fg: "var(--md-sys-color-on-primary)",
  },
  {
    key: "primary-container",
    label: { "zh-CN": "主色容器", "en-US": "Primary Container" },
    bg: "var(--md-sys-color-primary-container)",
    fg: "var(--md-sys-color-on-primary-container)",
  },
  {
    key: "secondary-container",
    label: { "zh-CN": "次色容器", "en-US": "Secondary Container" },
    bg: "var(--md-sys-color-secondary-container)",
    fg: "var(--md-sys-color-on-secondary-container)",
  },
  {
    key: "tertiary-container",
    label: { "zh-CN": "第三色容器", "en-US": "Tertiary Container" },
    bg: "var(--md-sys-color-tertiary-container)",
    fg: "var(--md-sys-color-on-tertiary-container)",
  },
  {
    key: "surface-container",
    label: { "zh-CN": "表面容器", "en-US": "Surface Container" },
    bg: "var(--md-sys-color-surface-container-high)",
    fg: "var(--md-sys-color-on-surface)",
  },
];

function pickOption(raw, valid, fallback) {
  const value = typeof raw === "string" ? raw.trim() : "";
  return valid.has(value) ? value : fallback;
}

export default function setup(waken) {
  const root = document.documentElement;
  const scheme = pickOption(waken.settings.color_scheme, VALID_SCHEMES, "violet");
  const appearance = pickOption(waken.settings.appearance, VALID_APPEARANCES, "light");
  const shape = pickOption(waken.settings.shape_style, VALID_SHAPES, "standard");

  const mediaQuery =
    typeof window !== "undefined" && typeof window.matchMedia === "function"
      ? window.matchMedia("(prefers-color-scheme: dark)")
      : null;

  const applyMode = () => {
    const resolved =
      appearance === "system" ? (mediaQuery?.matches ? "dark" : "light") : appearance;
    root.dataset.md3Mode = resolved;
  };

  root.dataset.md3Theme = "on";
  root.dataset.md3Scheme = scheme;
  root.dataset.md3Shape = shape;
  applyMode();

  const onMediaChange = () => applyMode();
  if (appearance === "system" && mediaQuery) {
    mediaQuery.addEventListener("change", onMediaChange);
  }

  waken.mount("plugin-settings", (element) => {
    const card = document.createElement("div");
    card.className = "md3-swatch-panel";

    const header = document.createElement("div");
    header.className = "md3-swatch-header";

    const title = document.createElement("strong");
    title.textContent = waken.t({
      "zh-CN": "当前 Material You 色板预览",
      "en-US": "Active Material You Palette",
    });

    const badge = document.createElement("span");
    badge.className = "md3-swatch-badge";
    badge.textContent = `${scheme.toUpperCase()} · ${root.dataset.md3Mode?.toUpperCase() || "LIGHT"}`;

    header.append(title, badge);

    const grid = document.createElement("div");
    grid.className = "md3-swatch-grid";

    for (const item of SWATCHES) {
      const chip = document.createElement("div");
      chip.className = "md3-swatch-chip";
      chip.style.background = item.bg;
      chip.style.color = item.fg;
      chip.textContent = waken.t(item.label);
      grid.append(chip);
    }

    card.append(header, grid);
    element.replaceChildren(card);

    return () => {
      element.replaceChildren();
    };
  });

  return () => {
    if (appearance === "system" && mediaQuery) {
      mediaQuery.removeEventListener("change", onMediaChange);
    }
    delete root.dataset.md3Theme;
    delete root.dataset.md3Scheme;
    delete root.dataset.md3Mode;
    delete root.dataset.md3Shape;
  };
}
