[English](README.md) | 简体中文
<!-- translated-from: README.md sha256=5e3e2b23402e53ff1505ac7704b38b99425c2ceb7f6042d5e6c9480de155c916 -->

<div align="center">

<img src="docs/images/logo.svg" width="112" height="112" alt="Eitri 的 logo：一个窗口，编辑区里是用蓝色行号栏和三行绿色代码拼成的 E，旁边是一栏空白，底部是状态栏">

<h1>Eitri</h1>

<p><b>不用离开 Neovim，我们把 agent 和 Markdown 带到你面前。</b></p>
<p>还是你熟悉的按键，像 tmux 一样平铺，跑在原生界面里。</p>

<p>
<a href="https://eitri.cc/zh/">官网</a> ·
<a href="https://eitri.cc/docs/zh/">文档</a> ·
<a href="INSTALL.zh-CN.md">安装</a> ·
<a href="https://github.com/HunterGrey-cyber/eitri/discussions">Discussions</a>
</p>

[![Release](https://img.shields.io/github/v/release/HunterGrey-cyber/eitri?label=release)](https://github.com/HunterGrey-cyber/eitri/releases/latest)
[![AUR](https://img.shields.io/aur/version/eitri-bin?label=AUR&logo=archlinux&logoColor=white)](https://aur.archlinux.org/packages/eitri-bin)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

</div>

<p align="center">
<a href="https://eitri.cc/zh/#workspace"><img src="docs/images/workspace-loop-zh.webp" width="880" alt="Eitri 左边是 Neovim，右边是 Claude Code 对话：就选中的代码提问，在卡片上批准改动，回合结束后审阅改动并改回一处，再把批注发回去；字幕标出每一步"></a>
<br><sub>左边是你的 Neovim，右边是 Claude Code 对话：就选中的代码提问，批准改动，审阅这个回合，改回一个 hunk。</sub>
</p>

```sh
curl --proto '=https' --proto-redir '=https' --tlsv1.2 -sSfL https://github.com/HunterGrey-cyber/eitri/releases/latest/download/install.sh | sh
eitri ~/path/to/project
```

Eitri 是一个给你自己的 Neovim 用的 Linux 原生图形界面，带编程 agent、渲染好的 Markdown 和 tmux 式平铺。
它需要 x86_64 上的 Wayland、Neovim 0.11 或更新，以及你装好的 Claude Code、Codex 或 ACP agent。
Arch 上装 AUR 的 [`eitri-bin`](https://aur.archlinux.org/packages/eitri-bin)。安装包和从源码构建：[INSTALL.zh-CN.md](INSTALL.zh-CN.md)。

## 为什么试试

- Eitri 跑的是你自己的 Neovim，读你的 `init.lua`、插件、LSP 和按键映射，用 Neovide 渲染器的一个 fork 来画。
- agent 的回复排成文档来读，每次编辑是一行，带着它的 diff。
- Markdown 预览就在你编辑的文件旁边，跟着 Neovim 滚动。
- 对话、终端和页面用 tmux 的按键平铺在编辑器周围；在 Hyprland、sway 和 niri 上，它们是你合成器里的窗口。
- Claude Code、Codex 和 ACP agent 各开标签页，`Ctrl+b u` 跳到等你最久的那个。
- 回合结束后，`c` 列出变了的每个文件，`x` 改回一个 hunk，有没有 git 都行。
- `:EitriPanel` 把 agent 面板开在你在终端里已经跑着的 Neovim 旁边。

第一次用？[入门](https://eitri.cc/docs/zh/getting-started/)从第一次启动讲到做完一个回合，`:EitriTutor` 带你练按键。

## 限制

Eitri 0.4.0 是早期版本，还不稳定：0.x 期间 `init.lua` 的 API 和默认按键都可能改。
目前只支持 x86_64 Linux（macOS 版在做），内存占用比原生 Neovide 多。
安装脚本会在你机器上构建 agent sidecar（几分钟，大约 1.4 GiB 空闲磁盘）。
Eitri 自己不往任何地方发东西（[什么会离开你的机器](docs/known-issues.zh-CN.md#什么会离开你的机器)）。其余见[已知问题](docs/known-issues.zh-CN.md)。

## 接下来：0.5

0.5 每天都在做。它打算成为第一个谁都能用的版本，文档也在由人逐篇过一遍。
第一个候选版计划在 1 月初发，0.5.0 在它之后，测试够了再发。现在在测什么：[0.4.2 的发布页](https://github.com/HunterGrey-cyber/eitri/releases/tag/v0.4.2)（英文）。

## 更多

- [文档](https://eitri.cc/docs/zh/)：指南、按键、配置、更新记录
- [和别的做法比](https://eitri.cc/zh/#differs)：claudecode.nvim、CodeCompanion、avante.nvim、Zed
- [Discussions](https://github.com/HunterGrey-cyber/eitri/discussions)、[Telegram 群](https://t.me/eitri_cc)（中文为主）、[Matrix](https://matrix.to/#/#eitri:matrix.org)、[Issues](https://github.com/HunterGrey-cyber/eitri/issues)、[CONTRIBUTING.md](CONTRIBUTING.md)（英文）

## Eitri 是怎么做出来的

大部分代码是编程 agent 写的：Claude Code、Codex 和 Gemini。做什么、选哪个设计、用什么键，由我来定。我自己每天用 Eitri，所以哪里惹我烦，哪里先修。

让这么多 agent 干出好活，本身就成了另一个项目。我搭了它们干活的这套系统：派任务，把测试分到好几台机器上，在真窗口里试，再把要拍板的事交给我。它建在 [Verdandi](https://github.com/HunterGrey-cyber/verdandi) 上，Eitri 的 Claude 标签页也靠它运行；现在它管的是终端里的 agent。0.5 之后，我想把它做成 Eitri 的插件。

一个人审不完这么多代码，所以先让 agent 互相审，而且审得严。谁写的，谁不能批。凡是碰到权限、信任和你的文件的，都要由另外两家厂商的模型读过；每条意见要么改掉，要么写明为什么不改。

## 许可证

MIT（[LICENSE](LICENSE)），`terminal/input/` 除外（Apache-2.0，派生自 Alacritty）。`shell` 静态链接了
[nvim-rs](https://crates.io/crates/nvim-rs) 0.9.2（LGPL-3.0）：每个发布都附带对应源码（`eitri-<version>-source.tar.gz`），
安装后的 `SOURCE` 文件写了怎样重新链接。agent sidecar 用到 Anthropic 的 Claude Agent SDK，它不是开源软件，Eitri 从不分发它：
`eitri setup` 下载它，在你的机器上构建 sidecar。其余声明见 `THIRD-PARTY-LICENSES`。Logo 的颜色取自 Jason Long 设计的
[Neovim logo](https://neovim.io)（CC BY 3.0）。
