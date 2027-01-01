using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Mono.Cecil;

namespace OpenHood.Compat
{
    /// <summary>
    /// Keeps the unmodified game images, including the legacy framework, so that saved words can be
    /// located in the bodies the original translator saw.
    /// </summary>
    internal static class SavedTaskLayout
    {
        private static readonly object sync = new object();
        private static readonly Dictionary<string, byte[]> images = new Dictionary<string, byte[]>(StringComparer.Ordinal);
        private static readonly Dictionary<string, AssemblyDefinition> loaded =
            new Dictionary<string, AssemblyDefinition>(StringComparer.Ordinal);
        private static readonly Resolver resolver = new Resolver();

        internal static void Register(byte[] image)
        {
            string name;
            using (var stream = new MemoryStream(image, false))
                name = ModuleDefinition.ReadModule(stream).Assembly.Name.Name;
            lock (sync)
                images[name] = image;
            // Outside the lock: a layout being built holds its own lock and waits for this one.
            MintLayout.Forget();
        }

        internal static byte[] OriginalImage(string name)
        {
            lock (sync)
            {
                byte[] image;
                return images.TryGetValue(name, out image) ? image : null;
            }
        }

        /// <summary>Finds the original definition of a loaded method, or null.</summary>
        internal static MethodDefinition Find(MethodBase method)
        {
            if (method == null || method.DeclaringType == null)
                return null;
            lock (sync)
            {
                var assembly = Load(method.Module.Assembly.GetName().Name);
                if (assembly == null)
                    return null;
                MethodDefinition definition = null;
                try
                {
                    definition = assembly.MainModule.LookupToken(method.MetadataToken) as MethodDefinition;
                }
                catch (ArgumentException) { }
                if (Matches(definition, method))
                    return definition;
                // A rewritten image may renumber its methods.
                var type = assembly.MainModule.GetType(TypeName(method.DeclaringType));
                return type == null ? null : type.Methods.SingleOrDefault(candidate => Matches(candidate, method));
            }
        }

        private static string TypeName(Type type)
        {
            if (type.IsGenericType)
                type = type.GetGenericTypeDefinition();
            return type.FullName.Replace('+', '/');
        }

        private static bool Matches(MethodDefinition definition, MethodBase method)
        {
            if (definition == null || definition.Name != method.Name
                || definition.Parameters.Count != method.GetParameters().Length
                || definition.IsStatic != method.IsStatic)
                return false;
            var source = method;
            var info = method as MethodInfo;
            if (info != null && info.IsGenericMethod)
                source = info.GetGenericMethodDefinition();
            if (source.DeclaringType != null && source.DeclaringType.IsGenericType)
                source = MethodBase.GetMethodFromHandle(source.MethodHandle,
                    source.DeclaringType.GetGenericTypeDefinition().TypeHandle);
            var parameters = source.GetParameters();
            for (int index = 0; index < parameters.Length; ++index)
                if (definition.Parameters[index].ParameterType.Name != parameters[index].ParameterType.Name)
                    return false;
            return TypeName(source.DeclaringType) == definition.DeclaringType.FullName;
        }

        private static AssemblyDefinition Load(string name)
        {
            AssemblyDefinition assembly;
            if (loaded.TryGetValue(name, out assembly))
                return assembly;
            byte[] image;
            if (!images.TryGetValue(name, out image))
                return null;
            assembly = AssemblyDefinition.ReadAssembly(new MemoryStream(image, false),
                new ReaderParameters { AssemblyResolver = resolver });
            loaded.Add(name, assembly);
            return assembly;
        }

        // The runtime supplies the body of a delegate Invoke, so no image holds it. These are the
        // checksums that the installed game gives that body, by the number of parameters.
        private static readonly uint[] voidInvokes =
        {
            0x6784044e, 0x5735d1ea, 0x22b7559e, 0x15ac74d2, 0x573411a2, 0xf48a0b42, 0xff241f52, 0xe2065b63, 0x9b1d6f53,
        };
        private static readonly uint[] valueInvokes =
        {
            0x60da8614, 0x33fb61ea, 0x324d663e, 0x0d76ebdc, 0xb7d3cd84, 0xce4b1dbe, 0x06462766, 0x2df4d339, 0x411ce9c1,
        };

        internal static bool IsDelegateInvoke(MethodBase method)
        {
            return method is MethodInfo && method.Name == "Invoke" && method.DeclaringType != null
                && method.DeclaringType.BaseType == typeof(MulticastDelegate);
        }

        internal static bool TryDelegateChecksum(MethodBase method, out uint checksum)
        {
            var known = ((MethodInfo)method).ReturnType == typeof(void) ? voidInvokes : valueInvokes;
            int count = method.GetParameters().Length;
            checksum = count < known.Length ? known[count] : 0;
            return count < known.Length;
        }

        /// <summary>Locals of a delegate Invoke: a count, an index, the current delegate, the list and the target.</summary>
        internal static Type[] DelegateLocals()
        {
            return new[] { typeof(IntPtr), typeof(IntPtr), typeof(MulticastDelegate), typeof(MulticastDelegate[]), typeof(object) };
        }

        private sealed class Resolver : IAssemblyResolver
        {
            public AssemblyDefinition Resolve(AssemblyNameReference name)
            {
                AssemblyDefinition assembly;
                lock (sync)
                    assembly = Load(name.Name);
                if (assembly == null)
                    throw new AssemblyResolutionException(name);
                return assembly;
            }

            public AssemblyDefinition Resolve(AssemblyNameReference name, ReaderParameters parameters)
            {
                return Resolve(name);
            }

            public void Dispose() { }
        }
    }
}
