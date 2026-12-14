using System.IO;
using System.IO.Pipes;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;

namespace AudioLock.UI;

/// <summary>The pipe to the tray process: one JSON object per line.</summary>
public sealed class Link(Action<Message> handle)
{
    public static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    private readonly Channel<string> _out = Channel.CreateUnbounded<string>();
    private Task _writing = Task.CompletedTask;

    /// <summary>Returns when the tray process closes the pipe.</summary>
    public async Task Run(string name)
    {
        await using var pipe = new NamedPipeClientStream(
            ".", name, PipeDirection.InOut, PipeOptions.Asynchronous);
        await pipe.ConnectAsync(10_000);
        _writing = Write(pipe);
        using var reader = new StreamReader(pipe, Encoding.UTF8);
        while (await reader.ReadLineAsync() is { } line)
        {
            if (JsonSerializer.Deserialize<Message>(line, Json) is { } message)
            {
                handle(message);
            }
        }
    }

    private async Task Write(Stream pipe)
    {
        try
        {
            await foreach (var line in _out.Reader.ReadAllAsync())
            {
                await pipe.WriteAsync(Encoding.UTF8.GetBytes(line + "\n"));
            }
        }
        catch (Exception e) when (e is IOException or ObjectDisposedException)
        {
            // The reader sees the same thing and ends the app.
        }
    }

    /// <summary>Waits until everything sent has left.</summary>
    public async Task Finish()
    {
        _out.Writer.TryComplete();
        await Task.WhenAny(_writing, Task.Delay(1_000));
    }

    private void Send(object message) =>
        _out.Writer.TryWrite(JsonSerializer.Serialize(message, Json));

    /// <summary>Sends an engine command: an object with a "cmd" property.</summary>
    public void Command(object command) => Send(new { type = "command", command });

    public void Meter(bool on) => Send(new { type = "meter", on });

    public void RequestActivity() => Send(new { type = "activity" });

    public void ClearActivity() => Send(new { type = "clearActivity" });
}
