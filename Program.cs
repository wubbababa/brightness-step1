using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Management;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

namespace BrightnessStep1
{
    internal static class Program
    {
        private const string AppName = "BrightnessStep1";

        [STAThread]
        private static void Main()
        {
            // 使用互斥锁确保程序单实例运行
            bool createdNew;
            using (var mutex = new Mutex(true, "Global\\BrightnessStep1_SingleInstance_Mutex", out createdNew))
            {
                if (!createdNew)
                {
                    MessageBox.Show("BrightnessStep1 已在后台运行，请查看系统托盘图标。", AppName,
                        MessageBoxButtons.OK, MessageBoxIcon.Information);
                    return;
                }

                Application.EnableVisualStyles();
                Application.SetCompatibleTextRenderingDefault(false);
                Application.Run(new TrayAppContext());
            }
        }
    }

    /// <summary>
    /// 热键与外观配置
    /// </summary>
    internal sealed class AppConfig
    {
        public uint Modifiers { get; set; }
        public string ModifiersText { get; set; }
        public Keys UpKey { get; set; }
        public Keys DownKey { get; set; }
        public int Step { get; set; }
        public bool ShowOsd { get; set; }

        public AppConfig()
        {
            Modifiers = NativeMethods.MOD_ALT;
            ModifiersText = "Alt";
            UpKey = Keys.Up;
            DownKey = Keys.Down;
            Step = 1;
            ShowOsd = true;
        }

        private static string ConfigPath
        {
            get { return Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "brightness.ini"); }
        }

        public static AppConfig LoadOrCreate()
        {
            var cfg = new AppConfig();
            if (!File.Exists(ConfigPath))
            {
                cfg.Save();
                return cfg;
            }

            foreach (var rawLine in File.ReadAllLines(ConfigPath, Encoding.UTF8))
            {
                var line = rawLine.Trim();
                if (string.IsNullOrEmpty(line) || line.StartsWith("#") || line.StartsWith(";"))
                    continue;

                var idx = line.IndexOf('=');
                if (idx <= 0)
                    continue;

                var key = line.Substring(0, idx).Trim();
                var val = line.Substring(idx + 1).Trim();

                if (key.Equals("Modifiers", StringComparison.OrdinalIgnoreCase))
                {
                    uint mod;
                    if (TryParseModifiers(val, out mod))
                    {
                        cfg.Modifiers = mod;
                        cfg.ModifiersText = val;
                    }
                }
                else if (key.Equals("UpKey", StringComparison.OrdinalIgnoreCase))
                {
                    Keys k;
                    if (Enum.TryParse(val, true, out k))
                        cfg.UpKey = k;
                }
                else if (key.Equals("DownKey", StringComparison.OrdinalIgnoreCase))
                {
                    Keys k;
                    if (Enum.TryParse(val, true, out k))
                        cfg.DownKey = k;
                }
                else if (key.Equals("Step", StringComparison.OrdinalIgnoreCase))
                {
                    int step;
                    if (int.TryParse(val, out step) && step >= 1 && step <= 20)
                        cfg.Step = step;
                }
                else if (key.Equals("ShowOsd", StringComparison.OrdinalIgnoreCase))
                {
                    bool show;
                    if (bool.TryParse(val, out show))
                        cfg.ShowOsd = show;
                }
            }

            return cfg;
        }

        public void Save()
        {
            var sb = new StringBuilder();
            sb.AppendLine("# BrightnessStep1 配置文件（修改后请重启程序生效）");
            sb.AppendLine("# 修饰键支持组合，例如: Alt、Ctrl+Alt、Ctrl+Shift、Win");
            sb.AppendLine("Modifiers=" + ModifiersText);
            sb.AppendLine("# 按键名称（.NET Keys 枚举，例如 Up、Down、F1、F2、PageUp、PageDown）");
            sb.AppendLine("UpKey=" + UpKey);
            sb.AppendLine("DownKey=" + DownKey);
            sb.AppendLine("# 每次调节步进（1 ~ 20）");
            sb.AppendLine("Step=" + Step);
            sb.AppendLine("# 是否显示屏幕亮度悬浮提示（true / false）");
            sb.AppendLine("ShowOsd=" + ShowOsd.ToString().ToLowerInvariant());

            File.WriteAllText(ConfigPath, sb.ToString(), new UTF8Encoding(false));
        }

        private static bool TryParseModifiers(string text, out uint modifiers)
        {
            modifiers = 0;
            var parts = text.Split(new[] { '+', '|', ',' }, StringSplitOptions.RemoveEmptyEntries);
            foreach (var p in parts)
            {
                var token = p.Trim().ToLowerInvariant();
                if (token == "alt") modifiers |= NativeMethods.MOD_ALT;
                else if (token == "ctrl" || token == "control") modifiers |= NativeMethods.MOD_CONTROL;
                else if (token == "shift") modifiers |= NativeMethods.MOD_SHIFT;
                else if (token == "win" || token == "windows") modifiers |= NativeMethods.MOD_WIN;
            }
            return modifiers != 0;
        }
    }

    /// <summary>
    /// 通过 Windows WMI 接口精确读取和设置内屏亮度
    /// </summary>
    internal sealed class BrightnessController
    {
        private readonly object _sync = new object();
        private byte[] _supportedLevels = new byte[0];
        private int _cachedBrightness = -1;
        private DateTime _lastAdjustUtc = DateTime.MinValue;

        public BrightnessController()
        {
            RefreshSupportedLevels();
        }

        private void RefreshSupportedLevels()
        {
            try
            {
                using (var searcher = new ManagementObjectSearcher("root\\WMI", "SELECT CurrentBrightness, Level FROM WmiMonitorBrightness"))
                using (var results = searcher.Get())
                {
                    foreach (ManagementObject obj in results)
                    {
                        var levels = obj["Level"] as byte[];
                        if (levels != null && levels.Length > 0)
                        {
                            _supportedLevels = levels;
                            Array.Sort(_supportedLevels);
                        }
                        _cachedBrightness = Convert.ToInt32(obj["CurrentBrightness"]);
                        break;
                    }
                }
            }
            catch
            {
                // 忽略初始化异常，后续调用时再尝试
            }
        }

        public int GetCurrentBrightness()
        {
            lock (_sync)
            {
                try
                {
                    using (var searcher = new ManagementObjectSearcher("root\\WMI", "SELECT CurrentBrightness FROM WmiMonitorBrightness"))
                    using (var results = searcher.Get())
                    {
                        foreach (ManagementObject obj in results)
                        {
                            _cachedBrightness = Convert.ToInt32(obj["CurrentBrightness"]);
                            return _cachedBrightness;
                        }
                    }
                }
                catch
                {
                    // 读取失败则返回缓存值
                }
                return _cachedBrightness;
            }
        }

        public int Adjust(int delta)
        {
            lock (_sync)
            {
                // 若距离上次调节超过 500ms，重新从系统读取真实亮度（兼容用户手动拖动滑块）
                if (_cachedBrightness < 0 || (DateTime.UtcNow - _lastAdjustUtc).TotalMilliseconds > 500)
                {
                    GetCurrentBrightness();
                }

                if (_cachedBrightness < 0)
                    return -1;

                int target = _cachedBrightness + delta;
                if (target < 0) target = 0;
                if (target > 100) target = 100;

                // 如果硬件级别列表不为空，匹配最接近的支持值
                if (_supportedLevels.Length > 0)
                {
                    target = FindNearestSupportedLevel(target, delta);
                }

                if (SetBrightness((byte)target))
                {
                    _cachedBrightness = target;
                    _lastAdjustUtc = DateTime.UtcNow;
                }

                return _cachedBrightness;
            }
        }

        private int FindNearestSupportedLevel(int desired, int delta)
        {
            // 若刚好在支持列表中直接返回
            if (Array.IndexOf(_supportedLevels, (byte)desired) >= 0)
                return desired;

            // 若步进被硬件跳级，按调节方向找下一个可用值
            if (delta > 0)
            {
                foreach (var lvl in _supportedLevels)
                {
                    if (lvl >= desired) return lvl;
                }
                return _supportedLevels[_supportedLevels.Length - 1];
            }
            else if (delta < 0)
            {
                for (int i = _supportedLevels.Length - 1; i >= 0; i--)
                {
                    if (_supportedLevels[i] <= desired) return _supportedLevels[i];
                }
                return _supportedLevels[0];
            }

            return desired;
        }

        private static bool SetBrightness(byte level)
        {
            try
            {
                using (var searcher = new ManagementObjectSearcher("root\\WMI", "SELECT * FROM WmiMonitorBrightnessMethods"))
                using (var results = searcher.Get())
                {
                    bool anySet = false;
                    foreach (ManagementObject obj in results)
                    {
                        obj.InvokeMethod("WmiSetBrightness", new object[] { (uint)1, level });
                        anySet = true;
                    }
                    return anySet;
                }
            }
            catch
            {
                return false;
            }
        }
    }

    /// <summary>
    /// 隐藏消息窗口，用于接收全局热键 WM_HOTKEY 消息
    /// </summary>
    internal sealed class HotkeyWindow : NativeWindow, IDisposable
    {
        public event Action<int> HotkeyPressed;

        public HotkeyWindow()
        {
            CreateHandle(new CreateParams());
        }

        public bool Register(int id, uint modifiers, Keys key)
        {
            return NativeMethods.RegisterHotKey(Handle, id, modifiers, (uint)key);
        }

        public void Unregister(int id)
        {
            NativeMethods.UnregisterHotKey(Handle, id);
        }

        protected override void WndProc(ref Message m)
        {
            if (m.Msg == NativeMethods.WM_HOTKEY)
            {
                var handler = HotkeyPressed;
                if (handler != null)
                    handler(m.WParam.ToInt32());
            }
            base.WndProc(ref m);
        }

        public void Dispose()
        {
            DestroyHandle();
        }
    }

    /// <summary>
    /// 无焦点、鼠标穿透的轻量级屏幕亮度提示条
    /// </summary>
    internal sealed class OsdForm : Form
    {
        private int _brightness;
        private readonly System.Windows.Forms.Timer _hideTimer;

        public OsdForm()
        {
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.Manual;
            ShowInTaskbar = false;
            TopMost = true;
            BackColor = Color.FromArgb(30, 30, 34);
            ForeColor = Color.White;
            Opacity = 0.92;
            Size = new Size(220, 54);
            DoubleBuffered = true;

            _hideTimer = new System.Windows.Forms.Timer { Interval = 1200 };
            _hideTimer.Tick += delegate
            {
                _hideTimer.Stop();
                Hide();
            };
        }

        protected override bool ShowWithoutActivation
        {
            get { return true; }
        }

        protected override CreateParams CreateParams
        {
            get
            {
                var cp = base.CreateParams;
                cp.ExStyle |= NativeMethods.WS_EX_NOACTIVATE
                            | NativeMethods.WS_EX_TOOLWINDOW
                            | NativeMethods.WS_EX_TOPMOST
                            | NativeMethods.WS_EX_TRANSPARENT;
                return cp;
            }
        }

        public void ShowBrightness(int value)
        {
            _brightness = Math.Max(0, Math.Min(100, value));
            var area = Screen.PrimaryScreen.WorkingArea;
            Location = new Point(
                area.Left + (area.Width - Width) / 2,
                area.Bottom - Height - 48
            );

            if (!Visible)
                Show();
            Invalidate();

            _hideTimer.Stop();
            _hideTimer.Start();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;

            // 绘制边框
            using (var borderPen = new Pen(Color.FromArgb(75, 75, 85), 1))
            {
                g.DrawRectangle(borderPen, 0, 0, Width - 1, Height - 1);
            }

            // 绘制标题与百分比
            using (var font = new Font("Microsoft YaHei UI", 9.5f, FontStyle.Bold))
            using (var brush = new SolidBrush(Color.White))
            {
                g.DrawString("屏幕亮度", font, brush, 14, 9);
                var pctText = _brightness + "%";
                var textSize = g.MeasureString(pctText, font);
                g.DrawString(pctText, font, brush, Width - textSize.Width - 14, 9);
            }

            // 绘制进度条背景与填充
            int barX = 14;
            int barY = 34;
            int barW = Width - 28;
            int barH = 8;

            using (var bgBrush = new SolidBrush(Color.FromArgb(65, 65, 72)))
            {
                g.FillRectangle(bgBrush, barX, barY, barW, barH);
            }

            int fillW = (int)Math.Round(barW * (_brightness / 100.0));
            if (fillW > 0)
            {
                using (var fillBrush = new SolidBrush(Color.FromArgb(255, 200, 70)))
                {
                    g.FillRectangle(fillBrush, barX, barY, fillW, barH);
                }
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
                _hideTimer.Dispose();
            base.Dispose(disposing);
        }
    }

    /// <summary>
    /// 托盘应用主上下文
    /// </summary>
    internal sealed class TrayAppContext : ApplicationContext
    {
        private const int HotkeyIdUp = 1;
        private const int HotkeyIdDown = 2;
        private const string RunRegPath = @"Software\Microsoft\Windows\CurrentVersion\Run";
        private const string RunValueName = "BrightnessStep1";

        private readonly AppConfig _config;
        private readonly BrightnessController _controller;
        private readonly HotkeyWindow _hotkeyWindow;
        private readonly OsdForm _osdForm;
        private readonly NotifyIcon _notifyIcon;
        private readonly ToolStripMenuItem _statusItem;
        private readonly ToolStripMenuItem _startupItem;
        private readonly Icon _trayIcon;

        public TrayAppContext()
        {
            _config = AppConfig.LoadOrCreate();
            _controller = new BrightnessController();
            _hotkeyWindow = new HotkeyWindow();
            _osdForm = new OsdForm();
            _trayIcon = CreateSunIcon();

            _statusItem = new ToolStripMenuItem("当前亮度: --%") { Enabled = false };
            _startupItem = new ToolStripMenuItem("开机自动启动")
            {
                Checked = IsAutoStartEnabled(),
                CheckOnClick = false
            };
            _startupItem.Click += OnToggleAutoStart;

            var openConfigItem = new ToolStripMenuItem("编辑快捷键配置 (brightness.ini)");
            openConfigItem.Click += delegate
            {
                var path = Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "brightness.ini");
                System.Diagnostics.Process.Start("notepad.exe", path);
            };

            var exitItem = new ToolStripMenuItem("退出");
            exitItem.Click += delegate { ExitThread(); };

            var menu = new ContextMenuStrip();
            menu.Items.Add(_statusItem);
            menu.Items.Add(new ToolStripSeparator());
            menu.Items.Add(_startupItem);
            menu.Items.Add(openConfigItem);
            menu.Items.Add(new ToolStripSeparator());
            menu.Items.Add(exitItem);
            menu.Opening += delegate { UpdateTrayStatus(_controller.GetCurrentBrightness()); };

            _notifyIcon = new NotifyIcon
            {
                Icon = _trayIcon,
                Text = "BrightnessStep1",
                ContextMenuStrip = menu,
                Visible = true
            };

            _hotkeyWindow.HotkeyPressed += OnHotkeyPressed;

            bool okUp = _hotkeyWindow.Register(HotkeyIdUp, _config.Modifiers, _config.UpKey);
            bool okDown = _hotkeyWindow.Register(HotkeyIdDown, _config.Modifiers, _config.DownKey);

            int current = _controller.GetCurrentBrightness();
            UpdateTrayStatus(current);

            if (!okUp || !okDown)
            {
                _notifyIcon.ShowBalloonTip(
                    4000,
                    "BrightnessStep1 热键注册冲突",
                    string.Format("快捷键 {0}+{1}/{2} 可能已被其他软件占用，请右键托盘修改 brightness.ini。",
                        _config.ModifiersText, _config.UpKey, _config.DownKey),
                    ToolTipIcon.Warning);
            }
        }

        private void OnHotkeyPressed(int id)
        {
            int delta = id == HotkeyIdUp ? _config.Step : -_config.Step;
            int updated = _controller.Adjust(delta);
            if (updated >= 0)
            {
                UpdateTrayStatus(updated);
                if (_config.ShowOsd)
                    _osdForm.ShowBrightness(updated);
            }
        }

        private void UpdateTrayStatus(int brightness)
        {
            string bText = brightness >= 0 ? brightness + "%" : "未知";
            _statusItem.Text = string.Format("当前亮度: {0} (步进 ±{1}%)", bText, _config.Step);
            string tip = string.Format("亮度: {0} ({1}+{2}/{3})",
                bText, _config.ModifiersText, _config.UpKey, _config.DownKey);
            _notifyIcon.Text = tip.Length > 63 ? tip.Substring(0, 63) : tip;
        }

        private void OnToggleAutoStart(object sender, EventArgs e)
        {
            bool targetState = !IsAutoStartEnabled();
            SetAutoStart(targetState);
            _startupItem.Checked = IsAutoStartEnabled();
        }

        private static bool IsAutoStartEnabled()
        {
            using (var key = Registry.CurrentUser.OpenSubKey(RunRegPath, false))
            {
                if (key == null) return false;
                var val = key.GetValue(RunValueName) as string;
                return !string.IsNullOrEmpty(val);
            }
        }

        private static void SetAutoStart(bool enable)
        {
            using (var key = Registry.CurrentUser.OpenSubKey(RunRegPath, true))
            {
                if (key == null) return;
                if (enable)
                {
                    key.SetValue(RunValueName, "\"" + Application.ExecutablePath + "\"");
                }
                else
                {
                    key.DeleteValue(RunValueName, false);
                }
            }
        }

        private static Icon CreateSunIcon()
        {
            using (var bmp = new Bitmap(32, 32))
            using (var g = Graphics.FromImage(bmp))
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.Clear(Color.Transparent);

                using (var pen = new Pen(Color.FromArgb(255, 210, 60), 2.4f))
                {
                    // 绘制太阳光线
                    for (int i = 0; i < 8; i++)
                    {
                        double angle = i * Math.PI / 4.0;
                        float x1 = 16 + (float)(Math.Cos(angle) * 9.5);
                        float y1 = 16 + (float)(Math.Sin(angle) * 9.5);
                        float x2 = 16 + (float)(Math.Cos(angle) * 14.0);
                        float y2 = 16 + (float)(Math.Sin(angle) * 14.0);
                        g.DrawLine(pen, x1, y1, x2, y2);
                    }
                }

                using (var brush = new SolidBrush(Color.FromArgb(255, 210, 60)))
                {
                    g.FillEllipse(brush, 10, 10, 12, 12);
                }

                IntPtr hIcon = bmp.GetHicon();
                try
                {
                    using (var temp = Icon.FromHandle(hIcon))
                    {
                        return (Icon)temp.Clone();
                    }
                }
                finally
                {
                    NativeMethods.DestroyIcon(hIcon);
                }
            }
        }

        protected override void ExitThreadCore()
        {
            _hotkeyWindow.Unregister(HotkeyIdUp);
            _hotkeyWindow.Unregister(HotkeyIdDown);
            _hotkeyWindow.Dispose();
            _osdForm.Dispose();
            _notifyIcon.Visible = false;
            _notifyIcon.Dispose();
            _trayIcon.Dispose();
            base.ExitThreadCore();
        }
    }

    internal static class NativeMethods
    {
        public const int WM_HOTKEY = 0x0312;

        public const uint MOD_ALT = 0x0001;
        public const uint MOD_CONTROL = 0x0002;
        public const uint MOD_SHIFT = 0x0004;
        public const uint MOD_WIN = 0x0008;

        public const int WS_EX_TRANSPARENT = 0x00000020;
        public const int WS_EX_TOOLWINDOW = 0x00000080;
        public const int WS_EX_TOPMOST = 0x00000008;
        public const int WS_EX_NOACTIVATE = 0x08000000;

        [DllImport("user32.dll", SetLastError = true)]
        public static extern bool RegisterHotKey(IntPtr hWnd, int id, uint fsModifiers, uint vk);

        [DllImport("user32.dll", SetLastError = true)]
        public static extern bool UnregisterHotKey(IntPtr hWnd, int id);

        [DllImport("user32.dll", SetLastError = true)]
        public static extern bool DestroyIcon(IntPtr hIcon);
    }
}
