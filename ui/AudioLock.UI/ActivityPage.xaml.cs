using System.IO;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;

namespace AudioLock.UI;

public partial class ActivityPage : UserControl
{
    public sealed record Row(string Time, string What, string From, string To, string Action)
    {
        public override string ToString() => $"{Time}\t{What}\t{From}\t{To}\t{Action}";
    }

    private LogEntry[] _entries = [];

    public ActivityPage() => InitializeComponent();

    public Link Link { get; set; } = null!;

    public void Show(LogEntry[] entries)
    {
        _entries = [.. entries.OrderByDescending(e => e.Time)];
        Fill();
    }

    private IEnumerable<LogEntry> Filtered()
    {
        var kind = (Filter.SelectedItem as ComboBoxItem)?.Tag as string;
        return _entries.Where(e => string.IsNullOrEmpty(kind) || e.Kind == kind);
    }

    private void Fill()
    {
        Rows.ItemsSource = Filtered().Select(ToRow).ToArray();
        Empty.Visibility = Rows.Items.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
    }

    private static Row ToRow(LogEntry e)
    {
        var time = DateTimeOffset.FromUnixTimeMilliseconds(e.Time).LocalDateTime;
        var today = time.Date == DateTime.Today;
        var action = e.Action switch
        {
            "putBack" => "Put back",
            "switchedBack" => "Switched back",
            "applied" => "Applied",
            "kept" => $"You kept {e.To}",
            "backedOff" => "Backed off",
            "fighting" => "Keeps fighting",
            "failed" => "Failed",
            var other => other,
        };
        return new Row(time.ToString(today ? "t" : "g"), e.What, e.From, e.To,
            action);
    }

    private void OnFilter(object sender, SelectionChangedEventArgs e)
    {
        // Also raised while the XAML is still loading.
        if (Rows is not null && Empty is not null)
        {
            Fill();
        }
    }

    private void OnCopy(object sender, RoutedEventArgs e)
    {
        var picked = Rows.SelectedItems.Count > 0 ? Rows.SelectedItems : Rows.Items;
        var text = string.Join(Environment.NewLine, picked.Cast<Row>());
        try
        {
            Clipboard.SetText(text);
        }
        catch (COMException)
        {
            // Another app is holding the clipboard.
            MessageBox.Show("The clipboard is busy. Try again.", "Audio Lock");
        }
    }

    private void OnExport(object sender, RoutedEventArgs e) =>
        Files.Save("audio-lock-activity.csv", "CSV file|*.csv", path =>
        {
            var lines = Filtered().Select(x => string.Join(',',
                new[]
                {
                    DateTimeOffset.FromUnixTimeMilliseconds(x.Time).ToString("O"),
                    x.Kind, x.What, x.From, x.To, x.Action, x.DeviceId ?? "", x.Process ?? "",
                }.Select(Quote)));
            File.WriteAllLines(path, ["time,kind,what,from,to,action,device,process", .. lines]);
        });

    /// <summary>
    /// Names come from other software. A leading quote mark stops a
    /// spreadsheet from running one as a formula.
    /// </summary>
    private static string Quote(string text)
    {
        var safe = text.Length > 0 && "=+-@".Contains(text[0]) ? "'" + text : text;
        return $"\"{safe.Replace("\"", "\"\"")}\"";
    }

    private void OnClear(object sender, RoutedEventArgs e)
    {
        if (MessageBox.Show("Delete the whole activity log?", "Audio Lock",
            MessageBoxButton.OKCancel, MessageBoxImage.Warning) == MessageBoxResult.OK)
        {
            Link.ClearActivity();
        }
    }
}
