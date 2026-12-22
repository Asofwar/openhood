using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Mono.Cecil;

namespace OpenHood.Compat
{
    internal sealed class MemoryAssemblyResolver : IAssemblyResolver
    {
        private readonly Dictionary<string, AssemblyDefinition> assemblies =
            new Dictionary<string, AssemblyDefinition>(StringComparer.Ordinal);
        private readonly Dictionary<string, AssemblyDefinition> framework =
            new Dictionary<string, AssemblyDefinition>(StringComparer.Ordinal);
        private readonly string frameworkDir = Path.GetDirectoryName(typeof(object).Assembly.Location);

        internal ReaderParameters Reader()
        {
            return new ReaderParameters { AssemblyResolver = this };
        }

        internal IEnumerable<ModuleDefinition> Modules
        {
            get { return assemblies.Values.Select(assembly => assembly.MainModule); }
        }

        internal bool Register(byte[] image)
        {
            var input = new MemoryStream(image, false);
            AssemblyDefinition assembly;
            try
            {
                assembly = AssemblyDefinition.ReadAssembly(input, Reader());
            }
            catch
            {
                input.Dispose();
                throw;
            }

            string identity = assembly.Name.FullName;
            if (assemblies.ContainsKey(identity))
            {
                assembly.Dispose();
                return false;
            }
            assemblies.Add(identity, assembly);
            return true;
        }

        public AssemblyDefinition Resolve(AssemblyNameReference name)
        {
            return Resolve(name, Reader());
        }

        public AssemblyDefinition Resolve(AssemblyNameReference name, ReaderParameters parameters)
        {
            AssemblyDefinition assembly;
            if (assemblies.TryGetValue(name.FullName, out assembly))
                return assembly;
            if (framework.TryGetValue(name.FullName, out assembly))
                return assembly;

            string filename = name.Name;
            if (filename.Length == 0 || filename.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                throw new AssemblyResolutionException(name);

            string path = Path.Combine(frameworkDir, filename + ".dll");
            if (!File.Exists(path))
                path = Path.Combine(frameworkDir, "Facades", filename + ".dll");
            if (!File.Exists(path))
                throw new AssemblyResolutionException(name);

            assembly = AssemblyDefinition.ReadAssembly(path, Reader());
            if (assembly.Name.FullName != name.FullName && !MatchesFrameworkRedirect(name, assembly.Name))
            {
                assembly.Dispose();
                throw new AssemblyResolutionException(name);
            }
            framework.Add(name.FullName, assembly);
            return assembly;
        }

        private static bool MatchesFrameworkRedirect(AssemblyNameReference reference, AssemblyNameReference definition)
        {
            if (reference.Name != definition.Name || reference.Culture != definition.Culture
                || reference.Version.Major != 2 || definition.Version.Major != 4
                || (reference.Name != "mscorlib" && reference.Name != "System" && reference.Name != "System.Xml"))
            {
                return false;
            }

            byte[] requestedToken = reference.PublicKeyToken;
            byte[] definedToken = definition.PublicKeyToken;
            if (requestedToken.Length != definedToken.Length)
                return false;
            for (int index = 0; index < requestedToken.Length; index++)
            {
                if (requestedToken[index] != definedToken[index])
                    return false;
            }
            return true;
        }

        public void Dispose()
        {
            foreach (var assembly in assemblies.Values)
                assembly.Dispose();
            foreach (var assembly in framework.Values)
                assembly.Dispose();
            assemblies.Clear();
            framework.Clear();
        }
    }
}
