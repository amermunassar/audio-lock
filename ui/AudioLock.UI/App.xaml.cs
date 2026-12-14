using System.Windows;

namespace AudioLock.UI;

/// <summary>
/// Shows the windows the tray process asks for, and exits when the last one
/// closes. Started by the tray process only; it has no use on its own.
/// </summary>
public partial class App : Application
{
    /// <summary>
    /// A click on the tray icon first closes the flyout (it loses focus) and
    /// then asks for it again. Within this time that means "close it".
    /// </summary>
    private static readonly TimeSpan ToggleTime = TimeSpan.FromMilliseconds(350);

    private Link _link = null!;
    private Anchor _anchor = new(0, 0, 0, 0);
    private Snapshot? _snapshot;
    private FlyoutWindow? _flyout;
    private SettingsWindow? _settings;
    private FirstRunWindow? _firstRun;
    private DateTime _flyoutClosed;

    protected override async void OnStartup(StartupEventArgs e)
    {
        base.OnStartup(e);
        var at = Array.IndexOf(e.Args, "--pipe");
        if (at < 0 || at + 1 >= e.Args.Length)
        {
            MessageBox.Show("Open Audio Lock from its tray icon.", "Audio Lock");
            Shutdown();
            return;
        }
        _link = new Link(Handle);
        try
        {
            await _link.Run(e.Args[at + 1]);
        }
        catch (Exception error) when (error is System.IO.IOException or TimeoutException
            or UnauthorizedAccessException or OperationCanceledException)
        {
            // The tray process is gone or closed the pipe.
        }
        Shutdown();
    }

    private void Handle(Message message)
    {
        switch (message.Type)
        {
            case "show":
                _anchor = message.Anchor ?? _anchor;
                Open(message.Page ?? "flyout");
                break;
            case "snapshot" when message.Data is { } data:
                _snapshot = data;
                _flyout?.Update(data);
                _settings?.Update(data);
                _firstRun?.Update(data);
                break;
            case "meter":
                _flyout?.Meter(message.Peak);
                break;
            case "activity":
                _settings?.ShowActivity(message.Entries ?? []);
                break;
        }
    }

    private void Open(string page)
    {
        switch (page)
        {
            case "flyout":
                if (DateTime.UtcNow - _flyoutClosed > ToggleTime)
                {
                    OpenFlyout();
                }
                break;
            case "firstRun" or "firstRunAfterError":
                if (_firstRun is null)
                {
                    _firstRun = new FirstRunWindow(_link, page == "firstRunAfterError");
                    _firstRun.Closed += (_, _) =>
                    {
                        var done = _firstRun.Done;
                        _firstRun = null;
                        if (done)
                        {
                            // Shows where the app lives. The only tour there is.
                            OpenFlyout();
                        }
                        ExitIfIdle();
                    };
                    Present(_firstRun);
                }
                _firstRun.Activate();
                break;
            default:
                OpenSettings(page);
                break;
        }
    }

    private void OpenFlyout()
    {
        if (_flyout is not null)
        {
            _flyout.Activate();
            return;
        }
        _flyout = new FlyoutWindow(_link, _anchor, OpenSettings);
        _flyout.Closed += (_, _) =>
        {
            _flyout = null;
            _flyoutClosed = DateTime.UtcNow;
            ExitIfIdle();
        };
        Present(_flyout);
        _flyout.Activate();
    }

    private void OpenSettings(string page)
    {
        if (_settings is null)
        {
            _settings = new SettingsWindow(_link);
            _settings.Closed += (_, _) =>
            {
                _settings = null;
                ExitIfIdle();
            };
            Present(_settings);
        }
        _settings.Go(page);
        _settings.Activate();
    }

    private void Present(Window window)
    {
        if (_snapshot is { } data)
        {
            switch (window)
            {
                case FlyoutWindow w: w.Update(data); break;
                case SettingsWindow w: w.Update(data); break;
                case FirstRunWindow w: w.Update(data); break;
            }
        }
        window.Show();
    }

    private async void ExitIfIdle()
    {
        await Task.Delay(ToggleTime);
        if (_flyout is null && _settings is null && _firstRun is null)
        {
            await _link.Finish();
            Shutdown();
        }
    }
}
