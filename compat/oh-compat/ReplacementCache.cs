using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>
    /// Local cache of rewritten images, so that later starts skip the Cecil read and write
    /// of large game assemblies. Like the AOT cache it stays on the user's computer. The key
    /// covers the input image, this compatibility assembly, the configured ids and the first
    /// free gate slot, because slot numbers are compiled into the dispatchers.
    /// <c>OPENHOOD_REPLACEMENT_CACHE</c> selects the directory; <c>off</c> disables it.
    /// The default is <c>%LOCALAPPDATA%\openhood\replacements</c>.
    /// </summary>
    internal sealed class ReplacementCache
    {
        private const string Magic = "openhood-replacement-cache 1";
        private readonly string directory;
        private readonly string context;

        private ReplacementCache(string directory, string context)
        {
            this.directory = directory;
            this.context = context;
        }

        internal static ReplacementCache Open(IEnumerable<string> configured, int firstSlot)
        {
            string directory = Environment.GetEnvironmentVariable("OPENHOOD_REPLACEMENT_CACHE");
            if (directory == "off")
                return null;
            if (string.IsNullOrEmpty(directory))
            {
                string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
                if (string.IsNullOrEmpty(local))
                    return null;
                directory = Path.Combine(Path.Combine(local, "openhood"), "replacements");
            }
            var ids = new List<string>(configured);
            ids.Sort(StringComparer.Ordinal);
            string context = typeof(ReplacementCache).Module.ModuleVersionId.ToString("N") + "|" + firstSlot + "|"
                + string.Join(",", ids.ToArray());
            return new ReplacementCache(directory, context);
        }

        internal byte[] TryLoad(byte[] image, List<ReplacementTarget> registry, out ReplacementTarget[] targets)
        {
            targets = null;
            string path = PathFor(image);
            try
            {
                if (!File.Exists(path))
                    return null;
                using (var reader = new BinaryReader(File.OpenRead(path)))
                {
                    if (reader.ReadString() != Magic || reader.ReadString() != context)
                        return null;
                    int count = reader.ReadInt32();
                    var found = new ReplacementTarget[count];
                    for (int index = 0; index < count; index++)
                    {
                        string id = reader.ReadString();
                        found[index] = registry.Find(target => target.Id == id);
                        if (found[index] == null)
                            return null;
                    }
                    int length = reader.ReadInt32();
                    var bytes = reader.ReadBytes(length);
                    if (bytes.Length != length || reader.BaseStream.Position != reader.BaseStream.Length)
                        return null;
                    targets = found;
                    return bytes;
                }
            }
            catch (IOException)
            {
                return null;
            }
            catch (UnauthorizedAccessException)
            {
                return null;
            }
        }

        internal void Store(byte[] image, List<string> ids, byte[] rewritten)
        {
            string path = PathFor(image);
            string temporary = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
            try
            {
                Directory.CreateDirectory(directory);
                using (var writer = new BinaryWriter(File.Create(temporary)))
                {
                    writer.Write(Magic);
                    writer.Write(context);
                    writer.Write(ids.Count);
                    foreach (var id in ids)
                        writer.Write(id);
                    writer.Write(rewritten.Length);
                    writer.Write(rewritten);
                }
                if (File.Exists(path))
                    File.Delete(path);
                File.Move(temporary, path);
            }
            catch (IOException)
            {
                TryDelete(temporary);
            }
            catch (UnauthorizedAccessException)
            {
                TryDelete(temporary);
            }
        }

        private string PathFor(byte[] image)
        {
            using (var sha = SHA256.Create())
            {
                var key = sha.ComputeHash(Combine(sha.ComputeHash(image), Encoding.UTF8.GetBytes(context)));
                return Path.Combine(directory, Hex(key, 20) + ".img");
            }
        }

        private static byte[] Combine(byte[] first, byte[] second)
        {
            var combined = new byte[first.Length + second.Length];
            Buffer.BlockCopy(first, 0, combined, 0, first.Length);
            Buffer.BlockCopy(second, 0, combined, first.Length, second.Length);
            return combined;
        }

        private static string Hex(byte[] bytes, int count)
        {
            var text = new StringBuilder(count * 2);
            for (int index = 0; index < count; index++)
                text.Append(bytes[index].ToString("x2"));
            return text.ToString();
        }

        private static void TryDelete(string path)
        {
            try
            {
                File.Delete(path);
            }
            catch (IOException)
            {
            }
            catch (UnauthorizedAccessException)
            {
            }
        }
    }
}
