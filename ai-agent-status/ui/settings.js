// Live status preview in this plugin's settings, built on the IPC Bridge:
// `bridge.call("preview")` asks the plugin's `on_message`, and the plugin
// pushes a `preview` event from `provide` whenever it collects usage.

const TEXT = {
  preview: { "zh-CN": "状态预览", "en-US": "Status preview" },
  refresh: { "zh-CN": "刷新", "en-US": "Refresh" },
  idle: { "zh-CN": "暂未检测到活跃的 AI 工具", "en-US": "No active AI tool yet" },
};

export default function setup(waken) {
  waken.mount("plugin-settings", (element) => {
    element.innerHTML = `
      <div class="setting-row">
        <div class="setting-copy">
          <span>${waken.t(TEXT.preview)}</span>
          <small data-preview></small>
        </div>
        <button type="button" class="p-button p-component p-button-secondary p-button-sm">
          <span class="p-button-label">${waken.t(TEXT.refresh)}</span>
        </button>
      </div>`;
    const output = element.querySelector("[data-preview]");
    const show = (preview) => {
      if (preview.active) {
        output.textContent = `${preview.processName} · ${preview.processTitle}`;
      } else if (preview.todayTurns > 0 || (preview.todayTokens ?? 0) > 0) {
        output.textContent = `${waken.t(TEXT.idle)} · ${preview.processTitle}`;
      } else {
        output.textContent = waken.t(TEXT.idle);
      }
    };
    // Fails while Magpie is not running; the preview then goes without it.
    const refresh = () =>
      waken.bridge
        .call("magpie")
        .catch(() => {})
        .then(() => waken.bridge.call("preview"))
        .then(show, (error) => {
          output.textContent = String(error);
        });

    element.querySelector("button").addEventListener("click", refresh);
    const stopListening = waken.bridge.on("preview", show);
    refresh();
    return stopListening;
  });
}
