using System.Collections.ObjectModel;
using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Threading;

namespace AudioLock.UI;

public abstract class Observable : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;

    protected void Raise([CallerMemberName] string? name = null) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));

    protected bool Set<T>(ref T field, T value, [CallerMemberName] string? name = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value))
        {
            return false;
        }
        field = value;
        Raise(name);
        return true;
    }
}

/// <summary>Sends the newest value at most every 50 ms while a slider moves.</summary>
public sealed class Throttle
{
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(50) };
    private Action? _next;

    public Throttle() => _timer.Tick += (_, _) =>
    {
        if (_next is null)
        {
            _timer.Stop();
        }
        Fire();
    };

    public void Run(Action send)
    {
        _next = send;
        if (!_timer.IsEnabled)
        {
            Fire();
            _timer.Start();
        }
    }

    private void Fire()
    {
        var send = _next;
        _next = null;
        send?.Invoke();
    }
}

/// <summary>A level slider with its lock button.</summary>
public sealed class LevelModel(string title, Action<float> setLevel, Action<bool> setLock)
    : Observable
{
    private readonly Throttle _throttle = new();
    private DateTime _touched;
    private double _level;
    private bool _locked;
    private string? _warning;

    public double Level
    {
        get => _level;
        set
        {
            // Only the slider comes through here; Refresh does not.
            if (Set(ref _level, Math.Round(value)))
            {
                _touched = DateTime.UtcNow;
                var level = (float)(_level / 100);
                _throttle.Run(() => setLevel(level));
                RaiseTexts();
            }
        }
    }

    public bool Locked
    {
        get => _locked;
        set
        {
            if (Set(ref _locked, value))
            {
                setLock(value);
                RaiseTexts();
            }
        }
    }

    public string? Warning { get => _warning; private set => Set(ref _warning, value); }
    public string Percent => $"{_level:0}%";
    public string LockGlyph => Glyphs.Lock(_locked);
    public string SliderName => title;
    public string LockName => $"{title} lock, {Percent}";
    public string LockTip => _locked ? $"Stop keeping {Lower} at {Percent}" : $"Keep {Lower} at {Percent}";

    private string Lower => title == "Mic level" ? "the mic" : title[..^" volume".Length];

    public void Refresh(float level, bool locked, string? warning)
    {
        Warning = warning;
        // While the user drags, an older value must not pull the slider back.
        if (DateTime.UtcNow - _touched > TimeSpan.FromMilliseconds(500))
        {
            Set(ref _level, Math.Round(level * 100), nameof(Level));
        }
        Set(ref _locked, locked, nameof(Locked));
        RaiseTexts();
    }

    private void RaiseTexts()
    {
        Raise(nameof(Percent));
        Raise(nameof(LockGlyph));
        Raise(nameof(LockName));
        Raise(nameof(LockTip));
    }
}

public sealed record DeviceChoice(string Id, string Name, bool Connected, string? Note)
{
    public double Opacity => Connected ? 1 : 0.5;

    public static DeviceChoice From(DeviceInfo d, IEnumerable<DeviceInfo> all)
    {
        var note = d.Ambiguous ? "pick this one in Settings"
            : !d.Connected ? "not connected"
            : d.HandsFree ? "Hands-Free, for calls"
            : d.Group is { } g && all.Any(o => o.Group == g && o.HandsFree) ? "stereo"
            : null;
        return new DeviceChoice(d.Id, d.Name, d.Connected, note);
    }

    // What a screen reader says for the item.
    public override string ToString() => Note is null ? Name : $"{Name}, {Note}";
}

/// <summary>A default-device dropdown with its lock button.</summary>
public sealed class DeviceModel(Link link, string flow, string title) : Observable
{
    private DeviceChoice[] _choices = [];
    private DeviceChoice? _selected;
    private bool _locked;
    private string? _waiting;

    public DeviceChoice[] Choices { get => _choices; private set => Set(ref _choices, value); }

    public DeviceChoice? Selected
    {
        get => _selected;
        set
        {
            // Null comes from the list being replaced, not from the user.
            if (value is null || value.Id == _selected?.Id)
            {
                return;
            }
            _selected = value;
            Raise();
            Raise(nameof(LockTip));
            link.Command(new { cmd = "selectDevice", flow, id = value.Id });
        }
    }

    public bool Locked
    {
        get => _locked;
        set
        {
            if (Set(ref _locked, value))
            {
                link.Command(new { cmd = "setDeviceLock", flow, on = value });
                Raise(nameof(LockGlyph));
                Raise(nameof(LockTip));
            }
        }
    }

    public string? Waiting { get => _waiting; private set => Set(ref _waiting, value); }
    public string Title => title;
    public string LockGlyph => Glyphs.Lock(_locked);
    public string LockName => $"{title} lock";

    public string LockTip => _locked
        ? "Let Windows and apps choose the device"
        : $"Keep {_selected?.Name ?? "this device"} as the default";

    public void Refresh(FlowInfo info)
    {
        var shown = info.Devices.Where(d => d.Connected || d.Saved);
        DeviceChoice[] choices = [.. shown.Select(d => DeviceChoice.From(d, info.Devices))];
        if (!choices.SequenceEqual(_choices))
        {
            Choices = choices;
        }
        _selected = _choices.FirstOrDefault(c => c.Id == info.Current);
        Raise(nameof(Selected));
        Set(ref _locked, info.Locked, nameof(Locked));
        Waiting = info.WaitingFor is { } name ? $"Waiting for {name}" : null;
        Raise(nameof(LockGlyph));
        Raise(nameof(LockTip));
    }
}

public sealed class AppModel : Observable
{
    private bool _running;

    public AppModel(Link link, AppInfo info)
    {
        App = info.App;
        Name = info.Name;
        Icon = AppIcons.Get(info.ExePath);
        Level = new LevelModel(
            $"{info.Name} volume",
            volume => link.Command(new { cmd = "setAppVolume", app = App, volume }),
            on => link.Command(new { cmd = "setAppLock", app = App, on }));
    }

    public string App { get; }
    public string Name { get; }
    public ImageSource? Icon { get; }
    public LevelModel Level { get; }
    public bool Running { get => _running; private set => Set(ref _running, value); }
    public double Opacity => _running ? 1 : 0.6;
    public string? Note => _running ? null : "applies when opened";

    public void Refresh(AppInfo info)
    {
        Running = info.Running;
        Level.Refresh(info.Volume, info.Locked, info.Warning);
        Raise(nameof(Opacity));
        Raise(nameof(Note));
    }

    /// <summary>
    /// Updates a list in place, so a focused slider keeps its focus.
    /// </summary>
    public static void Sync(ObservableCollection<AppModel> list, Link link, AppInfo[] apps)
    {
        for (var i = list.Count - 1; i >= 0; i--)
        {
            if (!apps.Any(a => a.App == list[i].App))
            {
                list.RemoveAt(i);
            }
        }
        for (var i = 0; i < apps.Length; i++)
        {
            var at = i;
            while (at < list.Count && list[at].App != apps[i].App)
            {
                at++;
            }
            if (at >= list.Count)
            {
                list.Insert(i, new AppModel(link, apps[i]));
            }
            else if (at != i)
            {
                list.Move(at, i);
            }
            list[i].Refresh(apps[i]);
        }
    }
}

public static class Glyphs
{
    public static string Lock(bool locked) => locked ? "" : "";
}

/// <summary>A dropdown whose disconnected devices can't be picked.</summary>
public sealed class DeviceBox : ComboBox
{
    // Theme styles are found by exact type, so ask for the base type's.
    public DeviceBox() => SetResourceReference(StyleProperty, typeof(ComboBox));

    protected override void PrepareContainerForItemOverride(DependencyObject element, object item)
    {
        base.PrepareContainerForItemOverride(element, item);
        if (element is ComboBoxItem container && item is DeviceChoice choice)
        {
            container.IsEnabled = choice.Connected;
        }
    }
}
