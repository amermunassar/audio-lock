using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Input;

namespace AudioLock.UI;

/// <summary>A ranked device list. Rows drag, or move with Up and Down.</summary>
public partial class PriorityList : UserControl
{
    private sealed record Row(string Id, string Name, string Note, string Glyph, double Opacity)
    {
        public override string ToString() => $"{Name}, {Note}";
    }

    private DeviceInfo[] _known = [];
    private Row[] _rows = [];
    private Point _pressed;
    private Row? _dragged;

    public PriorityList() => InitializeComponent();

    public string Title
    {
        set
        {
            Heading.Text = value;
            AutomationProperties.SetName(Rows, value);
        }
    }

    /// <summary>Raised with the new order of device IDs.</summary>
    public event Action<string[]>? Changed;

    public void Update(SavedDevice[] saved, FlowInfo flow, bool mic, bool showLevels)
    {
        _known = flow.Devices;
        Row[] rows = [.. saved.Select(d =>
        {
            var found = _known.FirstOrDefault(k => k.Id == d.Id);
            var note = found switch
            {
                { Ambiguous: true } =>
                    "several devices have this name: remove this one and add the right one",
                { Connected: true, HandsFree: true } => "connected, Hands-Free",
                { Connected: true } => "connected",
                _ => "not connected",
            };
            if (showLevels && d.Level is { } level)
            {
                note += $", {level * 100:0}%{(d.LockLevel ? " locked" : "")}";
            }
            var opacity = found?.Connected == true ? 1 : 0.6;
            return new Row(d.Id, d.Name, note, mic ? "" : "", opacity);
        })];
        if (!rows.SequenceEqual(_rows))
        {
            var picked = (Rows.SelectedItem as Row)?.Id;
            Rows.ItemsSource = _rows = rows;
            Rows.SelectedItem = rows.FirstOrDefault(r => r.Id == picked);
        }
    }

    private void Send(IEnumerable<Row> rows) => Changed?.Invoke([.. rows.Select(r => r.Id)]);

    private void Move(Row? row, int to)
    {
        var from = Array.IndexOf(_rows, row);
        if (row is null || from < 0 || to < 0 || to >= _rows.Length || to == from)
        {
            return;
        }
        var rows = _rows.ToList();
        rows.RemoveAt(from);
        rows.Insert(to, row);
        Rows.ItemsSource = _rows = [.. rows];
        Rows.SelectedItem = row;
        Send(rows);
    }

    private void OnUp(object sender, RoutedEventArgs e) =>
        Move(Rows.SelectedItem as Row, Rows.SelectedIndex - 1);

    private void OnDown(object sender, RoutedEventArgs e) =>
        Move(Rows.SelectedItem as Row, Rows.SelectedIndex + 1);

    private void OnRemove(object sender, RoutedEventArgs e)
    {
        if (Rows.SelectedItem is Row row)
        {
            Send(_rows.Where(r => r != row));
        }
    }

    private void OnKey(object sender, KeyEventArgs e)
    {
        if (e.Key == Key.Delete)
        {
            OnRemove(sender, e);
            e.Handled = true;
        }
    }

    private void OnAdd(object sender, RoutedEventArgs e)
    {
        var menu = new ContextMenu { PlacementTarget = (UIElement)sender };
        foreach (var device in _known.Where(k => _rows.All(r => r.Id != k.Id)))
        {
            var choice = DeviceChoice.From(device, _known);
            // A TextBlock, because a plain header treats "_" as a shortcut key.
            var item = new MenuItem { Header = new TextBlock { Text = choice.ToString() } };
            item.Click += (_, _) => Changed?.Invoke([.. _rows.Select(r => r.Id), device.Id]);
            menu.Items.Add(item);
        }
        if (menu.Items.Count == 0)
        {
            menu.Items.Add(new MenuItem { Header = "Every device is in the list", IsEnabled = false });
        }
        menu.IsOpen = true;
    }

    private static Row? RowAt(object source) =>
        (source as FrameworkElement)?.DataContext as Row;

    private void OnMouseDown(object sender, MouseButtonEventArgs e)
    {
        _pressed = e.GetPosition(this);
        _dragged = RowAt(e.OriginalSource);
    }

    private void OnMouseMove(object sender, MouseEventArgs e)
    {
        if (e.LeftButton != MouseButtonState.Pressed || _dragged is not { } row)
        {
            return;
        }
        var moved = e.GetPosition(this) - _pressed;
        if (Math.Abs(moved.Y) > SystemParameters.MinimumVerticalDragDistance)
        {
            _dragged = null;
            DragDrop.DoDragDrop(Rows, new DataObject(typeof(Row), row), DragDropEffects.Move);
        }
    }

    private void OnDrop(object sender, DragEventArgs e)
    {
        // A row from the other list is not in this one, so Move ignores it.
        if (e.Data.GetData(typeof(Row)) is Row row)
        {
            var target = RowAt(e.OriginalSource);
            Move(row, target is null ? _rows.Length - 1 : Array.IndexOf(_rows, target));
        }
    }
}
