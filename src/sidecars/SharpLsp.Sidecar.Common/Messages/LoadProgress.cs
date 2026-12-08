namespace SharpLsp.Sidecar.Common.Messages;

/// <summary>
/// Where load steps go: the hosted sidecar forwards each one to the host; an
/// unhosted one (tests, tools) drops them. Reporting never blocks or throws into
/// the load. Implements [PERF-PROGRESSIVE-LOAD].
/// </summary>
public static class LoadProgress
{
    private static Action<string, string, int, int>? s_sink;

    /// <summary>Send every later step to <paramref name="sink" />; null drops them.</summary>
    public static void Attach(Action<string, string, int, int>? sink)
    {
        s_sink = sink;
    }

    /// <summary>Announce one project's step.</summary>
    public static void Report(string phase, string project, int done, int total)
    {
        s_sink?.Invoke(phase, project, done, total);
    }
}
