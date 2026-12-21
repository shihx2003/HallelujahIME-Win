# HallelujahIME-Win

![Platform: Windows 11](https://img.shields.io/badge/platform-Windows%2011-0078D4)
![Stack: Rust + C++20](https://img.shields.io/badge/stack-Rust%20%2B%20C%2B%2B20-009260)
![License: GPLv3](https://img.shields.io/badge/license-GPLv3-blue)
![Version: v0.3.0](https://img.shields.io/badge/version-v0.3.0-00A26B)

> 面向 **Windows 11** 的绿色便携、极速离线原生英文智能联想输入法。以开源 [Hallelujah IM](https://github.com/dongyuwei/hallelujahIM) 的离线引擎与词典资产为蓝本彻底重构外壳与 UI，专为英文高频输入与**学术英文论文写作**优化。

---

## 核心特性

- **微秒级纯离线联想引擎**：内置约 14 万英文高频词紧凑内存前缀索引（热路径 `< 0.05 ms`），结合离线 SymSpell 字形纠错、原生 Rust `phonex` 模糊音纠错、`cedict_pinyin` 拼音反查英文、即时 `[IPA]` 音标与中文释义，以及本地 SQLite 自定义缩写扩展（Text-Expander）。
- **Win11 原生 Direct2D / DirectWrite 候选窗（Verdant 主题）**：无焦点顶层浮窗、原生 DWM 圆角与 `PerMonitorV2` 高 DPI 锐利渲染，支持 **竖排 8 行列表** 与 **横排 5–9 列展开网格** 自由切换、补全后缀加粗高亮及鼠标悬停/点击上屏。
- **全新 Fluent 侧边导航 Preferences 设置界面**：纯原生 Win32 + Direct2D 构建（零 WebView2 运行时开销），清晰分区 **Appearance**、**Typing**、**Substitutions**，内置与真实候选窗 1:1 一致的实时预览与行内缩写编辑。
- **薄壳高稳定架构**：C++20 极薄 TSF COM DLL（x64 & x86，MSVC `/MT` 静态链接零运行库依赖）通过二进制 Named Pipe（兼容 UWP / AppContainer 沙箱）连接单一 Rust 后端 `HallelujahIME.exe`；超时或后端未启动时自动 Fail-Open 透传按键，绝不卡死宿主软件。
- **绿色便携、零后台常驻**：解压即用，所有个人配置与缩写库保存在同级 `data/` 目录；不强制开机自启，右键托盘退出即彻底释放内存。

---

## 快速上手（绿色便携版）

从 [Releases](../../releases) 下载 `HallelujahIME-Win-v0.3.0.zip` 并解压到任意固定目录（如 `D:\Tools\HallelujahIME-Win-v0.3.0\`），解压后即可直接使用：

```text
HallelujahIME-Win-v0.3.0/
├── data/                # 离线词典与拼音索引（运行后个人设置与缩写库也存于此）
├── scripts/             # 一键可逆注册 / 反注册脚本
├── HallelujahIME.exe    # Rust 后端主程序（引擎 + Direct2D 候选窗 + 托盘）
├── HallelujahTsf64.dll  # 64 位 TSF COM 薄壳（静态链接）
├── HallelujahTsf32.dll  # 32 位 TSF COM 薄壳（静态链接）
├── LICENSE
├── README.md
└── VERSION.txt
```

1. **首次注册输入法**：以**管理员身份**打开 PowerShell，在解压目录运行：
   ```powershell
   .\scripts\register_dev.ps1
   ```
   （自动为目录授予 UWP 沙箱只读执行权限并注册 x64/x86 TSF DLL。）
2. **启动后端**：双击运行根目录下的 `HallelujahIME.exe`，右下角托盘出现绿色 `H` 图标。
3. **开始输入**：按 `Win + Space` 切换到 **Hallelujah English IME** 即可输入；右键托盘图标点击 **Preferences…** 可实时调整布局、输入习惯与缩写规则。
4. **退出与卸载**：
   - 日常暂停：右键托盘 **Exit** 即可彻底退出（0 后台内存）。
   - 彻底卸载：退出后端后，用管理员 PowerShell 运行 `.\scripts\unregister_dev.ps1` 即可完全反注册并清理。

---

## 候选窗布局与常用快捷键

| 布局 | 选词与翻页 | 音标与释义 |
| :--- | :--- | :--- |
| **Vertical（默认）** | `↑` / `↓` 逐词移动，`←` / `→` 或 `PgUp` / `PgDn` 翻页，`1–8` 选当前页 | 每词一行展示 `[IPA]` 与中文释义 |
| **Horizontal** | `↓` 展开最多 5 行网格，`←` / `→` 同行移动，`1–9` 选当前行（支持 5–9 列，默认 7 列） | 底部独立行显示当前高亮或悬停词详情 |

- **`Space` / `1–9` / 鼠标点击**：上屏候选词（可在 Typing 中开关选词后自动附加空格）。
- **`Enter`**：直接上屏当前候选词，始终不附加空格。
- **`Esc`**：取消当前预编辑组合。
- **`Ctrl + \``**：随时快速切换显示/隐藏 `[IPA]` 音标与中文释义。
- **拼音反查与缩写**：在 Typing 中可配置 `Raw pinyin position`（1–9，控制纯拼音候选下原始输入的排位）；在 Substitutions 中可新增、搜索、行内编辑与删除自定义英文缩写（保存于 `data/substitutions.sqlite3`）。

---

## 仓库架构与从源码构建

```text
HallelujahIME-Win/
├── Cargo.toml          # Rust workspace（protocol / engine / ui / server）
├── build.ps1           # 统一构建、测试与发布打包脚本
├── scripts/            # 词库准备与 TSF 注册/反注册脚本
├── assets/             # 图标、拼音别名表与离线词典占位目录
└── src/
    ├── protocol/       # 共享状态模型与 Named Pipe 二进制协议（Rust + C++20）
    ├── engine/         # 纯离线英文联想、纠错、拼音反查与状态机（零 UI/TSF 依赖）
    ├── ui/             # Direct2D 1.1 / DirectWrite 候选窗、托盘与 Fluent 设置界面
    ├── server/         # 单一后端进程 HallelujahIME.exe 与配置持久化
    └── tsf/            # C++20 Windows TSF COM 薄壳（x64 + x86 DLL）
```

### 环境要求
- Windows 11
- Visual Studio（MSVC x64 & x86 工具链 + Windows 11 SDK）
- CMake
- Rust（`x86_64-pc-windows-msvc`）

### 构建与测试命令

```powershell
# 准备本地离线词典资产
.\build.ps1 -Task PrepareAssets

# 全量构建 Release、运行全部自动化测试（含跨进程点击与 x64/x86 TSF 回归）并生成发布 ZIP
.\build.ps1 -Task All -Configuration Release

# 单独构建或测试
.\build.ps1 -Task Rust
.\build.ps1 -Task Tsf
.\build.ps1 -Task Test
.\build.ps1 -Task Clean
```

> 构建脚本不会修改系统注册表。若旧 DLL 正被运行中的宿主加载，脚本会自动将其重命名为 `.old.<随机值>` 后写入新版，重启相关宿主即可生效。

---

## 开源协议与致谢

本项目采用 **GNU General Public License v3.0 (GPLv3)** 开源，详见 [LICENSE](./LICENSE)。

感谢以下开源项目与数据资产：
- **[hallelujahIM](https://github.com/dongyuwei/hallelujahIM)**（GPLv3）：核心交互理念、SQLite 词典结构与网格候选窗设计参考。
- **[CC-CEDICT](https://cc-cedict.org/wiki/)**（CC BY-SA）：中文释义与拼音反查数据源（`cedict_pinyin`）。
- **[talisman/phonex](https://github.com/Yomguithereal/talisman)**（MIT）：模糊音编码算法（原生移植至 Rust）。
- **[PIME](https://github.com/EasyIME/PIME)**（LGPL v2.0/2.1）：Windows Named Pipe `SDDL_ALL_APP_PACKAGES` + `SDDL_ML_LOW` 沙箱权限与 TSF 注册参考。
