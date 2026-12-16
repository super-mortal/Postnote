# Postnote

> Windows 11 极致轻量灵动岛工具 —— Markdown 便签 + IMAP 邮件/验证码实时提醒。

- **开源协议**：MIT（详见 [LICENSE](LICENSE)）
- **内存目标**：待机专用工作集（Private Working Set）严格 **< 15 MB**
- **零 WebView / 零异步运行时 / 零遥测**：纯 Rust + Windows 原生能力（GPU `Windows.UI.Composition` 亚克力与弹簧动画 + WARP D3D11 / Direct2D / DirectWrite + SChannel + WinHTTP + Windows 凭据管理器）

---

## 核心功能（v1）

1. **灵动岛交互外壳**
   - 仅在主显示器显示，支持完全自由拖放并按屏幕比例自动记忆位置，靠近边缘时自动反转展开方向。
   - 待机为极简黑色药丸，悬停预览，点击展开；支持多活动分裂小气泡与系统托盘常驻控制。
2. **Markdown 便签**
   - 所有便签以单文件保存在 `文档\Postnote\notes.md`（可在设置中修改至 OneDrive 等同步目录），删除自动归档到 `已删除.md`。
   - 后台独立 I/O 线程原子写入、每日自动备份（保留最近 7 份）、同步冲突副本只读提醒。
   - 阅读态支持直接点击勾选 `- [ ]` 任务框并实时落盘；编辑态支持自绘 DirectWrite + IMM32 中文输入法跟随；支持自定义全局快捷键（默认不绑定）。
3. **IMAP 邮件与智能验证码提取**
   - 支持多邮箱账号并发 IMAP IDLE 长连接（系统 SChannel TLS，163/126 自动发送 RFC 2971 `IMAP ID`，18 分钟自动刷新 IDLE 防断连）。
   - 邮箱授权码加密存储在 Windows 凭据管理器（`CRED_TYPE_GENERIC`），绝不以明文写入配置文件。
   - 本地轻量正则提取 4–8 位验证码并在岛上突出显示、支持一键复制；支持岛内纯文本全文阅读、标为已读（同步服务器）、忽略与跳转网页/默认邮件客户端。
4. **设置、主题、静默更新与安全 Crash Dump**
   - 内置深色 / 浅色两套亚克力主题，支持导入外部纯数据 `theme.toml`。
   - 支持开机自动启动（`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`）、全局快捷键配置、便签目录选择、每日通过系统 WinHTTP（TLS 1.2/1.3）静默检查 GitHub Releases 更新。
   - 平时不写磁盘日志、绝不收集或上传任何遥测数据；仅在发生未处理异常或致命崩溃时，通过独立 out-of-process 辅助进程安全写入本地 `.dmp` 转储至 `%APPDATA%\Postnote\crashes\`。

---

## 快速使用（便携版）

1. 解压 `postnote-v*-windows-x64.zip` 到任意目录，直接双击运行 `postnote.exe`（Windows 11 x64，无需安装，未签名便携版）。
2. 默认数据与配置路径：
   - **便签目录**：`%USERPROFILE%\Documents\Postnote\`（`notes.md`、`已删除.md`、`backups\`）
   - **配置文件**：`%APPDATA%\Postnote\settings.toml`
   - **崩溃转储**：`%APPDATA%\Postnote\crashes\`（仅崩溃时生成，最多保留最近 5 份）
3. 右键系统托盘图标可快速打开设置、检查更新、重置位置、切换主题或退出。

---

## 本地构建与验证

需要 Windows 11 与 Rust 稳定版工具链（edition 2024）：

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

发布二进制位于 `target\release\postnote.exe`。
