using System;
using System.IO;
using System.Text;
using Mono.Cecil;
using Sims3.Collections;

namespace OpenHood.Compat
{
    /// <summary>Applies the supported legacy type redirect in memory.</summary>
    public static class AssemblyRewriter
    {
        private static readonly object sync = new object();
        private static readonly MemoryAssemblyResolver dependencies = new MemoryAssemblyResolver();

        internal static T WithDependencies<T>(Func<MemoryAssemblyResolver, T> action)
        {
            lock (sync)
                return action(dependencies);
        }

        /// <summary>Registers metadata for an in-memory dependency until cleared.</summary>
        public static bool RegisterDependency(byte[] image)
        {
            lock (sync)
                return dependencies.Register(image);
        }

        /// <summary>Releases the metadata retained for rewriting images.</summary>
        public static bool ClearDependencies()
        {
            lock (sync)
                dependencies.Dispose();
            return true;
        }

        /// <summary>
        /// Redirects the legacy System-scoped priority queue type to this assembly.
        /// Returns the input bytes unchanged when no such reference is present.
        /// </summary>
        public static byte[] Rewrite(byte[] image)
        {
            lock (sync)
                return RewriteLocked(image);
        }

        private static byte[] RewriteLocked(byte[] image)
        {
            using (var input = new MemoryStream(image, false))
            using (var assembly = AssemblyDefinition.ReadAssembly(input, dependencies.Reader()))
            {
                var module = assembly.MainModule;
                AssemblyNameReference redirect = null;
                foreach (var type in module.GetTypeReferences())
                {
                    if (!IsQueueTypeFrom(type, "System"))
                        continue;

                    if (redirect == null)
                        redirect = FindOrAddRedirect(module);
                    type.Scope = redirect;
                }

                if (redirect == null)
                    return image;

                using (var output = new MemoryStream())
                {
                    assembly.Write(output);
                    return output.ToArray();
                }
            }
        }

        /// <summary>Verifies and counts redirected type and member tokens in an already loaded image.</summary>
        public static int VerifyRewrite(byte[] rewrittenImage)
        {
            using (var input = new MemoryStream(rewrittenImage, false))
            using (var metadata = AssemblyDefinition.ReadAssembly(input))
            {
                var runtimeModule = FindLoadedAssembly(metadata.Name.FullName, true).ManifestModule;
                string shimName = typeof(AssemblyRewriter).Assembly.GetName().Name;
                int count = 0;
                foreach (var type in metadata.MainModule.GetTypeReferences())
                {
                    if (!IsQueueTypeFrom(type, shimName))
                        continue;
                    if (runtimeModule.ResolveType(type.MetadataToken.ToInt32()) != typeof(PriorityQueue))
                        throw new InvalidOperationException("Redirected token resolved to an unexpected type.");
                    count++;
                }
                foreach (var member in metadata.MainModule.GetMemberReferences())
                {
                    if (!IsQueueTypeFrom(member.DeclaringType, shimName))
                        continue;
                    if (runtimeModule.ResolveMember(member.MetadataToken.ToInt32()).DeclaringType != typeof(PriorityQueue))
                        throw new InvalidOperationException("Redirected token resolved to an unexpected member.");
                    count++;
                }
                return count;
            }
        }

        /// <summary>Resolves and counts the manifest assembly references of a loaded image.</summary>
        public static int VerifyDependencies(byte[] assemblyNameUtf8)
        {
            string name = Encoding.UTF8.GetString(assemblyNameUtf8);
            var references = FindLoadedAssembly(name, false).GetReferencedAssemblies();
            foreach (var reference in references)
                System.Reflection.Assembly.Load(reference);
            return references.Length;
        }

        private static System.Reflection.Assembly FindLoadedAssembly(string identity, bool fullName)
        {
            System.Reflection.Assembly found = null;
            foreach (var assembly in AppDomain.CurrentDomain.GetAssemblies())
            {
                string candidate = fullName ? assembly.FullName : assembly.GetName().Name;
                if (candidate != identity)
                    continue;
                if (found != null)
                    throw new InvalidOperationException("Assembly identity is ambiguous in the runtime.");
                found = assembly;
            }
            if (found == null)
                throw new InvalidOperationException("Assembly is not loaded.");
            return found;
        }

        private static bool IsQueueTypeFrom(TypeReference type, string assemblyName)
        {
            if (type == null)
                return false;
            var scope = type.Scope as AssemblyNameReference;
            return scope != null && scope.Name == assemblyName && type.DeclaringType == null
                && type.Namespace == "Sims3.Collections" && type.Name == "PriorityQueue";
        }

        private static AssemblyNameReference FindOrAddRedirect(ModuleDefinition module)
        {
            var target = AssemblyNameReference.Parse(typeof(AssemblyRewriter).Assembly.FullName);
            AssemblyNameReference existing = null;
            foreach (var reference in module.AssemblyReferences)
            {
                if (reference.Name != target.Name)
                    continue;
                if (reference.FullName != target.FullName)
                    throw new InvalidOperationException("Conflicting compatibility assembly identity.");
                existing = reference;
            }

            if (existing != null)
                return existing;

            module.AssemblyReferences.Add(target);
            return target;
        }
    }
}
