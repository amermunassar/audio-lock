using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace AudioLock.UI;

internal static partial class Native
{
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect
    {
        public int Left, Top, Right, Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MonitorInfo
    {
        public int Size;
        public Rect Monitor;
        public Rect Work;
        public uint Flags;
    }

    [LibraryImport("user32.dll")]
    private static partial nint MonitorFromRect(in Rect rect, uint flags);

    [LibraryImport("user32.dll", EntryPoint = "GetMonitorInfoW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool GetMonitorInfo(nint monitor, ref MonitorInfo info);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool GetWindowRect(nint window, out Rect rect);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool SetWindowPos(
        nint window, nint after, int x, int y, int width, int height, uint flags);

    [LibraryImport("dwmapi.dll")]
    private static partial int DwmSetWindowAttribute(
        nint window, uint attribute, in int value, int size);

    [LibraryImport("shell32.dll", EntryPoint = "ExtractIconExW",
        StringMarshalling = StringMarshalling.Utf16)]
    private static partial uint ExtractIconEx(
        string file, int index, out nint large, nint small, uint count);

    [LibraryImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static partial bool DestroyIcon(nint icon);

    private const uint NearestMonitor = 2;
    private const uint KeepSizeAndOrder = 0x0001 | 0x0004 | 0x0010;
    private const uint CornerPreference = 33;
    private const int Gap = 12;

    public static Rect WorkArea(Anchor anchor)
    {
        var rect = new Rect
        {
            Left = anchor.Left, Top = anchor.Top, Right = anchor.Right, Bottom = anchor.Bottom,
        };
        var info = new MonitorInfo { Size = Marshal.SizeOf<MonitorInfo>() };
        return GetMonitorInfo(MonitorFromRect(in rect, NearestMonitor), ref info)
            ? info.Work
            : default;
    }

    /// <summary>
    /// Puts a window next to the tray icon, inside the work area. Works in
    /// physical pixels, so it is right on every monitor.
    /// </summary>
    public static void PlaceNear(Window window, Anchor anchor)
    {
        var handle = new WindowInteropHelper(window).Handle;
        var work = WorkArea(anchor);
        if (handle == 0 || work.Right <= work.Left || !GetWindowRect(handle, out var size))
        {
            return;
        }
        var (width, height) = (size.Right - size.Left, size.Bottom - size.Top);
        var middle = (anchor.Left + anchor.Right) / 2;
        var right = Math.Max(work.Left + Gap, work.Right - width - Gap);
        var x = Math.Clamp(middle - width / 2, work.Left + Gap, right);
        var iconAtTop = (anchor.Top + anchor.Bottom) / 2 < (work.Top + work.Bottom) / 2;
        var y = iconAtTop ? work.Top + Gap : Math.Max(work.Top, work.Bottom - height - Gap);
        SetWindowPos(handle, 0, x, y, 0, 0, KeepSizeAndOrder);
    }

    public static void RoundCorners(Window window)
    {
        var round = 2;
        var handle = new WindowInteropHelper(window).Handle;
        _ = DwmSetWindowAttribute(handle, CornerPreference, in round, sizeof(int));
    }

    public static ImageSource? IconOf(string path)
    {
        if (ExtractIconEx(path, 0, out var icon, 0, 1) == 0 || icon == 0)
        {
            return null;
        }
        try
        {
            var image = Imaging.CreateBitmapSourceFromHIcon(
                icon, Int32Rect.Empty, BitmapSizeOptions.FromEmptyOptions());
            image.Freeze();
            return image;
        }
        finally
        {
            DestroyIcon(icon);
        }
    }
}

public static class AppIcons
{
    private static readonly Dictionary<string, ImageSource?> Known = [];

    public static ImageSource? Get(string? path)
    {
        if (string.IsNullOrEmpty(path))
        {
            return null;
        }
        if (!Known.TryGetValue(path, out var icon))
        {
            icon = Native.IconOf(path);
            Known[path] = icon;
        }
        return icon;
    }
}
