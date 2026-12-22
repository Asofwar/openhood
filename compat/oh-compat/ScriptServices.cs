using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;

namespace OpenHood.Compat
{
    /// <summary>
    /// Compares the services that the host published with those that SimIFace reads.
    /// A static SimIFace class reads its service once. A key that was absent at that
    /// moment stays null for the whole session, usually without any message.
    /// </summary>
    public static class ScriptServices
    {
        private const byte LoadString = 0x72;
        private const byte CallVirtual = 0x6f;
        private const int CallSiteLength = 10;

        // UI, gameplay and metadata classes read this key. SimIFace has no wrapper for it.
        private const string InterfaceManager = "UIManager";

        // TS3W has no host object and ScriptCore has no class for these two.
        private static readonly string[] neverPublished =
        {
            "ConsoleHost", // console builds only: ConsoleHost.Exists answers false without it
            "RoutingMgr", // no script calls Sims3.SimIFace.RoutingMgr
        };

        // RunStartup constructs these only for a selected save. A bare startup
        // trace has no world objects, state machines or portraits to serve.
        private static readonly string[] savedWorldOnly =
        {
            "CacheManager", "LookAtMgr", "Objects", "Queries", "RouteCtor", "RouteManager",
            "SacsProxy", "ThumbnailManager",
        };

        /// <summary>Prints one line for each missing service and returns their count.</summary>
        public static int Report(Assembly simInterface, bool savedWorld, TextWriter output)
        {
            var keys = new SortedSet<string>(StringComparer.Ordinal);
            foreach (Type type in simInterface.GetTypes())
                CollectKeys(type, keys);
            if (keys.Count == 0)
                throw new InvalidOperationException("No script service readers found in " + simInterface.GetName().Name + ".");
            keys.Add(InterfaceManager);

            int missing = 0;
            foreach (string key in keys)
            {
                if (AppDomain.CurrentDomain.GetData(key) != null
                    || Array.IndexOf(neverPublished, key) >= 0
                    || !savedWorld && Array.IndexOf(savedWorldOnly, key) >= 0)
                    continue;
                output.WriteLine("SCRIPT_SERVICE_MISSING\t" + key);
                ++missing;
            }
            output.WriteLine("BOOT_STAGE\tchecked " + keys.Count + " script services (" + missing + " missing)");
            output.Flush();
            return missing;
        }

        /// <summary>Lists the keys that a type and its nested types read, in ordinal order.</summary>
        public static List<string> KeysRead(Type type)
        {
            var keys = new SortedSet<string>(StringComparer.Ordinal);
            CollectKeys(type, keys);
            foreach (Type nested in type.GetNestedTypes(BindingFlags.Public | BindingFlags.NonPublic))
                keys.UnionWith(KeysRead(nested));
            return new List<string>(keys);
        }

        private static void CollectKeys(Type type, ISet<string> keys)
        {
            const BindingFlags flags = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static
                | BindingFlags.Instance | BindingFlags.DeclaredOnly;
            foreach (MethodInfo method in type.GetMethods(flags))
                CollectKeys(method, keys);
            foreach (ConstructorInfo constructor in type.GetConstructors(flags))
                CollectKeys(constructor, keys);
        }

        // Every reader passes a literal key: a string load directly followed by the call.
        private static void CollectKeys(MethodBase method, ISet<string> keys)
        {
            MethodBody body = method.GetMethodBody();
            byte[] code = body == null ? null : body.GetILAsByteArray();
            if (code == null)
                return;
            for (int at = 0; at + CallSiteLength <= code.Length; ++at)
            {
                if (code[at] == LoadString && code[at + 5] == CallVirtual
                    && ReadsDomainData(method, BitConverter.ToInt32(code, at + 6)))
                    keys.Add(method.Module.ResolveString(BitConverter.ToInt32(code, at + 1)));
            }
        }

        private static bool ReadsDomainData(MethodBase method, int token)
        {
            try
            {
                MethodBase target = method.Module.ResolveMethod(token,
                    method.DeclaringType.IsGenericType ? method.DeclaringType.GetGenericArguments() : null,
                    method.IsGenericMethod ? method.GetGenericArguments() : null);
                return target != null && target.DeclaringType == typeof(AppDomain) && target.Name == "GetData";
            }
            catch (ArgumentException)
            {
                // The two opcode bytes were part of an operand.
                return false;
            }
        }
    }
}
