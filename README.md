# HallelujahIME-Win (Windows 11)

> 面向 **Windows 11** 的现代化原生英文智能联想输入法。以开源 [Hallelujah IM](https://github.com/dongyuwei/hallelujahIM)（哈利路亚英文输入法）的离线智能联想引擎与数据资产为蓝本重构，专为英文高频输入与**学术英文论文写作**优化。

> **v0.3.0 本地测试版** · Windows 11 · 右键绿色 H 托盘图标，点击 **Preferences…**，选择 **Skin** 后点击 **Save**。

## 候选窗口和输入偏好

| Skin | 选词与翻页 | 音标与释义 |
| --- | --- | --- |
| Green - Vertical（默认） | ↑ ↓ 逐词，← → 或 PgUp / PgDn 翻页，1–8 选当前页 | 每词一行，过长时显示省略号 |
| Green - Horizontal | ↓ 展开，↑ ↓ 换行，← → 同行移动，数字键选当前行。Grid columns 可设为 5–9，默认 7 | 底部显示高亮词或鼠标悬停词的详情 |

**Preferences** 中的皮肤预览使用英文示例。实际候选仍显示离线词典中的音标和中文释义。旧版 `layout` 配置可继续读取，保存时转换为 `skin` 标识。

- **Enable pinyin lookup** 控制离线拼音反查。**Raw pinyin position** 设定原始拼音在拼音候选中的顺序，默认第 1 位。仅在没有英文前缀匹配且无优先缩写时重排。
- **Substitutions** 管理本地缩写。输入纯英文字母的 Shortcut 及对应的 Expansion，点击 **Add**。选中一行点击 **Remove** 可移除。**Save** 提交，**Cancel** 放弃。数据保存在 `dist/data/substitutions.sqlite3`，不会进入发布包。

输入 prob 时，候选会显示为 prob**lem**、prob**ably**。可分别关闭补全加粗、音标与释义、选词后自动空格。Enter 始终不附加空格。按 Ctrl 加反引号也可开关释义。偏好随程序保存在 `dist/data/settings.ini`。

运行 `./build.ps1 -Task All -Configuration Release` 会在测试通过后生成带版本号的 ZIP。解压后保留 `scripts` 和 `dist` 的相对位置。首次注册请参考下方注册说明。升级原目录前退出旧后端，并重新打开使用输入法的宿主程序。可用 `dist/HallelujahIME.exe --version` 核对版本。

---

## 核心特性（规划）

- **类中文输入法体验**：输入英文前缀即时出候选词，支持数字键 / 空格 / 回车选词上屏、单行 / 展开多行网格（5~9 列、最多 5 行）及底部 `[IPA]` 音标 + 中文释义独立行。
- **纯离线英文智能引擎**：140k 词条常驻内存前缀索引（热路径 `< 0.05 ms`）、离线 SymSpell + Damerau-Levenshtein 拼写纠错、原生 Rust 版 `phonex` 模糊音纠错、`cedict_pinyin` 拼音反查英文、Text-Expander 缩写扩展及后续学术词库扩展。
- **Windows 11 原生 UI**：基于 Rust + `windows` crate + Direct2D 1.1 / DirectWrite (`PerMonitorV2`) + Win11 DWM 圆角，竖排列表和横排网格使用统一的 `Verdant` 浅绿选中样式。
- **薄壳稳定架构（Route A）**：C++20 极薄 TSF COM DLL（`HallelujahTsf64.dll` / `HallelujahTsf32.dll`，`/MT` 静态 CRT）与单一 Rust 后端进程 `HallelujahIME.exe` 通过二进制长度前缀 Named Pipe 通信（兼容 UWP / AppContainer 沙箱，超时 15~20ms 自动 Fail-Open 透传，绝不拖垮宿主）。
- **便携单目录生命周期**：解压即用，支持 `--register` / `--unregister`（自动设置 `ALL APPLICATION PACKAGES (RX)` ACL），不强制开机自启，托盘手动启停。

---

## 目录结构

```text
HallelujahIME-Win/
├── Cargo.toml          # Rust workspace（protocol / engine / ui / server）
├── build.ps1           # 统一构建、测试与资产准备脚本
├── LICENSE             # GPLv3 开源协议
├── README.md           # 项目说明文档
├── .gitignore          # Git 忽略规则
├── docs/               # 架构设计、宿主兼容矩阵与开发调试文档
├── scripts/            # 词库准备与开发期 TSF 注册/反注册辅助脚本
├── assets/             # 离线词典资源（由 prepare_assets.ps1 导入）、图标与主题配置
├── tests/              # 集成测试、性能基准与兼容规则测试
└── src/                # 全部源代码
    ├── protocol/       # 共享状态模型、引擎接口与 Named Pipe 二进制协议（Rust + cpp/ 头文件）
    ├── engine/         # 纯离线英文智能联想、纠错、拼音反查与词典引擎（无 UI / TSF 依赖）
    ├── ui/             # Direct2D / DirectWrite 候选窗与托盘/设置界面
    ├── server/         # 单一 Rust 后端可执行文件 HallelujahIME.exe
    └── tsf/            # C++20 Windows TSF COM 薄壳（x64 + x86 DLL）
```

---

## 构建说明

### 前置依赖

- Windows 11
- Visual Studio（含 MSVC 生成工具与 Windows 11 SDK，支持 x64 与 x86）
- CMake
- Rust 工具链（`x86_64-pc-windows-msvc`）

### 常用命令

```powershell
# 准备本地词典资源（从本地上游参考目录拷贝并校验）
.\build.ps1 -Task PrepareAssets

# 构建全部组件（Rust HallelujahIME.exe + C++20 HallelujahTsf64.dll / HallelujahTsf32.dll）
.\build.ps1 -Task All

# 仅构建 Rust 工作区
.\build.ps1 -Task Rust

# 仅构建 TSF C++20 DLL（x64 & x86）
.\build.ps1 -Task Tsf

# 运行单元测试
.\build.ps1 -Task Test

# 清理 build/ 和 target/ 中间产物，保留 dist/ 便携运行目录
.\build.ps1 -Task Clean
```

全量构建将后端、两种架构的 DLL 及经哈希校验的离线词典放入 `dist/`，并执行 Rust 工作区测试和两种架构的 TSF 模拟宿主回归。已有的 `dist/data/` 保留。若旧 DLL 正被宿主加载，构建脚本会尝试将它改名为 `.old.<随机值>` 后再复制。请重启后端和相关宿主，确保测试使用同一版组件。

[输入稳定性问题与复测步骤](docs/BUG_TRACKER.md) 记录了自动化覆盖范围和真机验收要求。

> **注册与卸载**　构建不会注册输入法。首次使用时可在管理员 PowerShell 中运行 `./scripts/register_dev.ps1` 注册双架构 TSF 并为应用容器授予运行目录读取与执行权限。退出后端后运行 `./scripts/unregister_dev.ps1` 反注册。

---

## 开源协议与致谢

本项目采用 **GNU General Public License v3.0 (GPLv3)** 协议开源，详见 [LICENSE](./LICENSE)。

上游项目与数据资产致谢：
- **hallelujahIM**（GPLv3）：核心交互理念、SQLite 词典构建结构与网格候选窗设计参考。
- **CC-CEDICT**（CC BY-SA）：中文释义与拼音反查数据源（`cedict_pinyin`）。
- **talisman/phonex**（MIT）：模糊音编码算法（原生移植至 Rust）。
- **PIME**（LGPL v2.0/2.1）：Windows Named Pipe `SDDL_ALL_APP_PACKAGES` + `SDDL_ML_LOW` 沙箱通信与 TSF 注册参考。
