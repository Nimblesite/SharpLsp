using System.Collections.Immutable;

namespace SharpLsp.Sidecar.Common;

/// <summary>
/// The one mutable cell of a sidecar: a value whose changes are announced. Every piece of
/// state is a signal inside the sidecar's root (<see cref="SidecarState"/>), never a static.
/// Implements [SHARPLSP-ARCHITECTURE-STATE].
/// </summary>
/// <typeparam name="T">The value held: immutable, so a reader keeps what it read.</typeparam>
/// <param name="initial">The value before the first change.</param>
public sealed class Signal<T>(T initial)
{
    private readonly Lock _gate = new();
    private T _value = initial;
    private ImmutableArray<Action<T>> _observers = [];

    /// <summary>The current value; setting it announces the new one.</summary>
    public T Value
    {
        get
        {
            lock (_gate)
            {
                return _value;
            }
        }
        set => Update(_ => value);
    }

    /// <summary>
    /// Replace the value with what <paramref name="change"/> makes of it, as one step, then
    /// announce it outside the lock. Returns the new value.
    /// </summary>
    public T Update(Func<T, T> change)
    {
        ImmutableArray<Action<T>> observers;
        T changed;
        lock (_gate)
        {
            changed = _value = change(_value);
            observers = _observers;
        }
        foreach (var observer in observers)
        {
            observer(changed);
        }
        return changed;
    }

    /// <summary>Call <paramref name="observer"/> with each later value until disposed.</summary>
    public IDisposable Subscribe(Action<T> observer)
    {
        lock (_gate)
        {
            _observers = _observers.Add(observer);
        }
        return new Subscription(() => Unsubscribe(observer));
    }

    private void Unsubscribe(Action<T> observer)
    {
        lock (_gate)
        {
            _observers = _observers.Remove(observer);
        }
    }

    private sealed class Subscription(Action end) : IDisposable
    {
        public void Dispose()
        {
            end();
        }
    }
}
