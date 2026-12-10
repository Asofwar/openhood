using System.Collections.Generic;
using OpenHood.Compat.Replacements;

namespace OpenHood.Compat
{
    /// <summary>
    /// Built-in method replacements. Each entry is written from a behaviour spec in
    /// <c>docs/perf/replacements/</c> and checked by differential tests against the
    /// original method of the user's installation.
    /// </summary>
    internal static class ReplacementCatalog
    {
        private const string Gameplay = "Sims3GameplaySystems";
        private const string Parsers = "Sims3.Gameplay.Utilities.ParserFunctions";

        internal static IEnumerable<ReplacementTarget> Builtin()
        {
            yield return new ReplacementTarget("scoring-functions", Gameplay, "Sims3.Gameplay.Autonomy.Autonomy",
                "FindAllScoringFunctions", "System.Void()",
                typeof(ScoringFunctionsReplacement).GetMethod("FindAllScoringFunctions"), false,
                ScoringFunctionsReplacement.MarkerType);
            yield return Entry("parse-float", Gameplay, Parsers, "ParseFloat",
                "System.Single(System.String,System.Single)", typeof(ParserReplacements), true);
            yield return Entry("parse-int", Gameplay, Parsers, "ParseInt",
                "System.Int32(System.String,System.Int32)", typeof(ParserReplacements), true);
            yield return Entry("parse-bool", Gameplay, Parsers, "ParseBool",
                "System.Boolean(System.String)", typeof(ParserReplacements), true);
            yield return Entry("hash64", "SimIFace", "Sims3.SimIFace.ResourceUtils", "HashString64",
                "System.UInt64(System.String)", typeof(ResourceHashReplacement), true);
            yield return Entry("hash32", "SimIFace", "Sims3.SimIFace.ResourceUtils", "HashString32",
                "System.UInt32(System.String)", typeof(ResourceHashReplacement), true);
        }

        private static ReplacementTarget Entry(string id, string assembly, string type, string method, string signature,
            System.Type implementation, bool pure)
        {
            return new ReplacementTarget(id, assembly, type, method, signature, implementation.GetMethod(method), pure);
        }
    }
}
