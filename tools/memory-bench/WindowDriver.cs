// Only target top-level windows owned by the measured process. No global keyboard or mouse input.
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public class WindowDriver {
    public readonly uint pid;
    public WindowDriver(uint id) { pid = id; }
    [StructLayout(LayoutKind.Sequential)] public struct Box { public int Left, Top, Right, Bottom; }
    delegate bool Handler(IntPtr w, IntPtr data);
    [DllImport("user32")] static extern bool EnumWindows(Handler fn, IntPtr data);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint id);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr w, StringBuilder name, int len);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr w, out Box box);
    [DllImport("user32")] static extern bool PostMessageW(IntPtr w, uint msg, int x, int y);
    [DllImport("user32")] static extern uint MapVirtualKeyW(uint vk, uint type);
    [DllImport("user32")] public static extern uint GetDpiForWindow(IntPtr w);
    [DllImport("user32")] public static extern IntPtr GetShellWindow();
    public bool Owns(IntPtr w) {
        uint id;
        return GetWindowThreadProcessId(w, out id) != 0 && id == pid && IsWindowVisible(w);
    }
    public string Title(IntPtr w) {
        if (!Owns(w)) return "";
        var s = new StringBuilder(512);
        GetWindowText(w, s, s.Capacity);
        return s.ToString();
    }
    public IntPtr[] Windows() {
        var windows = new List<IntPtr>();
        EnumWindows((w, data) => {
            if (Owns(w) && Title(w).Length > 0) windows.Add(w);
            return true;
        }, IntPtr.Zero);
        return windows.ToArray();
    }
    public Box Client(IntPtr w) {
        Box b;
        if (!Owns(w) || !GetClientRect(w, out b)) throw new InvalidOperationException("Missing target window");
        return b;
    }
    void Post(IntPtr w, uint msg, int x, int y) {
        if (!Owns(w) || !PostMessageW(w, msg, x, y)) throw new InvalidOperationException("Lost target window");
    }
    public void Close(IntPtr w) { Post(w, 0x10, 0, 0); }
    public void Key(IntPtr w, int vk) {
        int scan = ((int)MapVirtualKeyW((uint)vk, 0) << 16) | 1;
        Post(w, 0x100, vk, scan);
        Post(w, 0x101, vk, scan | unchecked((int)0xc0000000));
    }
    public void Click(IntPtr w, int x, int y) {
        var b = Client(w);
        if (x < 0 || y < 0 || x >= b.Right || y >= b.Bottom) throw new InvalidOperationException("Click outside client");
        int at = x | (y << 16);
        Post(w, 0x200, 0, at);
        Post(w, 0x201, 1, at);
        Post(w, 0x202, 0, at);
    }
}
