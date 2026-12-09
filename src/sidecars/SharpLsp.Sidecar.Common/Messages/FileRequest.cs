using MessagePack;

namespace SharpLsp.Sidecar.Common.Messages;

/// <summary>A whole-document request matching the host's one-element MessagePack array.</summary>
/// <param name="FilePath">Absolute source path on the sidecar's machine.</param>
[MessagePackObject]
public sealed partial record FileRequest([property: Key(0)] string FilePath);
