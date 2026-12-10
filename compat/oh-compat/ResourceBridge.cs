using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Xml;

namespace OpenHood.Compat
{
    /// <summary>Parses installed XML bytes for the managed Simulator facade.</summary>
    internal static class ResourceBridge
    {
        private const int MaxXmlBytes = 64 * 1024 * 1024;
        private static readonly XmlParser parser = Parse;
        private static Exception firstFailure;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr XmlParser(IntPtr data, UIntPtr length);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_xml_enable", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(parser)) != 1)
                throw new InvalidOperationException("Unable to initialize the installed XML resource bridge.");
        }

        internal static void CheckFailures()
        {
            Exception error = Volatile.Read(ref firstFailure);
            if (error != null)
                throw new InvalidOperationException("Unable to parse an installed XML resource: " + error.GetType().FullName);
        }

        private static IntPtr Parse(IntPtr data, UIntPtr length)
        {
            try
            {
                ulong size = length.ToUInt64();
                if (data == IntPtr.Zero || size == 0 || size > MaxXmlBytes)
                    throw new ArgumentException("Invalid XML resource payload.");

                var bytes = new byte[(int)size];
                Marshal.Copy(data, bytes, 0, bytes.Length);
                var settings = new XmlReaderSettings
                {
                    DtdProcessing = DtdProcessing.Prohibit,
                    XmlResolver = null,
                    MaxCharactersInDocument = MaxXmlBytes
                };
                var document = new XmlDocument { XmlResolver = null };
                using (var stream = new MemoryStream(bytes, false))
                using (var reader = XmlReader.Create(stream, settings))
                    document.Load(reader);
                return OpaqueReferenceMarshaler.TransferResult(document);
            }
            catch (Exception error)
            {
                Interlocked.CompareExchange(ref firstFailure, error, null);
                return IntPtr.Zero;
            }
        }
    }
}
