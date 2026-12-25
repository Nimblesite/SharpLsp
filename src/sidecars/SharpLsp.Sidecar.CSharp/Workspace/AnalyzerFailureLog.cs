using System.Collections.Immutable;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.Diagnostics;
using Serilog;
using FailureErrorCode = Microsoft.CodeAnalysis.Diagnostics.AnalyzerLoadFailureEventArgs.FailureErrorCode;

namespace SharpLsp.Sidecar.CSharp.Workspace;

/// <summary>The failures of one reference, recorded for the reference's lifetime.</summary>
internal sealed class AnalyzerFailureLog
{
    private readonly Lock _gate = new();
    private readonly List<AnalyzerLoadFailure> _failures = [];
    private readonly string _path;
    private readonly Lazy<bool> _lostGenerators;

    public AnalyzerFailureLog(AnalyzerFileReference reference)
    {
        _path = reference.FullPath ?? "";
        reference.AnalyzerLoadFailed += (_, args) => Record(args);
        _lostGenerators = new Lazy<bool>(() => LosesGenerators(reference));
    }

    /// <summary>
    /// Whether the reference's source generators need a newer compiler than the one
    /// running, so the code they write is missing from every compilation of its project.
    /// It is the one load failure the command-line build, with its own compiler, does
    /// not share.
    /// </summary>
    public bool LostGenerators => _lostGenerators.Value;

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
        var lost = LostGenerators;
        lock (_gate)
        {
            return [.. _failures.Select(failure => lost ? failure.LosingGenerators() : failure)];
        }
    }

    /// <summary>
    /// Load the generators through a reference of this log's own. Roslyn raises a load
    /// failure once, to whoever listens at that moment, and the workspace loads a
    /// project's generators for its first compilation, before anything asks for
    /// diagnostics. A fresh reference over the same loader raises the failure again,
    /// and only a generator can raise it there.
    /// </summary>
    private bool LosesGenerators(AnalyzerFileReference reference)
    {
        if (_path.Length == 0)
        {
            return false;
        }
        var own = new AnalyzerFileReference(_path, reference.AssemblyLoader);
        var lost = false;
        own.AnalyzerLoadFailed += (_, args) =>
        {
            Record(args);
            lost |= args.ErrorCode is FailureErrorCode.ReferencesNewerCompiler;
        };
        _ = own.GetGenerators(LanguageNames.CSharp);
        return lost;
    }

    private void Record(AnalyzerLoadFailureEventArgs args)
    {
        if (args.ErrorCode is FailureErrorCode.None)
        {
            return;
        }
        var failure = ToFailure(args);
        if (AddUnseen(failure))
        {
            Warn(failure);
        }
    }

    /// <summary>Record the failure unless it is already there: analyzers and generators raise the same one.</summary>
    private bool AddUnseen(AnalyzerLoadFailure failure)
    {
        lock (_gate)
        {
            var seen = _failures.Exists(recorded =>
                recorded.Code == failure.Code && recorded.Message == failure.Message
            );
            if (!seen)
            {
                _failures.Add(failure);
            }
            return !seen;
        }
    }

    private AnalyzerLoadFailure ToFailure(AnalyzerLoadFailureEventArgs args)
    {
        return args.ErrorCode == FailureErrorCode.ReferencesNewerCompiler
            ? NewerCompilerFailure(args)
            : UnloadableFailure(args);
    }

    private AnalyzerLoadFailure NewerCompilerFailure(AnalyzerLoadFailureEventArgs args)
    {
        var message =
            $"Analyzer assembly '{_path}' references compiler version '{args.ReferencedCompilerVersion}', newer than the running compiler version '{RunningCompilerVersion()}'; its analyzers and source generators were not run.";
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
            $"Analyzer assembly '{_path}' could not be loaded ({args.ErrorCode}): {reason} Its analyzers and source generators were not run.";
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
                "Analyzer reference {AnalyzerPath} references compiler {ReferencedCompilerVersion}, newer than the running compiler {RunningCompilerVersion}; its analyzers and source generators are unavailable",
                failure.AnalyzerPath,
                referenced,
                RunningCompilerVersion()
            );
        }
        else
        {
            Log.Warning(
                "Analyzer reference {AnalyzerPath} failed to load ({FailureKind}); its analyzers and source generators are unavailable: {Reason}",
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
