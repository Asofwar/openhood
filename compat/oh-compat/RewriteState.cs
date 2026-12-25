using System;
using System.IO;
using System.Linq;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>
    /// What rewriting leaves in memory beside the images. The host keeps it with the rewritten images
    /// and brings it back when it loads them without another rewrite.
    /// </summary>
    public static class RewriteState
    {
        /// <summary>
        /// Lists the framework files that signatures may be resolved against, one per line with
        /// size and time. A changed framework must not meet images that were rewritten for another.
        /// </summary>
        public static byte[] Framework()
        {
            var text = new StringBuilder();
            string root = Path.GetDirectoryName(typeof(object).Assembly.Location);
            foreach (string directory in new[] { root, Path.Combine(root, "Facades") })
            {
                if (!Directory.Exists(directory))
                    continue;
                foreach (var file in new DirectoryInfo(directory).GetFiles("*.dll")
                    .OrderBy(file => file.FullName, StringComparer.Ordinal))
                    text.Append(file.FullName).Append('\t').Append(file.Length).Append('\t')
                        .Append(file.LastWriteTimeUtc.Ticks).Append('\n');
            }
            return Encoding.UTF8.GetBytes(text.ToString());
        }

        /// <summary>
        /// The state after the last rewrite. Empty when an image could not be read: every start
        /// names such a mod, so its images are not kept.
        /// </summary>
        public static byte[] Export()
        {
            return AssemblyRewriter.WithDependencies(resolver =>
            {
                if (AssemblyRewriter.HasUnread)
                    return new byte[0];
                using (var output = new MemoryStream())
                {
                    using (var writer = new BinaryWriter(output))
                        TaskFrameCapture.WriteState(writer);
                    return output.ToArray();
                }
            });
        }

        /// <summary>
        /// Brings back an exported state before any image is rewritten. Returns false and changes
        /// nothing when it cannot be read.
        /// </summary>
        public static bool Import(byte[] state)
        {
            if (state == null)
                throw new ArgumentNullException("state");
            return AssemblyRewriter.WithDependencies(resolver =>
            {
                try
                {
                    using (var reader = new BinaryReader(new MemoryStream(state, false)))
                        return TaskFrameCapture.TryReadState(reader);
                }
                catch (Exception error)
                {
                    if (error is IOException || error is FormatException || error is OverflowException)
                        return false;
                    throw;
                }
            });
        }

        /// <summary>Keeps an original image for saved task stacks without preparing it for a rewrite.</summary>
        public static bool RegisterOriginal(byte[] image)
        {
            SavedTaskLayout.Register(image);
            return true;
        }
    }
}
