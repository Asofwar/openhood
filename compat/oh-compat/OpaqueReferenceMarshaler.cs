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
        private readonly Dictionary<IntPtr, GCHandle> handles = new Dictionary<IntPtr, GCHandle>();

        private OpaqueReferenceMarshaler()
        {
        }

        public static ICustomMarshaler GetInstance(string cookie)
        {
            return instance;
        }

        public IntPtr MarshalManagedToNative(object value)
        {
            if (value == null)
                return IntPtr.Zero;
            lock (sync)
            {
                GCHandle handle = GCHandle.Alloc(value);
                try
                {
                    IntPtr pointer = GCHandle.ToIntPtr(handle);
                    handles.Add(pointer, handle);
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
                GCHandle handle;
                return handles.TryGetValue(pointer, out handle) ? handle.Target : null;
            }
        }

        public void CleanUpNativeData(IntPtr pointer)
        {
            lock (sync)
            {
                GCHandle handle;
                if (handles.TryGetValue(pointer, out handle))
                {
                    handles.Remove(pointer);
                    handle.Free();
                }
            }
        }

        public void CleanUpManagedData(object value)
        {
        }

        public int GetNativeDataSize()
        {
            return IntPtr.Size;
        }
    }
}
