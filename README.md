# 摩卡局域网考试系统（Rust 版）

作者：苏扬 · 组织：NTZZ

本项目是把同级 Electron 工程 `../Mocha` 用 **Rust 1.100.1** 重写的双端局域网考试系统。桌面窗口与界面资源由 **Tauri 2.10** 承载，原有的 HTML、CSS、渲染器交互脚本和 SVG 图标逐字节复用，因此视觉样式、深浅色主题、布局、弹窗和快捷键保持一致；Electron 主进程、预加载桥、共享业务模块、局域网服务与客户端后台状态机全部由 Rust 实现。

## 技术栈与目录

- Rust `1.100.1`（Windows GNU 目标 `1.100.1-x86_64-pc-windows-gnu`，工具链固定在 `rust-toolchain.toml`）
- Tauri `2.13.1`（无边框窗口、WebView2、内嵌前端资源）
- Rust `rusqlite`（SQLite3，bundled 编译，无外部 SQLite 依赖）与自动评分
- Hyper HTTP 服务、Reqwest HTTP 客户端、UDP 广播/组播局域网发现、异步 Tokio
- DOCX（未压缩 ZIP + WordprocessingML）与原版逐字节同结构

目录结构：

```text
crates/
  mocha-core/            # Rust 核心业务：解析、评分、SQLite、DOCX、LAN、服务端与客户端状态机、模拟器
  mocha-shell/           # Tauri 窗口创建、尺寸/位置恢复、图标、单实例窗口控制与桥接脚本
apps/
  server/                # 服务端 Tauri 应用（内层 GUI 程序）
  client/                # 客户端 Tauri 应用（内层 GUI 程序）
  launcher-server/       # 服务端单文件便携启动器
  launcher-client/       # 客户端单文件便携启动器
ui/                      # 从原项目原样复制的页面、CSS、图标与兼容桥 bridge.js
vendor/tauri-build/      # 修正 GNU 目标目录推断与 WebView2Loader.dll 复制路径的构建脚本
assets/                  # Windows EXE 图标
scripts/                 # 构建、开发运行、测试与 windres 路径包装工具
```

`ui/src` 下的 HTML、CSS、JS 与 SVG 和原工程对应文件完全一致；`bridge.js` 只在初始化时挂载与 Electron `contextBridge` 相同的 `window.serverApi`、`window.examApi` 和 `window.desktop` 对象，因此渲染器无需改动。

## 为什么外窗只有一个 EXE

原工程打包的是 electron-builder `portable` 单文件：外层程序释放内层应用到临时目录后启动。Rust 版采用同样结构：

- 外层便携 EXE 内嵌内层 Rust GUI 可执行文件和 GNU 下动态链接所需的 `WebView2Loader.dll`。
- 双击外层 EXE 后释放到固定缓存目录 `%TEMP%\MochaExamPortable\mocha-portable-client\` 或 `mocha-portable-server\`（无 PID，路径固定；构建哈希与文件大小一致时直接复用缓存不重复写入，退出后不删除缓存目录）。固定路径可避免 Windows 防火墙因路径变化反复弹窗。
- 外层通过 `PORTABLE_EXECUTABLE_DIR` 把自身所在目录传给服务端，所以 `results\` 按需生成在双击的那个 EXE 旁边，而不是缓存目录。
- 服务端与客户端各自只允许运行一个实例（使用官方 `tauri-plugin-single-instance` 插件，按各自应用 `identifier` 区分互斥锁，互不影响，可同时各开一个）；重复启动时会恢复并聚焦已有窗口并立即退出新实例。
- Windows 自带的 Microsoft Edge WebView2 Runtime 由系统提供（Windows 10/11 通常已预装）；如精简系统缺少该运行时，需先安装 WebView2 Runtime。

## 环境要求

1. Rust `1.100.1` GNU 工具链（项目首次运行 `cargo` 时 rustup 会按 `rust-toolchain.toml` 自动准备）：

   ```bash
   rustup toolchain install 1.100.1-x86_64-pc-windows-gnu --profile minimal
   ```

2. MSYS2 MinGW-w64 工具链（用于 C/C++ 链接、SQLite bundled 编译和 `windres`），默认目录 `C:\msys64\mingw64\bin`。若安装在其他目录，设置环境变量 `MINGW_BIN`。

   本机没有 MSVC `cl/link`，而 GNU 版 Rust 使用 MinGW `x86_64-w64-mingw32-gcc` 链接；MSYS 自带的 Cygwin `/usr/bin/windres` 会错误解析反斜杠 Windows 路径，因此项目提供 `scripts/windres-wrapper.rs` 并在构建时自动编译一个小包装器放到 `scripts/winres-bin/windres.exe`，只把资源文件路径转为正斜杠再转交真实 MinGW `windres`。

## 运行与测试

### 开发模式运行

```bash
# Git Bash，工作目录为 Mocha-Rust/
bash scripts/dev.sh server
bash scripts/dev.sh client
```

PowerShell 对应命令：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/dev.ps1 -Mode server
powershell -ExecutionPolicy Bypass -File scripts/dev.ps1 -Mode client
```

也可以在已配置好 `scripts/winres-bin` 和 MinGW `PATH` 后直接执行：

```bash
cargo run -p mocha-server
cargo run -p mocha-client
```

### 自动化测试

```bash
bash scripts/test.sh
# 或 PowerShell：
# powershell -ExecutionPolicy Bypass -File scripts/test.ps1
```

Rust 集成测试位于 `crates/mocha-core/tests/core_tests.rs`，共 9 个测试，覆盖原 Node 测试中的：

- 试卷格式校验、列表嵌套题型、客户端试卷脱敏与示例卷题量/分值；
- 五种题型评分规则（多选全对、填空备选/可选内容/大小写、简答关键词比例、最终四舍五入）；
- SQLite 建库、读取、评分写回、考生改名/改学号更新与 IP 入库；
- DOCX 文件头、存储 ZIP 三个固定条目、正文与质量分析内容；
- 窗口边界恢复与状态持久化、外网双站点任意可达检测；
- 服务端健康检查、登录、心跳、提交、导出、状态恢复、重置、删除试卷；
- 完全重复登录的活跃/IP/已提交拦截与同 IP 续考、部分身份重复确认、删除考生强制退出与重登；
- 未登录客户端登记、登录/退出登录状态；
- 真实 Rust 客户端自动发现、提交、身份修改同步与强制下线。

测试还包含两条跨版本互通链路：

1. 原 Electron 工程的 JS `exam.js` 生成的 SQLite 上传给 Rust 服务端评分，再由 Node 回读校验；
2. Rust 客户端连接原 Electron 工程的 `ExamService`，自动发现、登录并上传数据库，由原 Node 服务端评分到 100 分。

原 Electron 基线测试也可继续运行（19 项）：

```bash
cd ../Mocha && npm test
```

## 打包单文件免安装 EXE

Git Bash：

```bash
bash scripts/build.sh
```

PowerShell：

```powershell
powershell -ExecutionPolicy Bypass -File scripts/build.ps1
```

调试版内层程序可用 `bash scripts/build.sh --debug` 或 `scripts/build.ps1 -Debug`（便携启动器仍输出到 `dist/`）。

打包产物：

```text
dist/server/摩卡局域网考试系统-服务端.exe
dist/client/摩卡局域网考试系统-客户端.exe
```

`dist/server` 与 `dist/client` 各自目录里只需要对应的这一个 EXE；运行时成绩与导出 Word 写入该 EXE 同级目录下的 `results\`。

## 模拟考试（纯 Rust）

不再依赖 Electron。先启动服务端并在界面导入 `测试试卷.md`，然后执行：

```bash
export PATH="$PWD/scripts/winres-bin:/c/msys64/mingw64/bin:$PATH"
cargo run -p mocha-core --bin simulate
# 不想自动弹出额外客户端时加 --no-client：
# cargo run -p mocha-core --bin simulate -- --no-client
```

模拟器行为与原版一致：随机生成 25–50 名 `2401` 班考生，除最后一名外自动登录，20 人随机作答并提交 SQLite，其余保留部分作答并持续心跳；若找到客户端 EXE 会再启动 1 个真实客户端。控制台打印最后一名考生的班级、姓名和学号，供手动登录验证。按 `Ctrl+C` 停止模拟心跳。

## 局域网协议与数据兼容性

端口与原系统完全相同，可与未修改的 Electron 端混合组网：

| 协议 | 端口 | 用途 |
| --- | --- | --- |
| UDP | 41234 | 服务端发现与广播响应 |
| UDP | 41235 | 客户端发现与扫描接收 |
| TCP | 41731 | 试卷、心跳、登录、身份检查与 SQLite 成绩传输 |

- UDP 消息协议字段为 `protocol: "lan-exam-v1"`，服务端每 500ms 扫描广播地址，客户端每 500ms 发送 `hello`、健康检查和心跳；1.8 秒未收到上报即离线。
- HTTP 接口路径、请求方法、状态码、JSON 字段和错误文本均按原服务端实现，包括 `/api/health`、`/api/paper`、`/api/dashboard`、`/api/identity-check`、`/api/submission-status`、`/api/login`、`/api/heartbeat`、`/api/logout` 与 `PUT /api/results/:classId`。
- 客户端提交数据库仍包含 `metadata`、`answers`、`summary` 三张表，`format_version = 2`，写入局域网 IP，文件名格式为 `班级-姓名-学号-candidateId.sqlite3`。服务端写入每题得分、原始总分和整数最终成绩。
- 重复登录强制规则与原版一致：仅完全相同的班级/姓名/学号在未提交、已不活跃且同 IP 时可续考；正在考试、已提交或 IP 不同均拒绝并推送登录拒绝消息卡片。
- 考试状态保存在系统临时目录的 `.exam-state.json`（Windows 下自动设为隐藏文件）；启动服务端不创建 `results` 目录，仅在导出成绩或接收考生提交时按需创建；启动检测到 `%APPDATA%\LanExamServer\current-paper.md` 时弹出“恢复上次考试”确认框。用户配置与客户端会话文件分别保存在 `%APPDATA%\LanExamServer` 和 `%APPDATA%\LanExamClient`，文件名与原项目一致。
- 窗口位置、尺寸、最大化状态记录于各自配置目录的 `window-state.json`；支持主题切换、列表/网格视图、设置开关、未读消息管理、`F12` 开发者工具开关。

开发环境若设置了 `MOCHA_APPDATA_DIR` 环境变量，配置目录会改到该目录下（默认不设置即使用原 `%APPDATA%` 路径），便于隔离测试。
