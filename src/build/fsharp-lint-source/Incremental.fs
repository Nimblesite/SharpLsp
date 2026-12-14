/// Structured fingerprints preserve timestamps on a verified no-op build.
/// Implements [DIAG-CATEGORIES-ANALYZER].
module LintSourceBuild.Incremental

open System
open System.IO
open System.Security.Cryptography
open System.Text
open System.Text.Json
open LintSourceBuild.Archive
open LintSourceBuild.SourcePaths

type Fingerprint =
    { ToolVersion: string; ToolIdentity: string; ArchiveSha256: string
      Revision: string; TargetRelative: string; TargetSha256: string
      RuleStateSha256: string; RecordSpreadSha256: string }

let private options = JsonSerializerOptions(PropertyNamingPolicy = JsonNamingPolicy.CamelCase)

let recordSpreadDigest root : Result<string, PrepError> =
    recordSpreadPaths root
    |> List.fold
        (fun acc path ->
            acc |> Result.bind (fun parts -> sha256File path |> Result.map (fun h -> h :: parts)))
        (Ok [])
    |> Result.map (fun hashes ->
        let joined = hashes |> List.rev |> String.concat "\n"
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes joined)).ToLowerInvariant())

let write root (fingerprint: Fingerprint) =
    try
        File.WriteAllBytes(fingerprintPath root, JsonSerializer.SerializeToUtf8Bytes(fingerprint, options))
        Ok ()
    with error -> Error(err "fingerprint-write-failed" (error.GetType().Name))

/// Read JSON through the parser, including ordinary compact JSON and escaped values.
let private field name (root: JsonElement) =
    match root.TryGetProperty(name: string) with
    | true, value when value.ValueKind = JsonValueKind.String -> value.GetString() |> Option.ofObj
    | _ -> None

let private matches root archiveSha (document: JsonDocument) =
    let value name = field name document.RootElement
    value "toolVersion" = Some ToolVersion
    && value "toolIdentity" = Some(toolIdentity ())
    && value "archiveSha256" = Some archiveSha
    && value "revision" = Some PinnedRevision
    && value "targetRelative" = Some(sourceRelative ())
    && File.Exists(sourcePath root)
    && File.Exists(ruleStatePath root)
    && List.forall File.Exists (recordSpreadPaths root)

let isUpToDate root archiveSha =
    try
        if not (File.Exists(fingerprintPath root)) then Ok false
        else
            use document = JsonDocument.Parse(File.ReadAllBytes(fingerprintPath root))
            if not (matches root archiveSha document) then Ok false
            else
                sha256File (sourcePath root)
                |> Result.bind (fun hash ->
                    sha256File (ruleStatePath root)
                    |> Result.bind (fun stateHash ->
                        recordSpreadDigest root
                        |> Result.map (fun spreadHash ->
                            field "targetSha256" document.RootElement = Some hash
                            && field "ruleStateSha256" document.RootElement = Some stateHash
                            && field "recordSpreadSha256" document.RootElement = Some spreadHash)))
    with _ -> Ok false

let build archiveSha relative targetSha stateSha spreadSha =
    { ToolVersion = ToolVersion; ToolIdentity = toolIdentity (); ArchiveSha256 = archiveSha
      Revision = PinnedRevision; TargetRelative = relative; TargetSha256 = targetSha
      RuleStateSha256 = stateSha; RecordSpreadSha256 = spreadSha }
