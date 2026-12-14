using System.Collections.ObjectModel;
using System.Windows;
using System.Windows.Input;

namespace AudioLock.UI;

public partial class FlyoutWindow : Window
{
    private readonly Link _link;
    private readonly Anchor _anchor;
    private readonly Action<string> _openSettings;
    private readonly DeviceModel _output;
    private readonly DeviceModel _mic;
    private readonly LevelModel _micLevel;
    private readonly ObservableCollection<AppModel> _apps = [];
    private bool _paused;
    private bool _closing;

    public FlyoutWindow(Link link, Anchor anchor, Action<string> openSettings)
    {
        InitializeComponent();
        _link = link;
        _anchor = anchor;
        _openSettings = openSettings;
        Output.Content = _output = new DeviceModel(link, "output", "Speakers / headphones");
        Mic.Content = _mic = new DeviceModel(link, "mic", "Microphone");
        MicSlider.Content = _micLevel = new LevelModel(
            "Mic level",
            level => link.Command(new { cmd = "setMicLevel", device = (string?)null, level }),
            on => link.Command(new { cmd = "setMicLock", device = (string?)null, on }));
        Apps.ItemsSource = _apps;
        SourceInitialized += (_, _) =>
        {
            Native.RoundCorners(this);
            // First onto the right monitor, so its scaling is used to measure.
            Native.PlaceNear(this, _anchor);
        };
        SizeChanged += (_, _) => Native.PlaceNear(this, _anchor);
        DpiChanged += (_, _) => Native.PlaceNear(this, _anchor);
        Loaded += (_, _) => link.Meter(true);
        Closing += (_, _) => _closing = true;
        Closed += (_, _) => link.Meter(false);
        Deactivated += (_, _) => CloseOnce();
        PreviewKeyDown += (_, e) =>
        {
            // Esc closes an open dropdown first.
            if (e.Key == Key.Escape && Mouse.Captured is null)
            {
                CloseOnce();
            }
        };
    }

    public void Update(Snapshot s)
    {
        _paused = s.Tray.Status == "paused";
        Headline.Text = s.Headline;
        PauseButton.Content = _paused ? "Resume now" : "Pause";
        Messages.ItemsSource = s.Messages;
        _output.Refresh(s.Output);
        _mic.Refresh(s.Mic);
        MicLevel.Visibility = s.MicLevel is null ? Visibility.Collapsed : Visibility.Visible;
        if (s.MicLevel is { } mic)
        {
            _micLevel.Refresh(mic.Level, mic.Locked, mic.Warning);
        }
        AppModel.Sync(_apps, _link, s.Apps);
        AppsPanel.Visibility = _apps.Count == 0 ? Visibility.Collapsed : Visibility.Visible;
        Blocked.Content = s.BlockedToday == 1
            ? "1 change blocked today"
            : $"{s.BlockedToday} changes blocked today";
    }

    // The square root spreads quiet sounds out, closer to how loud they seem.
    public void Meter(float peak) => MeterScale.ScaleX = Math.Sqrt(Math.Clamp(peak, 0, 1));

    private void CloseOnce()
    {
        if (!_closing)
        {
            Close();
        }
    }

    private void OnPause(object sender, RoutedEventArgs e)
    {
        if (_paused)
        {
            _link.Command(new { cmd = "resume" });
            return;
        }
        PauseButton.ContextMenu.PlacementTarget = PauseButton;
        PauseButton.ContextMenu.IsOpen = true;
    }

    private void Pause(int? minutes) => _link.Command(new { cmd = "pause", minutes });

    private void OnPause5(object sender, RoutedEventArgs e) => Pause(5);

    private void OnPause60(object sender, RoutedEventArgs e) => Pause(60);

    private void OnPauseUntilRestart(object sender, RoutedEventArgs e) => Pause(null);

    private void OnSettings(object sender, RoutedEventArgs e) => _openSettings("settings");

    private void OnActivity(object sender, RoutedEventArgs e) => _openSettings("activity");
}
