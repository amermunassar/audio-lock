using System.Windows;
using System.Windows.Controls;

namespace AudioLock.UI;

public partial class DevicesPage : UserControl
{
    public DevicesPage()
    {
        InitializeComponent();
        Connect(Output, "Output priority", "output", false);
        Connect(OutputCalls, "Output priority for calls", "output", true);
        Connect(Mic, "Microphone priority", "mic", false);
        Connect(MicCalls, "Microphone priority for calls", "mic", true);
    }

    public Link Link { get; set; } = null!;

    private void Connect(PriorityList list, string title, string flow, bool communications)
    {
        list.Title = title;
        list.Changed += ids => Link.Command(new { cmd = "setPriority", flow, communications, ids });
    }

    public void Update(Snapshot s)
    {
        var perDevice = s.Settings.Get("mic.levelPerDevice", true);
        PerDevice.IsChecked = perDevice;
        Show("output", s.Output, OutputLocked, OutputFollows, Output, OutputCalls, false);
        Show("mic", s.Mic, MicLocked, MicFollows, Mic, MicCalls, perDevice);

        void Show(string flow, FlowInfo info, CheckBox locked, CheckBox follows,
            PriorityList list, PriorityList calls, bool levels)
        {
            var same = s.Settings.Get($"{flow}.communicationsFollowsDefault", true);
            locked.IsChecked = s.Settings.Get($"{flow}.locked", false);
            follows.IsChecked = same;
            calls.Visibility = same ? Visibility.Collapsed : Visibility.Visible;
            var mic = flow == "mic";
            list.Update(s.Settings.Devices(flow, "priority"), info, mic, levels);
            calls.Update(s.Settings.Devices(flow, "communicationsPriority"), info, mic, false);
        }
    }

    private void OnLock(object sender, RoutedEventArgs e) => Link.Command(new
    {
        cmd = "setDeviceLock",
        flow = sender == MicLocked ? "mic" : "output",
        on = ((CheckBox)sender).IsChecked == true,
    });

    private void OnFollows(object sender, RoutedEventArgs e) => Link.Command(new
    {
        cmd = "setCommunicationsFollows",
        flow = sender == MicFollows ? "mic" : "output",
        on = ((CheckBox)sender).IsChecked == true,
    });

    private void OnPerDevice(object sender, RoutedEventArgs e) => Link.Command(new
    {
        cmd = "setMicOptions",
        lockMute = (bool?)null,
        followDefault = (bool?)null,
        levelPerDevice = PerDevice.IsChecked,
    });
}
