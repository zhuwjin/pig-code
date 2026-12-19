# NSH 新版本待办

当前桌面端、移动端与 CI 使用的 NSH CLI 版本为 `v0.10.0`（Rust 后端 `crates/*` 已解耦，不再直接依赖 `nsh-*` crate）。

本文只记录尚未完成的、依赖 NSH 新版本的事项，不记录 Pig Code 自己的功能 TODO，也不记录已经接入的历史。已完成的历史记录见 [NSH_UPSTREAM_HISTORY.md](./NSH_UPSTREAM_HISTORY.md)。NSH main 中存在某项实现，不代表它已经发布，也不代表可以直接替换当前版本；升级时必须重新检查公开 API 和兼容性。

## 插件引擎

### 1. 插件 Engine 的真实内存与 CPU 用量

**现状**

`docs/PLUGIN_SYSTEM.md` 已明确：NSH 尚未公开按 Engine 查询真实总内存与 CPU 用量的接口。当前资源预算只能作为上限，不能伪装成实际用量。

0.6.0 复核：`nsh_engine::perf::PerfMonitor` 可以按 Engine 提供 JS 堆、JS 对象、节点和 Engine 线程忙碌时间；`ProcessSampler` 的 CPU 与实际内存则是整个宿主进程的数据，不能归因给某个插件 Engine。因此这些接口仍不满足本项的完整验收条件。

0.7.0 复核：上述接口的归属和语义未变，仍不能提供每个插件 Engine 的真实总内存与 CPU 用量。

0.8.0 复核：`PerfMonitor` 与 `ProcessSampler` 归属和语义未变，仍为进程级资源采样，继续待办。

0.9.0 复核：Rust 后端插件已迁至独立的 `pig-plugin-host`（QuickJS），不再依赖 NSH Engine；上游遥测接口亦未变化，保留记录。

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

0.9.0 复核：继续保留，待 macOS 实机视觉验收后关闭。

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

`crates/pig-daemon/src/terminal.rs` 的 `filter_kitty_keyboard` 在 PTY 输出进入官方 Terminal 前丢弃带 `<`、`>` 或 `=` 中间字节、以 `u` 结尾的 CSI 序列，并用 `filter_carry` 处理跨读取块的拆分。`0.9.0` 的 `crates/nsh-base/src/term/vt.rs` 仍未为 `'s'` / `'u'` 增加 `intermediates.is_empty()` 条件，因此继续保留此过滤；上游修复后应删除。

### 4. `nsh-platform-*` 的 `updater` feature 未透传 `nsh-engine/updater`，导致运行时 OTA 扩展校验丢弃 `HostProfile.parts`

**现状**

NSH `0.10.0` 引入了 `.nshpkg` 扩展与 `HostProfile` 兼容性校验：
- `nsh-engine/src/lib.rs` 中 `UpdaterOverNetwork::host_profile(&self)` 使用了 `#[cfg(all(feature = "js-core", feature = "updater", not(target_arch = "wasm32")))]` 门控。
- 但 `nsh-platform-windows`、`nsh-platform-ios`、`nsh-platform-android` 的 `Cargo.toml` 仅声明了 `updater = ["nsh-core/updater"]`，漏掉了 `"nsh-engine/updater"`（2026-12-18 核对上游 `longbridge/nsh` `main` 分支仍未修复）。
- 结果导致 `nsh package` 构建出的应用在运行时调用 `checkForExtension` / `downloadExtension` 时，`UpdaterOverNetwork::host_profile` 未被编译，静默退回到 `nsh-core::runtime::UpdaterHost::host_profile()` 默认实现，返回一个 `parts` 与 `nshm` 均为空的 `HostProfile`。
- 任何在线下载且依赖可选运行部件（`nsh_engine::host_profile::HOST_PARTS` 中的 `plot`、`editor`、`diff`、`rich-editor`、`term`、`emoji-picker`、`zlib`、`crypto`、`extra-*`）或自定义 `nshm` 的 `.nshpkg` 扩展都会被拒绝，日志输出类似：
  `updates: not offering <id> build <n>: this host cannot run the package: it needs the runtime part 'plot', which the host was built without`。

**上游修复**

在 `nsh-platform-windows`、`nsh-platform-macos`、`nsh-platform-linux`、`nsh-platform-ios`、`nsh-platform-android` 的 `Cargo.toml` 中将 `updater` feature 改为：

```toml
updater = ["nsh-core/updater", "nsh-engine/updater"]
```

或者在 `nsh-engine/src/lib.rs` 中将 `UpdaterOverNetwork::host_profile` 的 `#[cfg]` 与同文件的 `verify_extension` / `host` 字段对齐，移除多余的 `feature = "updater"` 条件。

**当前规避**

- 新增极简桥接 crate `packages/pig-nsh-updater-fix`（位于根 Rust workspace 之外，仅包含 `nsh-core` 与 `nsh-engine = { default-features = false, features = ["updater"] }`，并导出一个空的 `#[native_module("pig-nsh-updater-fix")]`）。
- 在 `apps/desktop/nsh.json` 和 `apps/mobile/nsh.json` 的 `dependencies` 中引用 `pig-nsh-updater-fix`，借由 Cargo feature unification 自动为生成的各平台 runner 开启 `nsh-engine/updater`。
- 同时，宿主应用仍需显式保留希望开放给扩展的可选运行部件（如 `apps/desktop/app/view.tsx` 中通过 `RETAINED_EXTENSION_RUNTIME_PARTS` 引用 `nsh/base/plot`），防止 `nsh package` 裁剪掉宿主自身未直接渲染的部件。

**升级后的处理与验收**

- 升级 NSH 后检查 `nsh-platform-*/Cargo.toml` 或 `nsh-engine/src/lib.rs` 是否已修复。
- 修复后删除 `packages/pig-nsh-updater-fix` 及 `apps/desktop/nsh.json`、`apps/mobile/nsh.json` 中对应的依赖项。
- 重新执行 `nsh package --target windows`，确认依赖 `nsh/base/plot` 的 `com.pigcode.ext.token-stats` 仍可通过插件市场在线下载、安装并重启生效。

### 5. Android `Box.onInterceptTouchEvent` 拦截子视图双指捏合时未启动变换且导致 `velocity` 空指针闪退

**现状**

NSH `0.10.0` 的 `nsh-platform-android/java/com/longbridge/nsh/Box.java:2110-2114` 在同时配置了 `pinch` 和 `pan` 的父容器包含可交互子视图（例如带 `onPress` 的子节点）时：
- 第一根手指的 `ACTION_DOWN` 被子视图消费，父 `Box` 的 `onTouchEvent(ACTION_DOWN)` 从未运行，`velocity` 为 `null`。
- 第二根手指按下触发父 `Box.onInterceptTouchEvent(ACTION_POINTER_DOWN)`：仅设置 `tracking = false; return true;` 就拦截了事件，但**既没有调用 `startTransform(e)`，也没有初始化 `velocity = VelocityTracker.obtain()`**。
- Android 随后不会再把该 `ACTION_POINTER_DOWN` 传给父 `Box.onTouchEvent`，导致后续 `ACTION_MOVE` 因 `transforming == false` 落入 `panning = true` 分支；抬手时 `Box.java:2222` 执行 `velocity.computeCurrentVelocity(1000)` 直接抛出 `NullPointerException` 导致 App 闪退。

**上游修复**

在 `Box.java:2110-2114` 拦截 `ACTION_POINTER_DOWN` 时初始化 `velocity` 并立即调用 `startTransform(e)`，同时在 `Box.java:2220-2227` 对 `velocity != null` 做防御检查。

**当前规避**

`apps/mobile/app/components/image-viewer.tsx` 将手势承接层 `mobile-image-viewer-surface`（挂载 `pinch`、`pan`、`onPress`、`onTouchStart`）与顶部/底部悬浮控制栏拆为兄弟节点，并给内部图片容器 `mobile-image-viewer-frame` 设置 `pointerEvents="none"`，确保所有双指/单指触摸均直接落到同一 `Box` 的 `onTouchEvent`，不经过 `onInterceptTouchEvent` 拦截路径。

## 升级检查

后续升级 NSH 时，先处理公开 API 的兼容变化，再运行：

```sh
nsh check && nsh test
```

另外用真实长会话检查流式输出、展开/收起、上翻和“最新消息”按钮；用 `App.stream-scroll.fixture.tsx` 复验上滚不被拉回。检查 Windows 实际渲染，不能只依据类型检查或静态截图验收。
