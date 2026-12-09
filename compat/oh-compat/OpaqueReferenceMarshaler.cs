using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

namespace OpenHood.Compat
{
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
