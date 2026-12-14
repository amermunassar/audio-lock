using System.IO;
using System.IO.Compression;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;
using Microsoft.Win32;

namespace AudioLock.UI;

public partial class GeneralPage : UserControl
{
    private static readonly JsonSerializerOptions Pretty = new() { WriteIndented = true };

    /// <summary>One number under Advanced. The engine keeps them in range.</summary>
    private sealed record Number(string Key, double Scale, TextBox Box);

    private readonly List<Number> _numbers = [];
    private JsonObject _settings = [];
    private bool _loading;

    public GeneralPage()
    {
        InitializeComponent();
        AddNumber("maxReverts", "Corrections before backing off", "corrections", 1);
        AddNumber("revertWindowSeconds", "Counted over", "seconds", 1);
        AddNumber("backOffSeconds", "Back-off time", "seconds", 1);
        AddNumber("revertWaitMs", "Wait before putting a value back", "ms", 1);
        AddNumber("deviceSettleMs", "Wait after a device change", "seconds", 1000);
    }

    public Link Link { get; set; } = null!;

    private void AddNumber(string key, string label, string unit, double scale)
    {
        var row = Numbers.RowDefinitions.Count;
        Numbers.RowDefinitions.Add(new RowDefinition());
        var box = new TextBox { Margin = new Thickness(0, 4, 8, 4) };
        AutomationProperties.SetName(box, $"{label}, {unit}");
        var number = new Number(key, scale, box);
        box.LostKeyboardFocus += (_, _) => Commit(number);
        box.KeyDown += (_, e) =>
        {
            if (e.Key == Key.Enter)
            {
                Commit(number);
            }
        };
        Place(new TextBlock { Text = label, VerticalAlignment = VerticalAlignment.Center }, 0);
        Place(box, 1);
        Place(new TextBlock { Text = unit, VerticalAlignment = VerticalAlignment.Center }, 2);
        _numbers.Add(number);

        void Place(UIElement element, int column)
        {
            Grid.SetRow(element, row);
            Grid.SetColumn(element, column);
            Numbers.Children.Add(element);
        }
    }

    public void Update(Snapshot s)
    {
        _settings = s.Settings;
        _loading = true;
        StartWithWindows.IsChecked = _settings.Get("general.startWithWindows", true);
        HideIcon.IsChecked = _settings.Get("general.hideIconWhenUnlocked", false);
        var level = _settings.Get("notifications", "every");
        Notifications.SelectedItem = Notifications.Items.OfType<ComboBoxItem>()
            .FirstOrDefault(i => (string)i.Tag == level);
        Aggressive.IsChecked = _settings.Get("mic.mode", "normal") == "aggressive";
        LockMute.IsChecked = _settings.Get("mic.lockMute", false);
        FollowDefault.IsChecked = _settings.Get("mic.followDefault", true);
        AllowDucking.IsChecked = _settings.Get("advanced.allowDucking", true);
        LockMaster.IsChecked = _settings.Get("advanced.lockMasterVolume", false);
        foreach (var n in _numbers.Where(n => !n.Box.IsKeyboardFocused))
        {
            n.Box.Text = Shown(n);
        }
        _loading = false;
    }

    private string Shown(Number n) =>
        (_settings.Get($"advanced.{n.Key}", 0L) / n.Scale).ToString("0.###");

    private void Commit(Number n)
    {
        if (n.Box.Text == Shown(n))
        {
            return;
        }
        if (!double.TryParse(n.Box.Text, out var value) || value is < 0 or > 1_000_000)
        {
            n.Box.Text = Shown(n);
            return;
        }
        SendAdvanced(n.Key, (long)Math.Round(value * n.Scale));
    }

    private void SendAdvanced(string key, JsonNode value) => Link.Command(
        new { cmd = "setAdvanced", advanced = _settings.With("advanced", key, value) });

    private void OnGeneral(object sender, RoutedEventArgs e)
    {
        var general = _settings.With(
            "general", "startWithWindows", StartWithWindows.IsChecked == true);
        general["hideIconWhenUnlocked"] = HideIcon.IsChecked == true;
        Link.Command(new { cmd = "setGeneral", general });
    }

    private void OnNotifications(object sender, SelectionChangedEventArgs e)
    {
        if (!_loading && Notifications.SelectedItem is ComboBoxItem { Tag: string level })
        {
            Link.Command(new { cmd = "setNotifications", level });
        }
    }

    private void OnAggressive(object sender, RoutedEventArgs e) => Link.Command(
        new { cmd = "setMicMode", mode = Aggressive.IsChecked == true ? "aggressive" : "normal" });

    private void OnMicOptions(object sender, RoutedEventArgs e) => Link.Command(new
    {
        cmd = "setMicOptions",
        lockMute = sender == LockMute ? LockMute.IsChecked : null,
        followDefault = sender == FollowDefault ? FollowDefault.IsChecked : null,
        levelPerDevice = (bool?)null,
    });

    private void OnAdvanced(object sender, RoutedEventArgs e) =>
        SendAdvanced("allowDucking", AllowDucking.IsChecked == true);

    private void OnMaster(object sender, RoutedEventArgs e) =>
        SendAdvanced("lockMasterVolume", LockMaster.IsChecked == true);

    private void OnExport(object sender, RoutedEventArgs e) =>
        Files.Save("audio-lock-settings.json", "Settings|*.json",
            path => File.WriteAllText(path, _settings.ToJsonString(Pretty)));

    private void OnImport(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog { Filter = "Settings|*.json" };
        if (dialog.ShowDialog() != true)
        {
            return;
        }
        Files.Try(() =>
        {
            if (new FileInfo(dialog.FileName).Length > 500_000)
            {
                throw new IOException("That file is too big to be Audio Lock settings.");
            }
            // The engine checks the file and reports anything wrong with it.
            var json = File.ReadAllText(dialog.FileName);
            if (Ask("Replace all your settings with the ones in this file? Its locks apply right away."))
            {
                Link.Command(new { cmd = "importSettings", json });
            }
        });
    }

    private void OnReset(object sender, RoutedEventArgs e)
    {
        if (Ask("Remove every lock and go back to the default settings?"))
        {
            Link.Command(new { cmd = "reset" });
        }
    }

    private static bool Ask(string question) => MessageBox.Show(
        question, "Audio Lock", MessageBoxButton.OKCancel, MessageBoxImage.Warning)
        == MessageBoxResult.OK;

    private void OnReport(object sender, RoutedEventArgs e) =>
        Files.Save("audio-lock-report.zip", "Zip file|*.zip", path =>
        {
            var logs = Path.Combine(Environment.GetFolderPath(
                Environment.SpecialFolder.LocalApplicationData), "AudioLock");
            using var file = File.Create(path);
            using var zip = new ZipArchive(file, ZipArchiveMode.Create);
            foreach (var log in Directory.Exists(logs) ? Directory.GetFiles(logs, "*.log*") : [])
            {
                // The tray process may be writing to it right now.
                using var from = new FileStream(
                    log, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                using var to = zip.CreateEntry(Path.GetFileName(log)).Open();
                from.CopyTo(to);
            }
            using var settings = new StreamWriter(zip.CreateEntry("settings.json").Open());
            settings.Write(_settings.ToJsonString(Pretty));
        });
}

internal static class Files
{
    public static void Save(string name, string filter, Action<string> write)
    {
        var dialog = new SaveFileDialog { FileName = name, Filter = filter };
        if (dialog.ShowDialog() == true)
        {
            Try(() => write(dialog.FileName));
        }
    }

    public static void Try(Action action)
    {
        try
        {
            action();
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            MessageBox.Show(e.Message, "Audio Lock", MessageBoxButton.OK, MessageBoxImage.Error);
        }
    }
}
