# BrightnessStep1

轻量级 Windows 屏幕亮度 1% 步进调节工具（仅 ~19 KB，无需安装额外运行库）。

## 功能特点
- **1% 精细步进**：通过 Windows WMI 接口直接控制笔记本内屏亮度，摆脱系统默认 ±10% 的限制。
- **全局快捷键**：默认使用 `Alt + ↑` 增加亮度（+1%）、`Alt + ↓` 降低亮度（-1%），支持长按连续调节。
- **无焦点悬浮提示（OSD）**：调节时在屏幕底部弹出当前亮度百分比与进度条，不抢占全屏游戏或视频焦点。
- **托盘菜单**：支持查看当前亮度、一键开启/关闭开机自动启动、快速编辑配置文件。

## 使用方法
1. 双击运行 [BrightnessStep1.exe](BrightnessStep1.exe)。
2. 使用快捷键 `Alt + ↑` / `Alt + ↓` 调节亮度。
3. 右键点击系统托盘中的太阳图标，可开启 **开机自动启动** 或点击 **编辑快捷键配置**。

## 自定义配置 (`brightness.ini`)
程序首次运行后会在同目录生成 `brightness.ini`，修改后重启程序即可生效：
- `Modifiers`：修饰键，支持 `Alt`、`Ctrl+Alt`、`Ctrl+Shift`、`Win` 等。
- `UpKey` / `DownKey`：触发键，例如 `Up`、`Down`、`F1`、`F2`、`PageUp`、`PageDown`。
- `Step`：每次调节的步进值（默认 `1`，范围 `1 ~ 20`）。
- `ShowOsd`：是否显示屏幕悬浮提示（`true` / `false`）。

## 重新编译
如需修改 [Program.cs](Program.cs) 并重新编译，在 PowerShell 中运行：
```powershell
powershell -ExecutionPolicy Bypass -File .\build.ps1
```
