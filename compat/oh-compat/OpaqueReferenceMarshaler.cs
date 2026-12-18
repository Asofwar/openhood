using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
    /// <summary>
    /// Resolves only the borrowed COM interfaces of Delegate arguments. The
    /// temporary root belongs to this bridge. The interface belongs to the caller.
    /// </summary>
    internal static class DelegateLeaseBridge
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr AcquireSink(uint kind, IntPtr borrowed);
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate void ReleaseSink(uint kind, IntPtr token);

        private static readonly AcquireSink acquire = Acquire;
        private static readonly ReleaseSink release = Release;
        // Delegates whose native entry point was handed to a native slot.
        private static readonly List<Delegate> callable = new List<Delegate>();

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_enable_delegate_tokens_v1", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr acquireSink, IntPtr releaseSink);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(acquire),
                Marshal.GetFunctionPointerForDelegate(release)) != 1)
                throw new InvalidOperationException("Unable to initialize the delegate lease bridge.");
        }

        private static ICustomMarshaler Select(uint kind)
        {
            switch (kind)
            {
                case 0: return OpaqueReferenceMarshaler.GetInstance(string.Empty);
                case 1: return PlacementValidator.GetInstance(string.Empty);
                default: throw new ArgumentOutOfRangeException("kind");
            }
        }

        private static IntPtr Acquire(uint kind, IntPtr borrowed)
        {
            if (borrowed == IntPtr.Zero)
                return IntPtr.Zero;
            try
            {
                var callback = Marshal.GetObjectForIUnknown(borrowed) as Delegate;
                if (callback == null)
                    throw new MarshalDirectiveException("Expected a managed delegate interface.");
                if (kind == 2)
                {
                    // The native slot keeps the entry point without a release.
                    lock (callable)
                    {
                        // A repeated registration must not grow the list.
                        if (!callable.Exists(kept => ReferenceEquals(kept, callback)))
                            callable.Add(callback);
                    }
                    return Marshal.GetFunctionPointerForDelegate(callback);
                }
                return Select(kind).MarshalManagedToNative(callback);
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Could not borrow managed callback. " + error);
                return IntPtr.Zero;
            }
        }

        private static void Release(uint kind, IntPtr token)
        {
            if (kind == 2)
                return;
            try
            {
                Select(kind).CleanUpNativeData(token);
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("Could not release managed callback. " + error);
            }
        }
    }

    /// <summary>Passes bare managed references to local native stubs as opaque handles.</summary>
    public sealed class OpaqueReferenceMarshaler : ICustomMarshaler
    {
        private static readonly OpaqueReferenceMarshaler instance = new OpaqueReferenceMarshaler();
        private readonly object sync = new object();
        private readonly Dictionary<IntPtr, Handle> handles = new Dictionary<IntPtr, Handle>();
        private long nextToken;

        private OpaqueReferenceMarshaler()
        {
        }

        public static ICustomMarshaler GetInstance(string cookie)
        {
            return instance;
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            return Register(value, false);
        }

        internal static IntPtr TransferResult(object value)
        {
            return instance.Register(value, true);
        }

        private IntPtr Register(object value, bool consumeOnRead)
        {
            if (value == null)
                return IntPtr.Zero;
            lock (sync)
            {
                // A later cleanup of a consumed result must never release a newer handle.
                var pointer = new IntPtr(checked(++nextToken));
                GCHandle handle = GCHandle.Alloc(value);
                try
                {
                    handles.Add(pointer, new Handle(handle, consumeOnRead));
                    return pointer;
                }
                catch
                {
                    handle.Free();
                    throw;
                }
            }
        }

        public object MarshalNativeToManaged(IntPtr pointer)
        {
            lock (sync)
            {
                Handle handle;
                if (!handles.TryGetValue(pointer, out handle))
                    return null;

                object value = handle.Reference.Target;
                if (handle.ConsumeOnRead)
                    Release(pointer, handle);
                return value;
            }
        }

        public void CleanUpNativeData(IntPtr pointer)
        {
            lock (sync)
            {
                Handle handle;
                if (handles.TryGetValue(pointer, out handle))
                    Release(pointer, handle);
            }
        }

        private void Release(IntPtr pointer, Handle handle)
        {
            handles.Remove(pointer);
            handle.Reference.Free();
        }

        public void CleanUpManagedData(object value)
        {
        }

        public int GetNativeDataSize()
        {
            return IntPtr.Size;
        }

        private struct Handle
        {
            internal readonly GCHandle Reference;
            internal readonly bool ConsumeOnRead;

            internal Handle(GCHandle reference, bool consumeOnRead)
            {
                Reference = reference;
                ConsumeOnRead = consumeOnRead;
            }
        }
    }
}
