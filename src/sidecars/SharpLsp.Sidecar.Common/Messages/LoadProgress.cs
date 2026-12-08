using MessagePack;

namespace SharpLsp.Sidecar.Common.Messages;

/// <summary>
/// One step of a workspace load, sent to the host as a <c>workspace/progress</c>
/// notification while <c>workspace/open</c> runs, so the editor shows each project
/// restoring, loading and loaded instead of one wait. Positional keys mirror the
/// Rust host. Implements [PERF-PROGRESSIVE-LOAD].
/// </summary>
[MessagePackObject]
public sealed class LoadProgressEvent
{
    /// <summary><c>restoring</c>, <c>loading</c>, <c>loaded</c> or <c>failed</c>.</summary>
    [Key(0)]
    public string Phase { get; set; } = "";

    /// <summary>Absolute path of the project the step is about.</summary>
    [Key(1)]
    public string Project { get; set; } = "";

    /// <summary>Projects finished in this phase so far, this one included.</summary>
    [Key(2)]
    public int Done { get; set; }

    /// <summary>Projects in this phase.</summary>
    [Key(3)]
    public int Total { get; set; }

    /// <summary>The solution, project or folder the open that took this step loads.</summary>
    [Key(4)]
    public string Target { get; set; } = "";
}

/// <summary>
/// Where load steps go: the hosted sidecar forwards each one to the host; an
/// unhosted one (tests, tools) drops them. Reporting never blocks or throws into
/// the load. Implements [PERF-PROGRESSIVE-LOAD].
/// </summary>
public static class LoadProgress
{
    private static Action<LoadProgressEvent>? s_sink;

    /// <summary>Send every later step to <paramref name="sink" />; null drops them.</summary>
    public static void Attach(Action<LoadProgressEvent>? sink)
    {
        s_sink = sink;
    }

    /// <summary>Announce one project's step.</summary>
    public static void Report(string phase, string project, int done, int total)
    {
        s_sink?.Invoke(
            new LoadProgressEvent
            {
                Phase = phase,
                Project = project,
                Done = done,
                Total = total,
            }
        );
    }
}
