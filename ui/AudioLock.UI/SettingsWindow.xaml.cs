using System.Windows;
using System.Windows.Controls;

namespace AudioLock.UI;

public partial class SettingsWindow : Window
{
    private readonly Link _link;
    private readonly Dictionary<string, UIElement> _pages;
    private int _blocked = -1;

    public SettingsWindow(Link link)
    {
        InitializeComponent();
        _link = link;
        General.Link = Devices.Link = AppRules.Link = Activity.Link = link;
        _pages = new()
        {
            ["settings"] = General,
            ["devices"] = Devices,
            ["apps"] = AppRules,
            ["activity"] = Activity,
        };
        Go("settings");
    }

    public void Go(string page) => Nav.SelectedItem =
        Nav.Items.OfType<ListBoxItem>().First(i => (string)i.Tag == page);

    public void Update(Snapshot s)
    {
        Messages.ItemsSource = s.Messages;
        General.Update(s);
        Devices.Update(s);
        AppRules.Update(s);
        if (s.BlockedToday != _blocked)
        {
            _blocked = s.BlockedToday;
            _link.RequestActivity();
        }
    }

    public void ShowActivity(LogEntry[] entries) => Activity.Show(entries);

    private void OnNav(object sender, SelectionChangedEventArgs e)
    {
        // Also raised while the XAML is still loading.
        if (_pages is null || Nav.SelectedItem is not ListBoxItem { Tag: string picked })
        {
            return;
        }
        foreach (var (name, page) in _pages)
        {
            page.Visibility = name == picked ? Visibility.Visible : Visibility.Collapsed;
        }
        if (picked == "activity")
        {
            _link.RequestActivity();
        }
    }
}
