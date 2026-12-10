using System.Collections.Generic;

namespace OpenHood.Compat
{
    /// <summary>
    /// Built-in method replacements. Each entry is written from a behaviour spec in
    /// <c>docs/perf/replacements/</c> and checked by differential tests against the
    /// original method of the user's installation.
    /// </summary>
    internal static class ReplacementCatalog
    {
        internal static IEnumerable<ReplacementTarget> Builtin()
        {
            yield break;
        }
    }
}
