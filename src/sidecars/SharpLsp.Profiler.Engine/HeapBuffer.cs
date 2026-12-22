// The EventPipe buffer a heap snapshot asks the runtime for. Implements
// [PROFILER-SHARED-LIBRARY-ENGINE-HEAP].
//
// The runtime reports the whole heap in one burst during the collection, about
// 73 bytes of events for each object: roughly what the objects themselves
// occupy. A fixed 1024 MB buffer dropped events on any heap past fourteen
// million objects, which is every long-running language server, and the
// snapshot was refused with nothing to show. The first buffer is therefore the
// target's own memory, and a capture that still drops events is repeated with
// twice the buffer, up to a ceiling. The runtime commits the buffer only as
// events fill it, so a generous size costs a small heap nothing.
namespace SharpLsp.Profiler.Engine;

internal static class HeapBuffer
{
    /// <summary>The smallest first buffer: it holds about fourteen million objects.</summary>
    public const int FloorMB = 1024;

    /// <summary>The largest ceiling, whatever the machine holds.</summary>
    private const int LargestCeilingMB = 16 * 1024;

    /// <summary>The first buffer: the one asked for, else the target's memory, never above the ceiling.</summary>
    public static int First(int? requestedMB, long targetBytes, int ceilingMB)
    {
        var sized = (int)Math.Clamp(targetBytes >> 20, FloorMB, int.MaxValue);
        return Math.Min(requestedMB ?? sized, ceilingMB);
    }

    /// <summary>The buffer to repeat a capture with after one of <paramref name="bufferMB"/> dropped events, or none at the ceiling.</summary>
    public static int? Next(int bufferMB, int ceilingMB)
    {
        return bufferMB >= ceilingMB ? null : (int)Math.Min((long)bufferMB * 2, ceilingMB);
    }

    /// <summary>The ceiling when none is asked for: half the machine's memory, within the floor and the largest ceiling.</summary>
    public static int Ceiling(long machineBytes)
    {
        return (int)Math.Clamp(machineBytes >> 21, FloorMB, LargestCeilingMB);
    }
}

/// <summary>
/// When a heap walk last reported anything, in milliseconds. The walk reports without
/// pause until its collection ends, so one that began and then fell silent lost its end
/// to a full buffer: nothing more arrives until the target next collects on its own.
/// </summary>
internal sealed class WalkClock
{
    /// <summary>One EventPipe block: traffic past this proves the walk began even before a 10 MB SequencePoint flushes TraceEvent.</summary>
    public const long StreamBlockBytes = 64 * 1024;

    private long _last;
    private long _streamBytes;

    public void Touch(long now)
    {
        _ = Interlocked.Exchange(ref _last, now);
    }

    /// <summary>Record raw bytes read from EventPipe, arming the clock once a full block has arrived.</summary>
    public void RecordBytes(long count, long now)
    {
        if (count <= 0)
        {
            return;
        }
        var total = Interlocked.Add(ref _streamBytes, count);
        if (total / StreamBlockBytes > (total - count) / StreamBlockBytes)
        {
            Touch(now);
        }
    }

    /// <summary>Whether the walk began and has reported nothing for longer than <paramref name="quiet"/>.</summary>
    public bool Stalled(long now, TimeSpan quiet)
    {
        var last = Interlocked.Read(ref _last);
        return last != 0 && now - last > (long)quiet.TotalMilliseconds;
    }
}

/// <summary>
/// Observes raw bytes read from an EventPipe stream and reports block-sized progress to a
/// <see cref="WalkClock"/>. EventPipe only emits a SequencePoint every 10 MB, so a burst under
/// 10 MB sits buffered inside TraceEvent without firing any CLR callback until the session stops.
/// </summary>
internal sealed class WalkStream(Stream inner, WalkClock walk, Func<long>? clock = null) : Stream
{
    private readonly Func<long> _clock = clock ?? (() => Environment.TickCount64);

    public override bool CanRead => inner.CanRead;

    public override bool CanSeek => false;

    public override bool CanWrite => false;

    public override long Length => throw new NotSupportedException();

    public override long Position
    {
        get => throw new NotSupportedException();
        set => throw new NotSupportedException();
    }

    public override void Flush()
    {
        inner.Flush();
    }

    public override int Read(byte[] buffer, int offset, int count)
    {
        var read = inner.Read(buffer, offset, count);
        walk.RecordBytes(read, _clock());
        return read;
    }

    public override int Read(Span<byte> buffer)
    {
        var read = inner.Read(buffer);
        walk.RecordBytes(read, _clock());
        return read;
    }

    public override int ReadByte()
    {
        var value = inner.ReadByte();
        if (value >= 0)
        {
            walk.RecordBytes(1, _clock());
        }
        return value;
    }

    public override long Seek(long offset, SeekOrigin origin)
    {
        throw new NotSupportedException();
    }

    public override void SetLength(long value)
    {
        throw new NotSupportedException();
    }

    public override void Write(byte[] buffer, int offset, int count)
    {
        throw new NotSupportedException();
    }
}
