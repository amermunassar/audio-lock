using System.Windows;

namespace AudioLock.UI;

public partial class FirstRunWindow : Window
{
    private readonly Link _link;
    private readonly Throttle _throttle = new();
    private bool _refreshing;
    private bool _hintShown;
    private DateTime _touched;

    public FirstRunWindow(Link link, bool afterError)
    {
        InitializeComponent();
        _link = link;
        Note.Visibility = afterError ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>True once the user has made the choice.</summary>
    public bool Done { get; private set; }

    public void Update(Snapshot s)
    {
        static string Name(FlowInfo flow) =>
            flow.Devices.FirstOrDefault(d => d.Id == flow.Current)?.Name ?? "None connected";
        OutputName.Text = Name(s.Output);
        if (s.MicLevel is not { } mic)
        {
            MicName.Text = Name(s.Mic);
            return;
        }
        var percent = (int)Math.Round(mic.Level * 100);
        MicName.Text = $"{Name(s.Mic)} at {percent}%";
        if (!_hintShown && percent is < 20 or 100)
        {
            _hintShown = true;
            LevelText.Text = percent == 100
                ? "Your mic is at 100%, which often sounds loud to others. Set it now?"
                : $"Your mic is at {percent}%, which is often too quiet. Set it now?";
            LevelHint.Visibility = Visibility.Visible;
        }
        if (DateTime.UtcNow - _touched > TimeSpan.FromMilliseconds(500))
        {
            _refreshing = true;
            LevelSlider.Value = percent;
            _refreshing = false;
        }
    }

    private void OnLevel(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_refreshing || _link is null)
        {
            return;
        }
        _touched = DateTime.UtcNow;
        var level = (float)(Math.Round(e.NewValue) / 100);
        _throttle.Run(() => _link.Command(
            new { cmd = "setMicLevel", device = (string?)null, level }));
    }

    private void OnChoose(object sender, RoutedEventArgs e)
    {
        Choices.Visibility = Visibility.Visible;
        ChooseLine.Visibility = Visibility.Collapsed;
    }

    private void OnKeep(object sender, RoutedEventArgs e)
    {
        _link.Command(new
        {
            cmd = "firstRun",
            output = LockOutput.IsChecked == true,
            mic = LockMic.IsChecked == true,
            micLevel = LockLevel.IsChecked == true,
        });
        Done = true;
        Close();
    }
}
