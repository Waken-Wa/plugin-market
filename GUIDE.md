<div align="right">
  <span>[<a href="./GUIDE_EN.md">English</a>]</span>
  <span>[<a href="./GUIDE.md">简体中文</a>]</span>
</div>

# Waken-Wa 插件开发指南

本指南面向为 [Waken-Wa Reporter](https://github.com/Waken-Wa/waken-wa-reporter) 编写 WASM / 界面主题插件的开发者，重点约定**固定依赖版本**、**固定变量契约**、**打包规范**与**常见避坑项**。完整底层协议字段见 [`waken-wa-reporter/docs/plugins.md`](https://github.com/Waken-Wa/waken-wa-reporter/blob/main/docs/plugins.md)。

---

## 1. 固定版本清单（必读）

为避免升级后出现 WASM ABI、反序列化或样式不兼容，所有官方及社区插件建议严格锁定以下版本基线：

| 项 | 固定版本 / 值 | 说明 |
| --- | --- | --- |
| 客户端基线 | `waken-wa-reporter >= 1.0.1` | 桌面端（Windows / macOS / Linux），支持左侧栏「扩展」页、多文件拖入安装与三层表面变量 |
| 宿主 Extism | `extism = "=1.42.0"` | 客户端内嵌运行时版本 |
| Rust PDK | `extism-pdk = "=1.4.1"` | 必须使用 `=` 精确锁定，不要写 `"1"` |
| `serde` | `serde = { version = "=1.0.230", features = ["derive"] }` | 与本仓库 workspace 保持一致 |
| `serde_json` | `serde_json = "=1.0.157"` | 与本仓库 workspace 保持一致 |
| Rust Edition | `edition = "2021"` | 标准库兼容 `wasm32-wasip1` |
| 编译目标 | `wasm32-wasip1` | 统一目标（`rust-toolchain.toml` 已声明） |
| 锁文件 | 提交 `Cargo.lock`，构建加 `--locked` | 保证 CI 与本机构建产物完全一致 |

### 标准 `Cargo.toml` 模板

独立开发插件时，请直接锁定版本号：

```toml
[package]
name = "my_plugin"
version = "1.0.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
extism-pdk = "=1.4.1"
serde = { version = "=1.0.230", features = ["derive"] }
serde_json = "=1.0.157"

[profile.release]
opt-level = "s"
lto = true
strip = true
```

在本仓库新增插件时，只需加入根目录 [`Cargo.toml`](./Cargo.toml) 的 `members` 并使用 `{ workspace = true }` 复用统一锁定版本。

---

## 2. 插件包结构与 `plugin.yaml` 规范

### 目录与 `.zip` 结构

```text
my-plugin-1.0.0.zip
├── plugin.yaml        # 必须在压缩包根目录
├── plugin.wasm        # 编译产物重命名为 plugin.wasm
└── ui/                # 可选：客户端样式与脚本
    ├── style.css
    └── theme.js
```

> **重要规范**：
> 1. `plugin.yaml` 必须直接位于 `.zip` 根目录，**不要再套一层父文件夹**。
> 2. `.zip` 内的相对路径**必须使用正斜杠 `/`**（如 `ui/style.css`）。在 Windows 上请避免直接用 PowerShell `Compress-Archive`（会生成 `ui\style.css` 反斜杠，可能导致 macOS/Linux 解析失败），推荐使用 `bash package.sh` 或 POSIX zip 工具打包。
> 3. `plugin.yaml` 启用了严格字段校验（`deny_unknown_fields`），出现任何未定义字段都会直接导致加载失败。
> 4. 支持 Android 的插件必须写明 `platforms: [windows, macos, linux, android]`；不写等于只支持三个桌面平台。v1.0.2 及更早的客户端不认识这个字段，会拒绝加载，所以只在桌面运行的插件不要写。

### `ui.style` 与 `ui.script` 铁律

`ui.style` 和 `ui.script` **必须是相对插件目录的文件路径**，客户端会通过 `waken-plugin://localhost/<id>/<file>` 按文件读取：

```yaml
# ✅ 正确写法：填写相对路径
ui:
  style: ui/style.css
  script: ui/theme.js
```

```yaml
# ❌ 错误写法：把整段 CSS 内联写进 plugin.yaml（会导致 404，样式完全不生效）
ui:
  style: |
    :root { --accent: #6750a4; }
```

### 运行时硬性配额

| 限制项 | 固定上限 | 说明 |
| --- | --- | --- |
| 单次 hook 超时 | `2 秒` | 读大文件需在插件内存中保存偏移量分批读取 |
| 线性内存上限 | `16 MiB`（256 页） | 避免一次性把大文件全部读入内存 |
| `provide` 默认节流 | `10000 ms` | 可通过 `interval_ms` 自定义 |
| `site.card_css` 上限 | `8000 字符` | 超过会被截断；花括号必须闭合 |
| 网站卡片展示行 | 最多 `3 行` | 超出第 3 行的 `rows` 会被服务端裁掉 |
| 单文件安装包上限 | `64 MiB` | 拖入安装时的文件体积保护上限 |

---

## 3. 固定变量契约（主题与脚本开发必读）

客户端会迭代优化局部布局，**请优先覆写下方固定的 CSS 变量，不要依赖旧版类名或站点端变量**。

### 3.1 客户端固定 CSS 变量（`v1.0.1` 基线）

#### 表面与容器（三层无边框表面语法）

| 变量名 | 用途 | 默认值（浅色） |
| --- | --- | --- |
| `--body` | 主工作区面板底色 / 卡片内抬升控件底色 | `#ffffff` |
| `--canvas` | 画布基准色 | `#f6f8fb` |
| `--card` | 卡片基准底色 | `#ffffff` |
| `--card-border` | 卡片/子导航边框参考色 | `#e4e9f2` |
| `--surface-group` | 卡片内分组容器（`.surface-group`）底色 | `#f4f6fa` |
| `--well` | 外框、侧栏背景、次级容器底色 | `#f2f4f8` |
| `--well-strong` | 悬停加深或强调井底色 | `#e7ebf1` |

#### 文字与图标层级

| 变量名 | 用途 | 默认值 |
| --- | --- | --- |
| `--ink-strong` | 主标题、核心数值、选中态文字 | `#161d28` |
| `--ink` | 正文与设置项主文案 | `#25303f` |
| `--ink-soft` | 次级说明、日志详情 | `#4a5566` |
| `--ink-muted` | 弱化辅助文字、时间戳 | `#6f7a8a` |
| `--ink-faint` | 占位符、图标弱化态 | `#9aa4b3` |

#### 强调色与语义状态色

| 变量名 | 用途 | 默认值 |
| --- | --- | --- |
| `--accent` | 主强调色（链接、选中图标、主操作） | `var(--sky-600)` |
| `--accent-faint` | 主强调色浅底容器（图标底色、徽章） | `rgba(39, 85, 164, 0.08)` |
| `--sky-500` / `--sky-600` / `--sky-700` | 强调色阶 | `#3a6cbe` / `#2755a4` / `#1d4385` |
| `--tone-ok` | 正常 / 同步中 | `#1f9d55` |
| `--tone-warn` | 警告 / 提示 | `#c9820a` |
| `--tone-bad` | 错误 / 危险 | `#d14343` |
| `--tone-off` | 离线 / 暂停 / 中性 | `#b6bfcb` |

#### 圆角、阴影与等宽字体

| 变量名 | 用途 | 默认值 |
| --- | --- | --- |
| `--radius-panel` | 桌面端主工作区圆角 | `20px` |
| `--radius-group` | 分组卡片圆角 | `14px` |
| `--radius-field` | 输入框 / 下拉框圆角 | `10px` |
| `--radius-lg` / `--radius` / `--radius-sm` | 通用大 / 中 / 小圆角 | `16px` / `12px` / `8px` |
| `--shadow-panel` / `--overlay-shadow` | 主面板与弹窗/浮条阴影 | 见客户端 `styles.css` |
| `--mono` | 等宽字体栈（设备 Key、JSON、版本标签） | `"Cascadia Code", "Consolas", ...` |

#### PrimeVue 4 控件桥接变量

改写按钮、开关、输入框、下拉菜单和弹窗外观时，优先覆写 PrimeVue 官方 token 变量（与深浅色模式完全兼容）：

- 主色与内容：`--p-primary-color`、`--p-primary-contrast-color`、`--p-primary-hover-color`、`--p-content-background`、`--p-content-border-color`、`--p-content-color`、`--p-text-color`
- 表单控件：`--p-form-field-*`、`--p-inputtext-*`、`--p-select-*`、`--p-select-overlay-*`、`--p-select-option-*`、`--p-textarea-*`
- 按钮与开关：`--p-button-border-radius`、`--p-button-primary-*`、`--p-button-secondary-*`、`--p-button-text-*`、`--p-toggleswitch-*`
- 浮层组件：`--p-dialog-*`、`--p-popover-*`、`--p-tooltip-*`、`--p-toast-*`、`--p-message-*`

> **禁止混用变量**：
> - 客户端里**不存在** Waken-Wa 网站端的 `--foreground` / `--background` 变量（这两个变量只在 `site.card_css` 中有效，不可用于桌面客户端 `ui/style.css` 或 `ui/*.js`）。
> - 不要依赖早期旧版已废弃的类名或变量（如 `.glass-card`、`.overview-item`、`.settings-document`、`.ambient-bg`、`--surface-0`、`--bg-base`）。
> - 完整参考实现见本仓库的 [`md3-theme/ui/style.css`](./md3-theme/ui/style.css) 与 [`md3-theme/ui/theme.js`](./md3-theme/ui/theme.js)。

### 3.2 宿主自动注入的固定配置变量（WASM 内通过 `config::get` 读取）

| 固定键名 | 示例值 | 用途 |
| --- | --- | --- |
| `waken.locale` | `"zh-CN"` / `"en-US"` | 本地化插件文案 |
| `waken.utc_offset_minutes` | `"480"` | WASI 无时区库，按本地自然日统计时必须使用 |
| `waken.pid` | `"12345"` | 本机 RPC 协议（如 Discord IPC）握手所需 |

### 3.3 `allowed_paths` 固定占位符

| 占位符语法 | 解析规则 |
| --- | --- |
| `~` / `~/.claude` | 展开为当前用户主目录（自动规范化 Windows/Unix 分隔符） |
| `${VAR:-fallback}` | 优先读取环境变量 `VAR`，为空时回退到 `fallback` |
| `{setting:key}` | 读取本插件 `settings` 中 `key` 的当前值，修改设置后自动重新挂载 |

---

## 4. 快速开始：写一个最小插件

### 场景 A：纯界面主题插件（推荐从 `md3-theme` 复制修改）

1. 新建 `my-theme/Cargo.toml`（按第 1 节锁定依赖版本）与 `my-theme/src/lib.rs`：
   ```rust
   use extism_pdk::*;

   #[plugin_fn]
   pub fn noop() -> FnResult<()> {
       Ok(())
   }
   ```
2. 编写 `my-theme/plugin.yaml`：
   ```yaml
   id: my-theme
   name:
     zh-CN: 我的主题
     en-US: My Theme
   version: 1.0.0
   entry: plugin.wasm
   hooks: []
   ui:
     style: ui/style.css
   ```
3. 编写 `my-theme/ui/style.css`，仅覆写第 3.1 节列出的固定 CSS 变量：
   ```css
   :root {
     --accent: #0b57d0;
     --accent-faint: #d3e3fd;
     --p-primary-color: #0b57d0;
   }
   ```
   > 仅声明 `ui.style` 时，只会请求非敏感权限「修改界面样式」，不会弹出高危红框提示；需要按设置项动态切换色板/暗黑模式时，再配合轻量的 `ui.script`（参考 [`md3-theme`](./md3-theme)）。

### 场景 B：状态 / 网站卡片 / 动作 Hook 插件

- 状态采样：`hooks: [provide, transform, metadata]`，参考 [`ai-agent-status`](./ai-agent-status) 与 [`examples/`](./examples/)。
- 动作转发：`hooks: [after_action]`，参考 [`discord-status`](./discord-status)。
- 网站卡片必须先检测输入中的 `server.pluginDisplay` 非空再写入 `metadata.plugins.<id>.display`，且 `rows` 不超过 3 行。

---

## 5. 构建、安装与热重载调试

### 5.1 构建与打包

```bash
# 安装固定目标（若已安装 rustup 且使用本仓库 rust-toolchain.toml 会自动配置）
rustup target add wasm32-wasip1

# 格式检查 + 编译检查
cargo fmt --all --check
cargo check --locked --target wasm32-wasip1

# 一键构建并打包全部顶层插件到 dist/
bash package.sh
```

### 5.2 安装到客户端（支持多插件拖入）

1. 打开 Waken-Wa Reporter，进入左侧栏 **「扩展」** 并开启右上角 **「插件」** 开关。
2. 支持 4 种安装方式：
   - **拖入安装（推荐）**：直接从文件管理器把一个或多个 `.zip` / `.wasm` 拖进「扩展」页面，客户端会按队列逐一展示权限并安装启用；
   - **本地多选**：点击选择文件按钮或拖放区，一次选中多个 `.zip` / `.wasm`；
   - **URL 下载**：粘贴 `.zip` / `.wasm` 链接点击下载；
   - **热重载开发目录**：点击「打开插件目录」，把插件文件夹放进 `plugins/<id>/`，之后每次覆盖 `plugin.wasm`、`plugin.yaml` 或 `ui/*`，客户端会在 300ms 防抖后自动热重载，无需重启。

---

## 6. 常见踩坑速查

| 现象 | 原因 | 解决方法 |
| --- | --- | --- |
| 主题插件启用了但界面毫无变化 | 把 CSS 直接内联写进了 `plugin.yaml` 的 `ui.style`，或使用了旧版类名/未定义变量 | 改为独立文件 `ui/style.css`，在 `plugin.yaml` 写 `style: ui/style.css`，优先覆写第 3.1 节固定变量 |
| Windows 打包的 `.zip` 在 macOS/Linux 报错 | 用 PowerShell `Compress-Archive` 写入了 `ui\style.css` 反斜杠路径，或外层多套了一层目录 | 确保 `plugin.yaml` 在 zip 根目录，并用正斜杠 `/` 打包（使用 `bash package.sh`） |
| 设置项为空字符串时插件读取报错 | Extism 将空字符串视为未配置（`None`） | 用 `config::get(key)?.unwrap_or_default()` 安全兜底 |
| 网站卡片第 4 行或 `title`/`quote` 不显示 | 服务端强制限制每张卡片最多 3 行 `rows`，且忽略非标准字段 | 控制在 3 行以内，仅使用 `card` + `rows[{ icon, text, detail, url }]` |
| 禁用/重载主题后残留属性或样式 | `ui.script` 未返回清理函数 | 在 `export default function setup(waken)` 中返回清理函数，移除自定义 `data-*` 属性与监听器 |
