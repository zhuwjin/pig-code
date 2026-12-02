# NSH 新版本待办

当前桌面端与 CI 使用的 NSH CLI 版本为 `v0.8.0`（见 `.github/workflows/check.yml`；Rust 后端已解耦，不再直接依赖 `nsh-*` crate）。

本文只记录尚未完成的、依赖 NSH 新版本的事项，不记录 Pig Code 自己的功能 TODO，也不记录已经接入的历史。已完成的历史记录见 [NSH_UPSTREAM_HISTORY.md](./NSH_UPSTREAM_HISTORY.md)。NSH main 中存在某项实现，不代表它已经发布，也不代表可以直接替换当前版本；升级时必须重新检查公开 API 和兼容性。

## 插件引擎

### 1. 插件 Engine 的真实内存与 CPU 用量

**现状**

`docs/PLUGIN_SYSTEM.md` 已明确：NSH 尚未公开按 Engine 查询真实总内存与 CPU 用量的接口。当前资源预算只能作为上限，不能伪装成实际用量。

0.6.0 复核：`nsh_engine::perf::PerfMonitor` 可以按 Engine 提供 JS 堆、JS 对象、节点和 Engine 线程忙碌时间；`ProcessSampler` 的 CPU 与实际内存则是整个宿主进程的数据，不能归因给某个插件 Engine。因此这些接口仍不满足本项的完整验收条件。

0.7.0 复核：上述接口的归属和语义未变，仍不能提供每个插件 Engine 的真实总内存与 CPU 用量。

0.8.0 复核：`PerfMonitor` 与 `ProcessSampler` 归属和语义未变，仍为进程级资源采样，继续待办。

**升级后的处理**

待 NSH 提供查询接口后，再接入遥测字段，保持现有插件包和协议主版本兼容。

**验收**

- 遥测展示真实测量值，并标明数据来源。
- 无接口或查询失败时不显示虚假的实际用量。
- 资源上限和超时行为保持独立，不因展示用量而改变。

**参考**

`docs/PLUGIN_SYSTEM.md` 的 “Resource budgets and isolation” 部分。

## 平台问题

### 2. macOS 原生 `Input` 滚动后的短暂空白

**现状**

NSH 0.3.0 的 macOS 后端在滚动时先通过 `sublayerTransform` 移动图层，停止后再同步 AppKit 的真实视图位置。最后一次滚动后的提交延迟为 140ms；显示链路仍忙时会继续重试，并允许等到静止后的 1000ms。相关实现位于 `crates/nsh-platform-macos/src/scroll.rs` 和 `view.rs`。

实际界面中，单行和多行原生 `Input` 的文字会在快速滚出并返回视口后短暂空白，边框和滚动条仍正常，输入值没有丢失。普通单行搜索框也能复现，因此不能把原因归结为多行 JSON 输入框未限制高度。`Scroll`、`List.header` 和可回收的普通 `List` 行均有此现象；这不是应用额外添加的 CSS 动画。

模型编辑弹窗的多行 JSON 输入框仍应单独补上固定或最大高度，这是布局改进，不能作为本问题的根治方式。

**复现**

`examples/repros/` 保留了依据官方 API 编写的独立场景 `InputScrollRepro.tsx`（不是官方示例原文件）：

```sh
nsh run examples/repros/InputScrollRepro.tsx --target macos --window-size 900x700
```

在第一个输入框输入 `e`，滚到列表底部，停留几秒后快速滚回顶部，观察文字是否短暂空白。两个输入框都是普通 `List` 行，离屏后会被回收；多行 JSON 输入框固定为官方示例使用的 `height: 110`。

自动化读取已确认：

- 滚动前为 `e` 和 422 个 JSON 字符。
- 普通 `List` 行滚出视口后，两个输入框被回收，读取结果均为 `null`。
- 滚回后输入框重建，恢复为 `e` 和 422 个 JSON 字符。

**上游参考**

2026-11-02 检查 NSH `main@142565666c786e33b1c8dfec339121eea1178dd1`，尚未发现针对此问题的修复：`COMMIT_MS = 140`、`REST_WAIT = 1000`、图层滚动和延迟提交 bounds 的机制均保留。

0.6.0 已加入针对性改动：`scroll.rs` 的 `apply_offset` 在滚动子树包含原生 Input 时（`input_count != 0`）逐帧调用 `commit_bounds`，让 AppKit 的可见区域跟随实时偏移，不再对这些 Input 使用图层位移加延迟提交。`COMMIT_MS` 和 `REST_WAIT` 仍用于不含 Input 的普通滚动。该改动直接对应文字空白的原因，但当前升级环境是 Windows，仍须在 macOS 上运行同一复现页并完成下方验收后才能关闭本项。

0.7.0 的 macOS `scroll.rs` 保留了上述 Input 逐帧提交逻辑；本项仍需按同一复现页进行人工视觉验收，不能只凭源码或自动化节点断言关闭。

0.8.0 复核：`crates/nsh-platform-macos/src/scroll.rs` 仍保留 `input_count != 0` 立即提交 bounds 逻辑，仍待 macOS 实机视觉验收后关闭。

**升级后的处理**

- 检查新版是否修改滚动时的图层变换、bounds 提交时机或原生输入框同步方式。
- 用同一复现页验证 `Scroll` 和可回收的普通 `List` 行，不能只检查数据是否保留，也不能只依赖自动化截图。
- 不通过清空并重写输入值来掩盖问题。

**验收**

- 快速来回滚动及停留后，单行文字和多行 JSON 均不出现短暂空白。
- 输入框被回收和重建时，外层状态及用户正在编辑的内容保持正确。
- 普通表单、外观搜索框和模型编辑弹窗均通过相同场景检查。

### 3. VT 把 `CSI < u` 误判为恢复光标

**现状**

NSH 0.6.0 的 `crates/nsh-base/src/term/vt.rs` 仍在 `csi_dispatch` 中通过 `'u' if !private` 把 `CSI < u` 交给 `restore()`，没有要求 `intermediates.is_empty()`。Claude Code 等 TUI 会发送 `ESC[<u`（kitty keyboard protocol 查询）；模拟器把 `CSI < u` 当成 `CSI u`（恢复光标），在 TUI 退出时把光标恢复到较早保存的位置，PowerShell 随后把新提示符打印到 TUI 内容上方。

**复现**

在终端运行 `claude`，等待安全确认界面出现后按 Esc/选择 No 退出。提示符会出现在 Claude 界面上方。抓取原始 PTY 字节并直接喂给 `VtEmulator`，可见退出序列里的 `ESC[<u` 使光标从第 19 行跳到第 2 行；过滤该序列后，光标停在 TUI 下方第 18 行。

**上游修复**

`'u'` 和 `'s'` 都应只在 `intermediates.is_empty()` 时分别恢复/保存光标，例如：

```rust
'u' if !private && intermediates.is_empty() => self.restore(),
's' if !private && intermediates.is_empty() => self.save(),
```

**当前规避**

`crates/pig-daemon/src/terminal.rs` 的 `filter_kitty_keyboard` 在 PTY 输出进入官方 Terminal 前丢弃带 `<`、`>` 或 `=` 中间字节、以 `u` 结尾的 CSI 序列，并用 `filter_carry` 处理跨读取块的拆分。`0.8.0` 的 `crates/nsh-base/src/term/vt.rs` 仍未为 `'s'` / `'u'` 增加 `intermediates.is_empty()` 条件，因此继续保留此过滤；上游修复后应删除。

### 4. Windows（`noMeiryoUI` 修改系统字体字符集后）原生 `<Input>` 忽略纯西文等宽字体（`font-mono` / `Consolas` / `Cascadia Mono`）

**现状**

当 Windows 通过 `noMeiryoUI` 等工具把 `WindowMetrics\MessageFont` 改为含具体中文字符集的字体（`lfCharSet = GB2312_CHARSET (134)`，而非 Windows 默认的 `DEFAULT_CHARSET (1)`）时，前台运行 `nsh run` 的 `<Input>`（`crates/nsh-platform-windows/src/text_input.rs` 无窗口 RichEdit）设置纯西文等宽字体——包括 Tailwind `font-mono`（在 `text.rs` 中映射到 `Consolas`）以及显式 `style={{ fontFamily: "Consolas" }}` / `"Cascadia Mono"`——会失效并回退为非等宽无衬线字体；在同一输入框内交互键入新字符时，新旧文本还会出现字形与字号不一致。同页 `<Text class="font-mono">`（DirectWrite）、含 CJK 字形的等宽字体（如 `Sarasa Mono SC`），以及恢复 Windows 默认 `WindowMetrics`（`lfCharSet = DEFAULT_CHARSET`）后均正常。

已向 NSH 上游提交 Issue：[longbridge/nsh#3956](https://github.com/longbridge/nsh/issues/3956)。

**定位原因**

- `noMeiryoUI` 调用 `SPI_SETNONCLIENTMETRICS` 时会将所选字体的具体 `lfCharSet`（如 `134` = `GB2312_CHARSET`）写入 `WindowMetrics\MessageFont`。
- `text_input.rs` 的 `apply_formats_to` 构造 `CHARFORMAT2W` 时仅设置了 `CFM_FACE` + `szFaceName`，未包含 `CFM_CHARSET`（例如 `DEFAULT_CHARSET`），导致 RichEdit 继承系统的 `GB2312_CHARSET` 并拒绝不声明该字符集的纯西文等宽字体。

**临时规避**

恢复系统默认 `WindowMetrics`（取消 `noMeiryoUI` 设置），或在「设置 → 外观 → 等宽字体」中显式选择包含 CJK 字符集的等宽字体（如 `Sarasa Mono SC` / `等距更纱黑体 SC`）。

**升级后的处理与验收**

- 关注 [longbridge/nsh#3956](https://github.com/longbridge/nsh/issues/3956) 修复进展；升级后验证即使在自定义 `WindowMetrics`（非 `DEFAULT_CHARSET`）下，`font-mono`、`Consolas`、`Cascadia Mono` 输入框的初始值与手打字符仍稳定渲染为对应等宽字体。

## 升级检查

后续升级 NSH 时，先处理公开 API 的兼容变化，再运行：

```sh
nsh check && nsh test
```

另外用真实长会话检查流式输出、展开/收起、上翻和“最新消息”按钮；用 `App.stream-scroll.fixture.tsx` 复验上滚不被拉回。检查 Windows 实际渲染，不能只依据类型检查或静态截图验收。
