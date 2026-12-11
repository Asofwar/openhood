using System;
using System.Collections;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Reflection;
using System.Text;

namespace OpenHood.Compat.Replacements
{
    /// <summary>
    /// Builds the autonomy scoring function registry without creating attribute objects.
    /// Spec: docs/perf/replacements/Autonomy.FindAllScoringFunctions.md.
    /// </summary>
    public static class ScoringFunctionsReplacement
    {
        internal const string AutonomyType = "Sims3.Gameplay.Autonomy.Autonomy";
        internal const string RegistryField = "sScoringFunctions";
        private const string TunableType = "Sims3.SimIFace.TunableAttribute";
        /// <summary>Attribute that marks scoring functions; the host indexes it from metadata.</summary>
        public const string MarkerType = "Sims3.Gameplay.Autonomy.ScoringFunctionAttribute";
        private const string DelegateType = "Sims3.Gameplay.Autonomy.ScoringFunctionDelegate";
        private const BindingFlags StaticMethods = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

        /// <summary>
        /// Adds every static method marked as a scoring function, in assemblies marked tunable,
        /// to the registry by short method name. A later method with the same name wins. A
        /// method whose signature does not fit the delegate is registered as null.
        /// </summary>
        public static void FindAllScoringFunctions()
        {
            int indexed = 0, enumerated = 0;
            try
            {
                Search(ref indexed, ref enumerated);
            }
            finally
            {
                lastRun = "indexed=" + indexed + "\tenumerated=" + enumerated;
            }
        }

        private static string lastRun = "not run";

        /// <summary>
        /// How the last call found its methods: assemblies resolved from the metadata index and
        /// assemblies enumerated through reflection (no index, or an index that did not match).
        /// </summary>
        public static string LastRun
        {
            get { return lastRun; }
        }

        private static void Search(ref int indexed, ref int enumerated)
        {
            var assemblies = AppDomain.CurrentDomain.GetAssemblies();
            var tunable = FindType(assemblies, TunableType);
            var marker = FindType(assemblies, MarkerType);
            var signature = FindType(assemblies, DelegateType);
            var registry = Registry(assemblies);

            foreach (var assembly in assemblies)
            {
                if (!assembly.IsDefined(tunable, true))
                    continue;
                int[] tokens;
                if (MarkedMethods.TryGet(MarkerType, assembly.GetName().Name, out tokens)
                    && AddIndexed(assembly, tokens, marker, signature, registry))
                {
                    indexed++;
                    continue;
                }
                enumerated++;
                Type[] types;
                try
                {
                    types = assembly.GetTypes();
                }
                catch
                {
                    string name = assembly.FullName;
                    int comma = name.IndexOf(',');
                    throw new ApplicationException("FindAllScoringFunctions: GetTypes failed for '"
                        + (comma < 0 ? name : name.Substring(0, comma))
                        + "' - this assembly may be dependent on another that was not loaded");
                }
                foreach (var type in types)
                    foreach (var method in type.GetMethods(StaticMethods))
                        if (method.IsDefined(marker, true))
                            Add(registry, signature, method);
            }
        }

        // Metadata lists methods in TypeDef order with each type's methods contiguous, which is
        // the order of GetTypes followed by GetMethods, so "last name wins" is preserved.
        // Every listed token must resolve to a method carrying the marker; otherwise the index
        // does not describe the loaded image and the caller falls back to enumeration.
        private static bool AddIndexed(Assembly assembly, int[] tokens, Type marker, Type signature, IDictionary registry)
        {
            var module = assembly.ManifestModule;
            var methods = new MethodBase[tokens.Length];
            for (int index = 0; index < tokens.Length; index++)
            {
                try
                {
                    methods[index] = module.ResolveMethod(tokens[index]);
                }
                catch (ArgumentException)
                {
                    return false;
                }
                if (methods[index] == null || !methods[index].IsDefined(marker, true))
                    return false;
            }
            foreach (var method in methods)
            {
                var candidate = method as MethodInfo;
                if (candidate != null && candidate.IsStatic)
                    Add(registry, signature, candidate);
            }
            return true;
        }

        private static void Add(IDictionary registry, Type signature, MethodInfo method)
        {
            Delegate function;
            try
            {
                function = Delegate.CreateDelegate(signature, method);
            }
            catch
            {
                function = null;
            }
            registry[method.Name] = function;
        }

        internal static IDictionary Registry(Assembly[] assemblies)
        {
            var autonomy = FindType(assemblies, AutonomyType);
            var field = autonomy.GetField(RegistryField, BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public);
            var registry = field == null ? null : field.GetValue(null) as IDictionary;
            if (registry == null)
                throw new InvalidOperationException("The scoring function registry is not available.");
            return registry;
        }

        internal static Type FindType(Assembly[] assemblies, string name)
        {
            foreach (var assembly in assemblies)
            {
                var type = assembly.GetType(name, false);
                if (type != null)
                    return type;
            }
            throw new InvalidOperationException("Type " + name + " is not loaded.");
        }
    }

    /// <summary>
    /// Differential check of the scoring function registry against the loaded original.
    /// </summary>
    public static class ScoringFunctionsCheck
    {
        /// <summary>
        /// Runs the original and the replacement on an empty registry and on one holding a
        /// probe key, compares sorted snapshots, restores the original contents, and returns
        /// UTF-8 text: <c>match</c> or <c>mismatch</c>, entry count, timings, then the first
        /// differing lines.
        /// </summary>
        public static byte[] Run()
        {
            var assemblies = AppDomain.CurrentDomain.GetAssemblies();
            var registry = ScoringFunctionsReplacement.Registry(assemblies);
            var original = Original(assemblies);
            var saved = new List<DictionaryEntry>();
            foreach (DictionaryEntry entry in registry)
                saved.Add(entry);

            var times = new double[4];
            var snapshots = new List<string>[4];
            for (int pass = 0; pass < 4; pass++)
            {
                registry.Clear();
                if (pass >= 2)
                    registry["__probe"] = null;
                var watch = Stopwatch.StartNew();
                if (pass % 2 == 0)
                    Invoke(original);
                else
                    ScoringFunctionsReplacement.FindAllScoringFunctions();
                watch.Stop();
                times[pass] = watch.Elapsed.TotalMilliseconds;
                snapshots[pass] = Snapshot(registry);
            }

            registry.Clear();
            foreach (var entry in saved)
                registry[entry.Key] = entry.Value;

            var report = new StringBuilder();
            var differences = Differences(snapshots[0], snapshots[1]);
            differences.AddRange(Differences(snapshots[2], snapshots[3]));
            if (!snapshots[2].Contains("__probe\tnull"))
                differences.Add("probe key lost by the original");
            report.Append(differences.Count == 0 ? "match" : "mismatch").Append('\n')
                .Append("entries\t").Append(snapshots[0].Count).Append('\n')
                .Append("original ms\t").Append(Format(times[0])).Append('\t').Append(Format(times[2])).Append('\n')
                .Append("replacement ms\t").Append(Format(times[1])).Append('\t').Append(Format(times[3])).Append('\n');
            for (int index = 0; index < differences.Count && index < 20; index++)
                report.Append(differences[index]).Append('\n');
            return Encoding.UTF8.GetBytes(report.ToString());
        }

        private static MethodInfo Original(Assembly[] assemblies)
        {
            var autonomy = ScoringFunctionsReplacement.FindType(assemblies, ScoringFunctionsReplacement.AutonomyType);
            const BindingFlags all = BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
            return autonomy.GetMethod("FindAllScoringFunctions" + MethodReplacement.OriginalSuffix, all, null, Type.EmptyTypes, null)
                ?? autonomy.GetMethod("FindAllScoringFunctions", all, null, Type.EmptyTypes, null);
        }

        private static void Invoke(MethodInfo method)
        {
            try
            {
                method.Invoke(null, null);
            }
            catch (TargetInvocationException error)
            {
                throw new InvalidOperationException("Original scoring function search failed.", error.InnerException);
            }
        }

        private static List<string> Snapshot(IDictionary registry)
        {
            var lines = new List<string>();
            foreach (DictionaryEntry entry in registry)
            {
                var function = entry.Value as Delegate;
                if (function == null)
                {
                    lines.Add(entry.Key + "\tnull");
                    continue;
                }
                var method = function.Method;
                lines.Add(entry.Key + "\t" + method.Module.Assembly.GetName().Name + "\t" + method.DeclaringType.FullName
                    + "\t" + method.Name + "\t" + method.MetadataToken.ToString("x8", CultureInfo.InvariantCulture)
                    + "\t" + (function.Target == null ? "static" : "bound"));
            }
            lines.Sort(StringComparer.Ordinal);
            return lines;
        }

        private static List<string> Differences(List<string> expected, List<string> actual)
        {
            var differences = new List<string>();
            var only = new HashSet<string>(expected, StringComparer.Ordinal);
            only.SymmetricExceptWith(actual);
            foreach (var line in only)
                differences.Add((expected.Contains(line) ? "original only: " : "replacement only: ") + line);
            differences.Sort(StringComparer.Ordinal);
            return differences;
        }

        private static string Format(double value)
        {
            return value.ToString("0.00", CultureInfo.InvariantCulture);
        }
    }
}
