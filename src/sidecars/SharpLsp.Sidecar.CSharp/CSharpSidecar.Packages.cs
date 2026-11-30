using MessagePack;
using SharpLsp.Sidecar.Common;
using ByteResult = Outcome.Result<byte[], string>;

namespace SharpLsp.Sidecar.CSharp;

/// <summary>
/// Handlers for MSBuild project-file editing (GitHub #4 [NUGET-XML-DOM];
/// GitHub #493 [SE-ADD-FILE-REQUEST]). The Rust host decides which file to edit
/// and delegates the actual XML mutation here so it goes through the real MSBuild
/// document model — package entries and <c>Compile</c> items alike.
/// </summary>
internal sealed partial class CSharpSidecar
{
    /// <summary>The handler that applies <paramref name="edit"/> to each request it receives.</summary>
    private static Func<byte[], CancellationToken, Task<ByteResult>> ProjectFileEdit<TRequest>(
        Func<TRequest, PackageEditResult> edit
    )
        where TRequest : class
    {
        return (payload, ct) => EditProjectFileAsync(payload, edit, ct);
    }

    /// <summary>How long an edit waits for a peer (<c>dotnet list</c>, MSBuild) to release the file.</summary>
    private static readonly TimeSpan EditLockTimeout = TimeSpan.FromSeconds(30);

    /// <summary>
    /// Deserialize an edit request, run it, and serialize its result. Any failure
    /// (unreadable file, missing anchor, …) becomes a wire error for the host to
    /// surface through its own <c>Result</c>. A peer briefly holding the file
    /// delays the edit instead of failing it.
    /// </summary>
    private static async Task<ByteResult> EditProjectFileAsync<TRequest>(
        byte[] payload,
        Func<TRequest, PackageEditResult> edit,
        CancellationToken ct
    )
        where TRequest : class
    {
        try
        {
            var request = MessagePackSerializer.Deserialize<TRequest>(
                payload,
                cancellationToken: ct
            );
            var result = await FileLocks
                .RetryWhileLockedAsync(() => edit(request), EditLockTimeout, ct)
                .ConfigureAwait(false);
            var bytes = MessagePackSerializer.Serialize(result, cancellationToken: ct);
            return new ByteResult.Ok<byte[], string>(bytes);
        }
        catch (Exception ex)
        {
            return ByteResult.Failure(ex.Message);
        }
    }
}
