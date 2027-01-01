// Windows x64 test driver only. Aggregate PSS entries from our benchmark child.
// Never log handles, process IDs, paths, object names or addresses.
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public static class HandleCounts {
    // Relevant fields of the Windows SDK's 64-bit PSS_HANDLE_ENTRY.
    [StructLayout(LayoutKind.Explicit, Size = 136)]
    struct Entry {
        [FieldOffset(12)] public int ObjectType;
        [FieldOffset(28)] public uint Access;
        [FieldOffset(56)] public ushort TypeLength;
        [FieldOffset(64)] public IntPtr TypeName;
        [FieldOffset(88)] public int ExitStatus;
        [FieldOffset(116)] public int TargetPid;
    }

    [DllImport("kernel32")] static extern int PssCaptureSnapshot(IntPtr process, uint flags, uint context, out IntPtr snapshot);
    [DllImport("kernel32")] static extern int PssWalkMarkerCreate(IntPtr allocator, out IntPtr marker);
    [DllImport("kernel32")] static extern int PssWalkSnapshot(IntPtr snapshot, int kind, IntPtr marker, out Entry entry, int size);
    [DllImport("kernel32")] static extern int PssWalkMarkerFree(IntPtr marker);
    [DllImport("kernel32")] static extern int PssFreeSnapshot(IntPtr owner, IntPtr snapshot);

    static void Check(int result) {
        if (result != 0) throw new Win32Exception(result);
    }

    public static string Snapshot(Process process) {
        if (IntPtr.Size != 8) throw new PlatformNotSupportedException("Use 64-bit PowerShell.");
        var counts = new SortedDictionary<string, int>(StringComparer.Ordinal);
        int self = 0;
        // Capture handles, names, basic and type-specific information. No memory dump.
        Check(PssCaptureSnapshot(process.Handle, 0x3c, 0, out var snapshot));
        try {
            Check(PssWalkMarkerCreate(IntPtr.Zero, out var marker));
            try {
                while (true) {
                    int result = PssWalkSnapshot(snapshot, 2, marker, out var item, Marshal.SizeOf<Entry>());
                    if (result == 259) break; // ERROR_NO_MORE_ITEMS
                    Check(result);
                    if (item.ObjectType == 1 && item.TargetPid == process.Id &&
                        item.ExitStatus == 259 && item.Access == 0x1410) self++;
                    string type = item.TypeLength == 0 ? "Unknown" :
                        Marshal.PtrToStringUni(item.TypeName, item.TypeLength / 2).TrimEnd('\0');
                    counts.TryGetValue(type, out int value);
                    counts[type] = value + 1;
                }
            } finally {
                Check(PssWalkMarkerFree(marker));
            }
        } finally {
            Check(PssFreeSnapshot(new IntPtr(-1), snapshot));
        }
        var summary = new List<string> { "Self1410=" + self };
        foreach (var pair in counts) summary.Add(pair.Key + "=" + pair.Value);
        return string.Join(" ", summary);
    }

    [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern SafeFileHandle CreateFileW(string path, uint access, uint share, IntPtr security,
                                            uint creation, uint flags, IntPtr template);
    [DllImport("cldapi")] static extern int CfGetPlaceholderInfo(SafeFileHandle file, int level,
                                                                byte[] data, int length, IntPtr used);

    // Probe only the freshly created benchmark directory. No reads of file contents.
    public static string Volume(string dir) {
        var drive = new DriveInfo(Path.GetPathRoot(dir));
        using var file = CreateFileW(dir, 0x80, 7, IntPtr.Zero, 3, 0x02200000, IntPtr.Zero);
        if (file.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
        var buffer = new byte[4160];
        int status = CfGetPlaceholderInfo(file, 0, buffer, buffer.Length, IntPtr.Zero);
        return $"{drive.DriveType} {drive.DriveFormat} placeholder=0x{status:X8}";
    }
}
