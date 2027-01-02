# 摩卡局域网考试系统

作者：苏扬 · 组织：NTZZ

摩卡局域网考试系统是基于 **Rust 1.100.1** 与 **Tauri 2.13.1** 开发的局域网考试软件，包含服务端与客户端两个桌面程序。界面使用 HTML、CSS 和 JavaScript 编写，通过系统 WebView2 渲染；试卷解析、自动评分、SQLite 成绩库、Word（DOCX）导出、局域网发现、HTTP 服务与客户端后台状态机全部由 Rust 实现。

当前版本：`v1.2.1`。

## 技术栈与目录

- Rust `1.100.1`（Windows GNU 目标 `1.100.1-x86_64-pc-windows-gnu`，工具链固定在 `rust-toolchain.toml`）
- Tauri `2.13.1`（无边框窗口、WebView2、内嵌前端资源）与官方 `tauri-plugin-single-instance` 单实例插件
- Rust `rusqlite`（SQLite3，bundled 编译，无外部 SQLite 依赖）与自动评分
- Hyper HTTP 服务、Reqwest HTTP 客户端、UDP 广播局域网发现、异步 Tokio
- DOCX（未压缩 ZIP + WordprocessingML）成绩质量分析导出

目录结构：

```text
crates/
  mocha-core/            # Rust 核心业务：解析、评分、SQLite、DOCX、LAN、服务端与客户端状态机、模拟器
  mocha-shell/           # Tauri 窗口创建、尺寸/位置恢复、图标、窗口控制与桥接脚本
apps/
  server/                # 服务端 Tauri 应用（内层 GUI 程序）
  client/                # 客户端 Tauri 应用（内层 GUI 程序）
  launcher-server/       # 服务端单文件便携启动器（外层 EXE）
  launcher-client/       # 客户端单文件便携启动器（外层 EXE）
ui/                      # 服务端与客户端前端页面、样式、图标与桥接脚本 bridge.js
vendor/tauri-build/      # 修正 GNU 目标目录推断与 WebView2Loader.dll 复制路径的构建脚本
assets/                  # Windows EXE 图标与状态 SVG
scripts/                 # 构建、开发运行、测试与 windres 路径包装工具
测试试卷.md              # 符合当前出卷规范的示例试卷
出卷指南.md              # 试卷 Markdown 格式指南与各题型范例
测试脚本.ps1             # 一键启动服务端、载入试卷并模拟多名学生的本地测试脚本
```

`ui/src` 下分别存放服务端与客户端的 HTML、CSS 和交互脚本；`bridge.js` 在页面初始化时挂载 `window.serverApi`、`window.examApi` 和 `window.desktop` 对象，前端通过它们调用 Tauri 命令、订阅后端事件并控制窗口。

## 便携单文件结构

发布产物采用“外层便携启动器 + 内嵌内层程序”的单文件形式：

- 外层便携 EXE 内嵌内层 Rust GUI 可执行文件和 GNU 下动态链接所需的 `WebView2Loader.dll`。
- 双击外层 EXE 后释放到固定缓存目录 `%TEMP%\MochaExamPortable\mocha-portable-client\` 或 `mocha-portable-server\`（无 PID，路径固定；内容一致时直接复用缓存不重复写入，退出后不删除缓存目录）。固定路径可避免每次运行生成随机路径导致无法缓存或 Windows 防火墙反复弹窗询问联网权限。
- 外层通过 `PORTABLE_EXECUTABLE_DIR` 把自身所在目录传给内层程序，因此 `results\` 按需生成在双击的那个 EXE 旁边，而不是临时缓存目录。
- 服务端与客户端各自只允许运行一个实例（官方 `tauri-plugin-single-instance` 插件，按各自应用 `identifier` 区分互斥锁，互不影响，可同时各开一个）；重复启动时会恢复并聚焦已有窗口并立即退出新实例。
- Windows 自带的 Microsoft Edge WebView2 Runtime 由系统提供（Windows 10/11 通常已预装）；精简系统如缺少该运行时，需先安装 WebView2 Runtime。

## 环境要求

1. Rust `1.100.1` GNU 工具链（首次运行 `cargo` 时 rustup 会按 `rust-toolchain.toml` 自动准备）：

   ```bash
   rustup toolchain install 1.100.1-x86_64-pc-windows-gnu --profile minimal
   ```

2. MSYS2 MinGW-w64 工具链（用于 C/C++ 链接、SQLite bundled 编译和 `windres`），默认目录 `C:\msys64\mingw64\bin`。若安装在其他目录，设置环境变量 `MINGW_BIN`。

   GNU 版 Rust 使用 MinGW `x86_64-w64-mingw32-gcc` 链接；MSYS 自带的 Cygwin `/usr/bin/windres` 会错误解析反斜杠 Windows 路径，因此项目提供 `scripts/windres-wrapper.rs` 并在构建时自动编译一个包装器放到 `scripts/winres-bin/windres.exe`，把资源文件路径转为正斜杠再转交 MinGW `windres`。

## 运行与测试

### 开发模式运行

修改 `ui/` 下的页面、样式或脚本后，建议用开发模式直接运行以立即看到改动（不要用外层便携 EXE，便携 EXE 内嵌的是构建时的静态资源）：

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

也可以先执行一次 `scripts/build.ps1` 准备 `scripts/winres-bin` 后，直接用 `cargo run -p mocha-server` / `cargo run -p mocha-client` 启动。

### 自动化测试

```bash
bash scripts/test.sh
# 或 PowerShell：
# powershell -ExecutionPolicy Bypass -File scripts/test.ps1
```

测试只依赖 Rust 工具链，不需要 Node.js 或 Electron 工程；为避免 41731 端口与内存状态冲突，固定使用 `--test-threads=1` 串行执行。

`crates/mocha-core/tests/core_tests.rs` 目前共 15 个测试，覆盖：

- 试卷解析与校验（题型旁标注分值、填空每空一行答案、简答括号内嵌关键词、`[]` 可选项标记、题目脱敏）；
- 五种题型评分规则（多选、填空备选与大小写、简答关键词比例、最终四舍五入）；
- SQLite 建库、读取、评分写回与成绩往返，DOCX 结构检查；
- 导出成绩只生成 `质量分析提示词与参考数据.docx`，按班级分表（学号、姓名、各题型正确数/题量、正确率、总分）；
- 端口 `41731` 被占用时的后续端口回退，以及 UDP 发现与客户端请求使用实际端口；
- 完全重复登录的活跃/IP/已提交拦截与同 IP 续考，同班同学号不同姓名拒绝并推送登录拒绝消息，同名不同学号确认，老师修改考生资料防重复冲突，删除考生强制退出与重登；
- 真实 Rust 客户端自动发现、提交、身份修改同步与强制下线；
- 服务端状态定期落盘（高频心跳下不饿死）、`results/` 已交成绩在恢复考试时找回，以及模拟崩溃后的状态恢复。

其中 2 个早期为跨语言对比编写的互通测试，会在检测到同级目录存在旧版 Node 工程目录时才执行，检测不到时自动跳过（打印“跳过：未找到原 Electron 工程”），不影响其余测试全部通过。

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

`dist/server` 与 `dist/client` 各自目录里只需要对应的这一个 EXE；运行时成绩与导出的 Word 文档写入该 EXE 同级目录下的 `results\`（仅在导出成绩或收到考生提交时按需创建 `results\`）。两个 EXE 的版本号在根 `Cargo.toml` 的 workspace `version` 以及两端 `tauri.conf.json` 和 launcher `build.rs` 中统一维护。

## 模拟考试

方式一：根目录测试脚本（PowerShell 7），自动开启服务端、载入 `测试试卷.md`，生成随机班级、姓名、学号的学生并模拟部分交卷：

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File ".\测试脚本.ps1"
```

方式二：纯 Rust 模拟器。先启动服务端并在界面导入 `测试试卷.md`，然后执行：

```bash
export PATH="$PWD/scripts/winres-bin:/c/msys64/mingw64/bin:$PATH"
cargo run -p mocha-core --bin simulate
# 不想自动弹出额外客户端时加 --no-client：
# cargo run -p mocha-core --bin simulate -- --no-client
```

## 局域网协议与数据格式

| 协议 | 默认端口 | 用途 |
| --- | --- | --- |
| UDP | 41234 | 服务端发现与广播响应 |
| UDP | 41235 | 客户端发现与扫描接收 |
| TCP | 41731（被占用时自动回退后续端口） | 试卷、心跳、登录、身份检查与 SQLite 成绩传输 |

- TCP 端口默认首选 `41731`；若被占用，会从 `41731` 起顺序尝试最多 100 个端口（`41731`–`41830`）。UDP 发现应答、`/api/dashboard` 返回的 `httpPort` 和客户端请求都使用服务端实际监听的端口。
- UDP 消息协议字段为 `protocol: "lan-exam-v1"`，服务端定期扫描广播地址，客户端每 500ms 发送 `hello`、健康检查和心跳；1.8 秒未收到心跳上报视为离线。
- HTTP 接口包括 `/api/health`、`/api/paper`、`/api/dashboard`、`/api/identity-check`、`/api/submission-status`、`/api/login`、`/api/heartbeat`、`/api/logout` 与 `PUT /api/results/:classId`。
- 客户端提交数据库包含 `metadata`、`answers`、`summary` 三张表，`format_version = 2`，写入局域网 IP，文件名格式为 `班级-姓名-学号-candidateId.sqlite3`。服务端写入每题得分、原始总分和整数最终成绩；提交时校验班级目录、`examId` 与 `candidateId`，已提交记录不可覆盖。
- 登录与身份规则：完全相同的班级/姓名/学号在未提交、已不活跃且同局域网 IP 时可续考；正在考试、已提交或 IP 不同均拒绝登录并推送服务端消息卡片；同班同号不同姓名一律拒绝（即使离线或确认重复也不自动合并）；同班同名不同学号走软确认弹窗，确认后允许并存并按学号排序。
- 考试状态保存在系统临时目录的 `.exam-state.json`（Windows 下自动设为隐藏文件），先写临时文件再原子替换并定期强制落盘；通过启动确认框“恢复上次考试”（`restore_paper`）恢复时会保留考试批次并从 `results\` 找回同批次已落盘的提交成绩。重新导入新试卷、重置考试或选择“放弃上次考试”都会清空考生记录并开启新批次。
- 断线与提交状态同步：断线期间学生可继续作答，答案实时保存在本机 `localStorage`，界面弹出深红底白字断线提示 toast；重连后不再弹恢复对话框，直接弹深绿底白字 `服务器已恢复连接` toast 并按作答完成度恢复提交按钮。若服务端已记录提交（如交卷成功但响应丢失后崩溃），客户端心跳收到回执会自动切到提交成功页。客户端 toast 默认 10 秒自动关闭，支持手动关闭，鼠标悬停时暂停关闭倒计时。
- 服务端 toast：所有操作反馈共用底部居中的 `toast(message, tone)`，正向/成功类为深绿底白字（`#177245`），负向/失败/异常类为深红底白字（`#b4232d`），默认 10 秒自动关闭，右上角带手动关闭按钮，鼠标悬停时暂停自动关闭；toast 层级高于弹窗遮罩，弹窗打开时也不会被盖住。
- 关闭确认：服务端已导入试卷时关闭窗口会弹自定义警告框；客户端在答题界面（未提交）关闭窗口也会弹自定义警告框。Alt+F4、`WM_CLOSE` 等系统级关闭同样被拦截走该确认流程，确认退出时客户端会先向服务端登出（`/api/logout`）再退出。
- 用户配置与客户端会话文件默认保存在 `%APPDATA%\LanExamServer` 和 `%APPDATA%\LanExamClient`（`MOCHA_APPDATA_DIR` 环境变量可将配置根目录改到其他位置，便于隔离测试）；窗口位置、尺寸、最大化状态记录于各自配置目录的 `window-state.json`；支持主题切换、列表/网格视图、设置开关、未读消息管理、`F12` 开发者工具开关。
