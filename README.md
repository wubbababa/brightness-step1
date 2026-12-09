# brightness-step1（亮度步长 1）

Windows 10/11 小工具，用 Rust 写成：把笔记本每次调整亮度的变化从 **±10 强制改成 ±1**，带图形界面，支持开机自启。

## 界面

双击 `brightness-step1.exe` 即打开主界面：

- 显示当前亮度，可拖动滑杆直接设置亮度
- 「启用步长修正」开关、系统步长（默认 10）和目标步长（默认 1）可改，点「应用设置」生效
- 「开机自启」勾选框，勾上即写注册表自启（当前用户，免管理员），自启时只进托盘、不弹窗口
- 关闭窗口 = 最小化到托盘继续后台运行；托盘图标双击打开界面，右键可退出
- 界面会显示最近一次修正记录（如「系统 50 → 55，已修正为 51」），设备连不上时也会在界面里显示原因，不会静默退出

## 原理

系统自己跳的那一下没法在按键层面拦（亮度键走 ACPI/驱动，不经过普通键盘消息），所以用修正法：

后台线程每 60ms 读一次当前亮度，等变化稳定（停止变化 150ms）后用总变化量判定：正好是系统步长（默认 10）的整数倍，就判定是亮度键/系统步进，改写成 `原值 ± 1`（连按两下合并读到 ±20 时折算成 ±2）。等稳定再判定是为了兼容亮度渐变（驱动在几百毫秒内一格格爬到目标值）的机器。写入后会读回验证，未生效会自动换备用通道再写。

在「设置」里拖滑杆、自适应亮度等造成的变化不是该步长的整数倍，**不会被干预**。修正发生在约 60–120ms 内，画面会先闪一下 +10 再落到 +1，是这类方案的固有现象，实际使用基本无感。

亮度读写优先走 **WMI**（`WmiMonitorBrightness` / `WmiSetBrightness`，笔记本内置屏的标准通道），WMI 无设备时退回 **dxva2/DDC-CI**（主要覆盖外接显示器）。

诊断日志：exe 同目录的 `brightness-step1.log` 记录每次变化、修正和验证结果，修正不生效时看这个文件（或把它发给开发者）即可定位。

## 命令行（可选）

```
brightness-step1.exe --get              查看当前亮度（自检）
brightness-step1.exe --set 50           设置亮度为 50（自检）
brightness-step1.exe --background       后台启动（只在托盘）
brightness-step1.exe --autostart-on     开启自启
brightness-step1.exe --autostart-off    关闭自启
brightness-step1.exe --autostart-status 查看自启状态
```

参数：`--step 1`（目标步长）、`--system-step 10`（系统原始步长，按机器实测修改）、`--poll-ms 60`（轮询间隔）。

## 编译

Windows 本机：

```
cargo build --release
```

产物在 `target\release\brightness-step1.exe`。

Linux 交叉编译（需 `rustup target add x86_64-pc-windows-gnu` 和 mingw-w64，仓库已带 `.cargo/config.toml`）：

```
cargo build --release --target x86_64-pc-windows-gnu
```

## 限制

- 台式机外接显示器若既不提供 WMI 亮度、也不支持 DDC/CI，界面会提示找不到设备，这类屏幕不在支持范围内。
- 已做单实例保护，重复双击不会开两个进程。
