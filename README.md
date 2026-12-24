<div align="right">
  <span>[<a href="./README_EN.md">English</a>]</span>
  <span>[<a href="./README.md">简体中文</a>]</span>
</div>

# Waken-Wa 插件市场

[Waken-Wa Reporter](https://github.com/Waken-Wa/waken-wa-reporter) 的官方 WASM 插件、主题与开发示例仓库。

- **下载发布包**：[Releases](https://github.com/Waken-Wa/plugin-market/releases)
- **安装方式**：在客户端左侧栏 **「扩展」** 开启插件开关，支持**直接拖入单个或多个 `.zip` / `.wasm` 安装**，也支持本地多选或填写 URL 下载。
- **开发教程（版本固定与变量规范）**：[**GUIDE.md**](./GUIDE.md) · 底层协议详见 [`waken-wa-reporter/docs/plugins.md`](https://github.com/Waken-Wa/waken-wa-reporter/blob/main/docs/plugins.md)

## 官方插件

| 插件 | 发布包 | 平台 | 权限 | 作用 |
| --- | --- | --- | --- | --- |
| [AI Agent 状态](./ai-agent-status) | `ai-agent-status-<版本>.zip` | 桌面 | 网络（`127.0.0.1`）、目录、界面脚本、改写上报 | 自动探索并只读统计本机 Magpie、Whale、Antigravity、Claude Code 和 Codex 用量，活跃时作为状态上报并附带网站卡片 |
| [BandPort 睡眠状态](./bandport-sleep) | `bandport-sleep-<版本>.zip` | Android、桌面 | 应用广播（`com.bandport.health.ACTION_STATE_EVENT`）、改写上报 | 接收 BandPort 手环状态与睡眠同步广播（支持可选手机勿扰兜底），区分准备睡觉/上床、已睡着与醒来完整睡眠报告卡片 |
| [Discord 状态](./discord-status) | `discord-status-<版本>.zip` | 桌面 | 本地 IPC（`discord-ipc-*`）、读取上报 | 每次上报成功后同步当前应用、窗口标题或播放歌曲到 Discord 个人状态 |
| [Material Design 3 主题](./md3-theme) | `md3-theme-<版本>.zip` | 桌面、Android | 界面样式、界面脚本 | 将客户端界面改造为 Material Design 3（Material You）风格，内置 5 套动态色调、浅色/深色/跟随系统与圆角风格 |

「桌面」指 Windows、macOS 和 Linux。支持 Android 的插件在 `plugin.yaml` 里声明了 `platforms`，需要高于 v1.0.2 的客户端；v1.0.2 及更早的客户端会拒绝加载。

## 示例插件：网站卡片

[`examples/`](./examples/) 展示如何在 Waken-Wa 网站首页与状态卡渲染自定义卡片（`metadata.plugins.<id>.display`，最多 3 行）。示例不随 Release 发布，可按需自行编译。三个示例都支持桌面和 Android：

| 插件 | 用到的能力 | 效果 |
| --- | --- | --- |
| [`coding-card`](./examples/coding-card) | `transform` + `metadata` + 实例内存计时 | 展示当前语言、项目和今日编码时长，默认隐藏具体文件名；Android 上识别 Acode 和 Spck，只显示编辑器和时长 |
| [`meeting-card`](./examples/meeting-card) | `force_rewrite` + `transform` + `metadata` | 检测到会议软件时强制改写为「会议中」并统计会议时长 |
| [`weather-card`](./examples/weather-card) | `allowed_hosts` 联网 + 缓存 | 拉取设定地点的实时天气（Open-Meteo），失败时保留上次结果 |

## 固定构建基线

本仓库通过 [`rust-toolchain.toml`](./rust-toolchain.toml) 与根目录 [`Cargo.toml`](./Cargo.toml) 严格锁定版本：

- 客户端要求：`waken-wa-reporter >= 1.0.1`，声明了 `platforms` 的插件要求高于 1.0.2（宿主 `extism = "=1.42.0"`）
- 锁定依赖：`extism-pdk = "=1.4.1"`、`serde = "=1.0.230"`、`serde_json = "=1.0.157"`
- 编译目标：`wasm32-wasip1`

```bash
rustup target add wasm32-wasip1
cargo fmt --all --check
cargo check --locked --target wasm32-wasip1
bash package.sh
```

打包产物位于 `dist/`：每个插件生成可热重载的目录 `dist/<id>/` 以及可直接拖入安装的 `dist/<id>-<version>.zip`。

完整的开发步骤、客户端固定 CSS 变量表和避坑指南见 [**插件开发指南（GUIDE.md）**](./GUIDE.md)。
