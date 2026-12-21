using System.Globalization;
using Serilog;
using Serilog.Core;
using Serilog.Events;

namespace SharpLsp.Sidecar.Common.Logging;

/// <summary>
/// Process-wide structured logging for sidecars (replaces raw
/// <c>Console.Error</c> diagnostics). Implements [DIST-CLEAN-OUTPUT].
///
/// The Rust host inherits the sidecar's stderr straight into the editor's
/// user-facing Output panel, so routine diagnostics written to stderr flood it
/// (issue #78). Instead, sidecars log to a per-sidecar rolling file under the
/// system temp directory; genuinely user-facing signals (e.g. a Roslyn version
/// mismatch) are surfaced separately and intentionally.
/// </summary>
public static class SidecarLog
{
    private const string OutputTemplate =
        "{Timestamp:yyyy-MM-ddTHH:mm:ss.fffZ} [{Level:u3}] {Message:lj}{NewLine}{Exception}";

    /// <summary>
    /// Directory holding the rolling per-sidecar log files. Surfaced so a fatal
    /// startup failure can point the operator (and the Rust host's inherited
    /// stderr) at the logs instead of failing opaquely. Implements
    /// [DIST-FAILURE-UX] (GitHub #150).
    /// </summary>
    public static string LogDirectory { get; } = NativePaths.Temp("sharplsp-logs");

    /// <summary>
    /// Configures the global <see cref="Log.Logger" /> with a live-updatable level switch.
    /// Only a process entry point calls it, so a host made inside another process never takes
    /// that process's logger. Implements [SIDECAR-OBSERVABILITY] (#564).
    /// </summary>
    /// <param name="name">Identifies the sidecar (e.g. "csharp"); names the log file.</param>
    public static LoggingLevelSwitch Initialize(string name)
    {
        _ = Directory.CreateDirectory(LogDirectory);
        var levelSwitch = new LoggingLevelSwitch(
            HostLevel(Environment.GetEnvironmentVariable(LevelVariable))
        );

        Log.Logger = new LoggerConfiguration()
            .MinimumLevel.ControlledBy(levelSwitch)
            .WriteTo.File(
                NativePaths.Resolve(LogDirectory, $"sidecar-{name}.log"),
                rollingInterval: RollingInterval.Day,
                shared: true,
                outputTemplate: OutputTemplate,
                formatProvider: CultureInfo.InvariantCulture
            )
            .CreateLogger();
        return levelSwitch;
    }

    /// <summary>The variable the Rust host sets to its own level at spawn. [SIDECAR-OBSERVABILITY]</summary>
    public const string LevelVariable = "SHARPLSP_LOG_LEVEL";

    /// <summary>
    /// The level the host asked for, or <c>Information</c> when it named none:
    /// per-request lines are <c>Debug</c>, so a default session omits them (#564).
    /// </summary>
    public static LogEventLevel HostLevel(string? name)
    {
        return Enum.TryParse<LogEventLevel>(name, ignoreCase: false, out var level)
            ? level
            : LogEventLevel.Information;
    }

    /// <summary>Flushes and closes the global logger. Safe to call when uninitialized.</summary>
    public static void Shutdown()
    {
        Log.CloseAndFlush();
    }

    /// <summary>
    /// Collapses repeated identical lines in <paramref name="text" /> into a single
    /// line annotated with a repeat count, preserving first-seen order.
    ///
    /// A <c>ReflectionTypeLoadException</c> surfaced by MSBuild can carry dozens of
    /// identical "Could not load file or assembly" lines; this keeps the log to one
    /// line per distinct message instead of a flood.
    /// </summary>
    public static string CollapseRepeatedLines(string text)
    {
        var counts = new Dictionary<string, int>(StringComparer.Ordinal);
        var order = new List<string>();
        foreach (var rawLine in text.Split('\n'))
        {
            var line = rawLine.TrimEnd('\r');
            if (counts.TryAdd(line, 1))
            {
                order.Add(line);
            }
            else
            {
                counts[line]++;
            }
        }

        return string.Join('\n', order.Select(line => Annotate(line, counts[line])));
    }

    private static string Annotate(string line, int count)
    {
        return count > 1 ? $"{line} (repeated {count} times)" : line;
    }
}
