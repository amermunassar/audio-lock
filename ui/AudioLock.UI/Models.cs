using System.Text.Json.Nodes;

namespace AudioLock.UI;

// What the tray process sends. Mirrors state.rs, activity.rs and protocol.rs.

public sealed record Message(
    string Type, string? Page, Anchor? Anchor, Snapshot? Data, float Peak, LogEntry[]? Entries);

/// <summary>The tray icon's place, in physical pixels.</summary>
public sealed record Anchor(int Left, int Top, int Right, int Bottom);

public sealed record TrayInfo(string Status, string Tooltip);

public sealed record Snapshot(
    TrayInfo Tray,
    string Headline,
    string[] Messages,
    FlowInfo Output,
    FlowInfo Mic,
    MicLevelInfo? MicLevel,
    AppInfo[] Apps,
    RuleInfo[]? Rules,
    int BlockedToday,
    bool ReadOnly,
    JsonObject Settings);

public sealed record FlowInfo(
    bool Locked, string? Current, DeviceInfo[] Devices, string? WaitingFor);

public sealed record DeviceInfo(
    string Id, string Name, bool Connected, bool Saved, string? Group, bool HandsFree,
    bool Ambiguous);

public sealed record MicLevelInfo(
    string Device, float Level, bool Muted, bool Locked, string Mode, string? Warning);

public sealed record AppInfo(
    string App, string Name, string? ExePath, float Volume, bool Locked, bool Running,
    string Mode, string? Warning);

/// <summary><c>Devices</c> is "all" or a list of output IDs.</summary>
public sealed record RuleInfo(
    string App, string Name, string? ExePath, float Volume, JsonNode Devices, string Mode);

public sealed record LogEntry(
    long Time, string Kind, string What, string From, string To, string Action,
    string? DeviceId, string? Process);

public sealed record SavedDevice(string Id, string Name, float? Level, bool LockLevel);

public static class SettingsJson
{
    public static T Get<T>(this JsonObject settings, string path, T fallback)
    {
        JsonNode? node = settings;
        foreach (var part in path.Split('.'))
        {
            node = (node as JsonObject)?[part];
        }
        return node is JsonValue value && value.TryGetValue<T>(out var found) ? found : fallback;
    }

    public static SavedDevice[] Devices(this JsonObject settings, string flow, string list)
    {
        if (settings[flow]?[list] is not JsonArray array)
        {
            return [];
        }
        return [.. array.OfType<JsonObject>().Select(d => new SavedDevice(
            d.Get("id", ""), d.Get("name", ""),
            d["level"]?.GetValue<float>(), d.Get("lockLevel", false)))];
    }

    /// <summary>A copy of one section with one value changed.</summary>
    public static JsonObject With(this JsonObject settings, string section, string key, JsonNode? value)
    {
        var copy = settings[section]?.DeepClone() as JsonObject ?? [];
        copy[key] = value;
        return copy;
    }
}
