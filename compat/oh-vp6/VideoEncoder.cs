// Windows VFW is a process-local API. Installed 32-bit compressors must be
// opened by a 32-bit client, even when the renderer itself is 64-bit.
using System;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

[assembly: DefaultDllImportSearchPaths(DllImportSearchPath.System32)]

namespace OpenHood.Video
{
    internal static class VideoEncoder
    {
        private const int CompressMode = 1;
        private const int CompressGetFormat = 0x404;
        private const int CompressGetSize = 0x405;
        private const int CompressQuery = 0x406;
        private const int CompressBegin = 0x407;
        private const int CompressEnd = 0x409;
        private const int CompressFramesInfo = 0x446;
        private const int KeyFrame = 1;
        private const int BitmapHeaderSize = 40;
        private const int MaximumPacket = 64 * 1024 * 1024;

        [DllImport("msvfw32.dll", ExactSpelling = true)]
        private static extern IntPtr ICOpen(int type, int handler, int mode);

        [DllImport("msvfw32.dll", ExactSpelling = true)]
        private static extern IntPtr ICOpenFunction(int type, int handler, int mode, IntPtr driverProc);

        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern IntPtr LoadLibraryExW(string name, IntPtr file, uint flags);

        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Ansi)]
        private static extern IntPtr GetProcAddress(IntPtr module, string name);

        [DllImport("kernel32.dll", ExactSpelling = true)]
        private static extern bool FreeLibrary(IntPtr module);

        [DllImport("msvfw32.dll", ExactSpelling = true)]
        private static extern int ICClose(IntPtr handle);

        [DllImport("msvfw32.dll", ExactSpelling = true)]
        private static extern int ICSendMessage(IntPtr handle, int message, IntPtr first, IntPtr second);

        [DllImport("msvfw32.dll", ExactSpelling = true)]
        private static extern int ICCompress(
            IntPtr handle, int options, IntPtr outputHeader, [Out] byte[] output,
            IntPtr inputHeader, [In] byte[] input, out int chunk, out int flags,
            int index, int targetBytes, int quality, IntPtr previousHeader, IntPtr previous);

        // Pin the format headers for the whole sequence. VFW may retain these
        // pointers after ICM_COMPRESS_FRAMES_INFO or ICM_COMPRESS_BEGIN.
        private sealed class Header : IDisposable
        {
            private GCHandle handle;
            public Header(int size)
            {
                handle = GCHandle.Alloc(new byte[size], GCHandleType.Pinned);
            }
            public IntPtr Pointer { get { return handle.AddrOfPinnedObject(); } }
            public int this[int offset]
            {
                get { return Marshal.ReadInt32(Pointer, offset); }
                set { Marshal.WriteInt32(Pointer, offset, value); }
            }
            public void Dispose()
            {
                if (handle.IsAllocated)
                    handle.Free();
            }
        }

        private static int FourCC(string name)
        {
            return BitConverter.ToInt32(Encoding.ASCII.GetBytes(name), 0);
        }

        private static int Number(string value)
        {
            return Int32.Parse(value, NumberStyles.None, CultureInfo.InvariantCulture);
        }

        private static int Main(string[] args)
        {
            if (IntPtr.Size != 4 || Environment.OSVersion.Platform != PlatformID.Win32NT || args.Length != 4)
                return 2;
            try
            {
                int width = Number(args[0]), height = Number(args[1]);
                int rate = Number(args[2]), bytesPerSecond = Number(args[3]);
                if (width < 16 || width > 4080 || width % 16 != 0
                    || height < 16 || height > 4080 || height % 16 != 0
                    || rate < 1000 || rate > 240000)
                    return 2;
                using (var input = new Header(BitmapHeaderSize))
                {
                    input[0] = BitmapHeaderSize;
                    input[4] = width;
                    input[8] = height;
                    input[12] = 1 | (24 << 16);
                    input[20] = checked(width * height * 3);
                    if (TryDriver(input, rate, bytesPerSecond, IntPtr.Zero))
                        return 0;
                    // Some Windows installations expose the system VFW driver
                    // without a FourCC registration. VFW accepts DriverProc
                    // directly. Search only the process's system directory.
                    const uint SearchSystem32 = 0x800;
                    var module = LoadLibraryExW("vp6vfw.dll", IntPtr.Zero, SearchSystem32);
                    if (module != IntPtr.Zero)
                    {
                        try
                        {
                            var proc = GetProcAddress(module, "DriverProc");
                            if (proc != IntPtr.Zero && TryDriver(input, rate, bytesPerSecond, proc))
                                return 0;
                        }
                        finally
                        {
                            FreeLibrary(module);
                        }
                    }
                }
                Console.Error.WriteLine("No compatible x86 VFW VP6 compressor.");
                return 3;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("VP6 compression failed. " + error.Message);
                return 4;
            }
        }

        private static bool TryDriver(Header input, int rate, int bytesPerSecond, IntPtr proc)
        {
            foreach (string name in new[] { "VP60", "VP61", "VP62" })
            {
                var codec = proc == IntPtr.Zero
                    ? ICOpen(FourCC("vidc"), FourCC(name), CompressMode)
                    : ICOpenFunction(FourCC("vidc"), FourCC(name), CompressMode, proc);
                if (codec == IntPtr.Zero)
                    continue;
                try
                {
                    if (Open(codec, input, rate, bytesPerSecond))
                        return true;
                }
                finally
                {
                    ICClose(codec);
                }
            }
            return false;
        }

        private static bool Open(IntPtr codec, Header input, int rate, int bytesPerSecond)
        {
            int size = ICSendMessage(codec, CompressGetFormat, input.Pointer, IntPtr.Zero);
            if (size < BitmapHeaderSize || size > 1024 * 1024)
                return false;
            using (var output = new Header(size))
            using (var sequence = new Header(64))
            {
                if (ICSendMessage(codec, CompressGetFormat, input.Pointer, output.Pointer) != 0
                    || ICSendMessage(codec, CompressQuery, input.Pointer, output.Pointer) != 0)
                    return false;
                int handler = output[16];
                if ((handler != FourCC("VP60") && handler != FourCC("VP61") && handler != FourCC("VP62"))
                    || output[4] != input[4] || output[8] != input[8])
                    return false;

                // ICCOMPRESSFRAMES on x86. No callbacks or user interface.
                sequence[4] = output.Pointer.ToInt32();
                sequence[12] = input.Pointer.ToInt32();
                sequence[24] = Int32.MaxValue;
                sequence[28] = -1;
                sequence[32] = bytesPerSecond;
                sequence[36] = 1;
                sequence[40] = rate;
                sequence[44] = 1000;
                // An older driver can decline this optional rate hint.
                ICSendMessage(codec, CompressFramesInfo, sequence.Pointer, new IntPtr(64));
                int capacity = ICSendMessage(codec, CompressGetSize, input.Pointer, output.Pointer);
                if (capacity <= 0 || capacity > MaximumPacket
                    || ICSendMessage(codec, CompressBegin, input.Pointer, output.Pointer) != 0)
                    return false;
                try
                {
                    int target = (int)((long)bytesPerSecond * 1000 / rate);
                    Encode(codec, input, output, handler, capacity, target);
                }
                finally
                {
                    ICSendMessage(codec, CompressEnd, IntPtr.Zero, IntPtr.Zero);
                }
                return true;
            }
        }

        private static bool ReadFrame(Stream source, byte[] frame)
        {
            int offset = 0;
            while (offset < frame.Length)
            {
                int count = source.Read(frame, offset, frame.Length - offset);
                if (count == 0)
                {
                    if (offset == 0)
                        return false;
                    throw new EndOfStreamException("Incomplete source frame.");
                }
                offset += count;
            }
            return true;
        }

        private static void Encode(IntPtr codec, Header input, Header output,
            int handler, int capacity, int target)
        {
            var frame = new byte[input[20]];
            var packet = new byte[capacity];
            using (var source = Console.OpenStandardInput())
            using (var sink = new BinaryWriter(Console.OpenStandardOutput()))
            {
                sink.Write(handler);
                sink.Flush();
                int index = 0;
                while (ReadFrame(source, frame))
                {
                    int chunk, flags;
                    output[20] = packet.Length;
                    int result = ICCompress(codec, KeyFrame, output.Pointer, packet, input.Pointer,
                        frame, out chunk, out flags, index++, target, -1, IntPtr.Zero, IntPtr.Zero);
                    int size = output[20];
                    // Independent frames can be duplicated to maintain wall-clock timing.
                    if (result != 0 || size < 4 || size > packet.Length || (packet[0] & 0x80) != 0)
                        throw new InvalidDataException("The driver did not produce a VP6 key frame.");
                    sink.Write(size);
                    sink.Write(packet, 0, size);
                    sink.Flush();
                }
            }
        }
    }
}
