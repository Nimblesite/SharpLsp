using Serilog;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>Best-effort cleanup of a temporary directory owned by an MSBuild operation.</summary>
internal static class BuildScratch
{
    internal static void Remove(string directory)
    {
        try
        {
            Directory.Delete(directory, recursive: true);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException)
        {
            Log.Debug(error, "Could not clean MSBuild scratch directory {Directory}", directory);
        }
    }
}
