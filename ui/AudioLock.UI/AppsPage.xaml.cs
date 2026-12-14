using System.IO;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Microsoft.Win32;

namespace AudioLock.UI;

public partial class AppsPage : UserControl
{
    /// <summary>The devices a lock applies to. No ID means all of them.</summary>
    public sealed record ScopeChoice(string? Id, string Name)
    {
        public override string ToString() => Name;
    }

    public sealed record Rule(
        Link Link, string App, string Name, string Percent, ImageSource? Icon,
        ScopeChoice[] Scopes, ScopeChoice Saved, bool IsAggressive)
    {
        public ScopeChoice? Scope
        {
            get => Saved;
            set
            {
                if (value is not null && value != Saved)
                {
                    object devices = value.Id is { } id ? new[] { id } : "all";
                    Link.Command(new { cmd = "setAppDevices", app = App, devices });
                }
            }
        }

        public bool Aggressive
        {
            get => IsAggressive;
            set => Link.Command(
                new { cmd = "setAppMode", app = App, mode = value ? "aggressive" : "normal" });
        }
    }

    private static readonly ScopeChoice All = new(null, "All devices");

    private AppInfo[] _apps = [];
    private string[] _ignored = [];
    private string _shown = "";

    public AppsPage() => InitializeComponent();

    public Link Link { get; set; } = null!;

    public void Update(Snapshot s)
    {
        _apps = s.Apps;
        _ignored = [.. (s.Settings["ignoredApps"] as JsonArray ?? [])
            .Select(n => n?.ToString() ?? "")];
        var outputs = s.Output.Devices.Select(d => new ScopeChoice(d.Id, d.Name)).ToArray();
        var rules = s.Rules ?? [];
        // Rows are rebuilt only when something in them changed, so an open
        // dropdown isn't closed by an unrelated update.
        var shown = string.Join('\n', rules.Select(r => $"{r}{r.Devices.ToJsonString()}"))
            + string.Join('\n', outputs.Select(o => o.ToString()))
            + string.Join('\n', _ignored);
        if (shown == _shown)
        {
            return;
        }
        _shown = shown;
        Rules.ItemsSource = rules.Select(r =>
        {
            var only = (r.Devices as JsonArray)?.FirstOrDefault()?.ToString();
            var saved = only is null ? All
                : outputs.FirstOrDefault(o => o.Id == only) ?? new ScopeChoice(only, "Another device");
            ScopeChoice[] scopes = [All, .. outputs.Union([saved]).Where(c => c != All)];
            return new Rule(Link, r.App, r.Name, $"{r.Volume * 100:0}%", AppIcons.Get(r.ExePath),
                scopes, saved, r.Mode == "aggressive");
        }).ToArray();
        NoRules.Visibility = rules.Length == 0 ? Visibility.Visible : Visibility.Collapsed;
        Ignored.ItemsSource = _ignored;
    }

    private static T Item<T>(object sender) => (T)((FrameworkElement)sender).DataContext;

    private void OnRemove(object sender, RoutedEventArgs e) =>
        Link.Command(new { cmd = "setAppLock", app = Item<Rule>(sender).App, on = false });

    private void OnUnignore(object sender, RoutedEventArgs e)
    {
        var name = Item<string>(sender);
        SendIgnored(_ignored.Where(a => a != name));
    }

    private void SendIgnored(IEnumerable<string> apps) =>
        Link.Command(new { cmd = "setIgnoredApps", apps = apps.Distinct().ToArray() });

    private void OnAdd(object sender, RoutedEventArgs e) => Pick(
        sender,
        _apps.Where(a => a is { Running: true, Locked: false }),
        app => Link.Command(new { cmd = "setAppLock", app = app.App, on = true }),
        path => Link.Command(new
        {
            cmd = "addAppRule",
            matches = new { exePath = path, exeName = Path.GetFileName(path) },
            name = Path.GetFileNameWithoutExtension(path),
            volume = 1.0f,
        }));

    private void OnIgnore(object sender, RoutedEventArgs e) => Pick(
        sender,
        _apps.Where(a => a.Running),
        app => SendIgnored([.. _ignored,
            app.ExePath is { } path ? Path.GetFileName(path) : app.App]),
        path => SendIgnored([.. _ignored, Path.GetFileName(path)]));

    private static void Pick(
        object button, IEnumerable<AppInfo> apps, Action<AppInfo> picked, Action<string> browsed)
    {
        var menu = new ContextMenu { PlacementTarget = (UIElement)button };
        foreach (var app in apps)
        {
            var item = new MenuItem { Header = new TextBlock { Text = app.Name } };
            item.Click += (_, _) => picked(app);
            menu.Items.Add(item);
        }
        var browse = new MenuItem { Header = "Browse for an app" };
        browse.Click += (_, _) =>
        {
            var dialog = new OpenFileDialog { Filter = "Apps|*.exe" };
            if (dialog.ShowDialog() == true)
            {
                browsed(dialog.FileName);
            }
        };
        menu.Items.Add(browse);
        menu.IsOpen = true;
    }
}
