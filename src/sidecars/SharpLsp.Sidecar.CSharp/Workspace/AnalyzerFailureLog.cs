using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Diagnostics;
using Serilog;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>The failures of one reference, recorded for the reference's lifetime.</summary>
internal sealed class AnalyzerFailureLog
{
    private readonly Lock _gate = new();
    private readonly List<AnalyzerLoadFailure> _failures = [];
    private readonly string _path;

    public AnalyzerFailureLog(AnalyzerFileReference reference)
    {
        _path = reference.FullPath ?? "";
        reference.AnalyzerLoadFailed += (_, args) => Record(args);
    }

    public static ImmutableArray<DiagnosticAnalyzer> Load(
        AnalyzerFileReference file,
        string language
    )
    {
        return file.GetAnalyzers(language);
    }

    public ImmutableArray<AnalyzerLoadFailure> Force(AnalyzerFileReference file)
    {
        _ = file.GetAnalyzers(LanguageNames.CSharp);
        lock (_gate)
        {
            return [.. _failures];
        }
    }

    private void Record(AnalyzerLoadFailureEventArgs args)
    {
        if (args.ErrorCode is AnalyzerLoadFailureEventArgs.FailureErrorCode.None)
        {
            return;
        }
        var failure = ToFailure(args);
        Warn(failure);
        lock (_gate)
        {
            AddUnseen(failure);
        }
    }

    private void AddUnseen(AnalyzerLoadFailure failure)
    {
        if (
            !_failures.Exists(recorded =>
                recorded.Code == failure.Code && recorded.Message == failure.Message
            )
        )
        {
            _failures.Add(failure);
        }
    }

    private AnalyzerLoadFailure ToFailure(AnalyzerLoadFailureEventArgs args)
    {
        return
            args.ErrorCode == AnalyzerLoadFailureEventArgs.FailureErrorCode.ReferencesNewerCompiler
            ? NewerCompilerFailure(args)
            : UnloadableFailure(args);
    }

    private AnalyzerLoadFailure NewerCompilerFailure(AnalyzerLoadFailureEventArgs args)
    {
        var message =
            $"Analyzer assembly '{_path}' references compiler version '{args.ReferencedCompilerVersion}', newer than the running compiler version '{RunningCompilerVersion()}'; its analyzer diagnostics were not run.";
        return new AnalyzerLoadFailure(
            _path,
            AnalyzerLoadMonitor.NewerCompilerCode,
            args.ErrorCode.ToString(),
            message,
            args.ReferencedCompilerVersion
        );
    }

    private AnalyzerLoadFailure UnloadableFailure(AnalyzerLoadFailureEventArgs args)
    {
        var reason = args.Message is { Length: > 0 }
            ? args.Message
            : args.Exception?.Message ?? args.ErrorCode.ToString();
        var message =
            $"Analyzer assembly '{_path}' could not be loaded ({args.ErrorCode}): {reason} Its analyzer diagnostics were not run.";
        return new AnalyzerLoadFailure(
            _path,
            AnalyzerLoadMonitor.UnloadableAnalyzerCode,
            args.ErrorCode.ToString(),
            message,
            null
        );
    }

    private static void Warn(AnalyzerLoadFailure failure)
    {
        if (failure.ReferencedCompilerVersion is { } referenced)
        {
            Log.Warning(
                "Analyzer reference {AnalyzerPath} references compiler {ReferencedCompilerVersion}, newer than the running compiler {RunningCompilerVersion}; its analyzer diagnostics are unavailable",
                failure.AnalyzerPath,
                referenced,
                RunningCompilerVersion()
            );
        }
        else
        {
            Log.Warning(
                "Analyzer reference {AnalyzerPath} failed to load ({FailureKind}); its analyzer diagnostics are unavailable: {Reason}",
                failure.AnalyzerPath,
                failure.Kind,
                failure.Message
            );
        }
    }

    private static Version RunningCompilerVersion()
    {
        return typeof(Compilation).Assembly.GetName().Version ?? new Version();
    }
}
