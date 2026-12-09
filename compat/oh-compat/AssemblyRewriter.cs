using System;
using System.IO;
using System.Linq;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;
using Sims3.Collections;

namespace OpenHood.Compat
{
    /// <summary>Applies the supported legacy redirects in memory.</summary>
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
        /// Redirects legacy type references and selected compatibility entry points.
        /// Returns the input bytes unchanged when no redirect applies.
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

                bool reflectionRedirected = RedirectReflection(module);
                bool fieldLookupRedirected = RedirectPersistedFieldLookup(module);
                if (redirect == null && !reflectionRedirected && !fieldLookupRedirected)
                    return image;

                using (var output = new MemoryStream())
                {
                    assembly.Write(output);
                    return output.ToArray();
                }
            }
        }

        private static bool RedirectReflection(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;

            var reflection = module.GetType("ScriptCore.Reflection");
            if (reflection == null)
                return false;

            var methods = reflection.Methods.Where(method => method.IsInternalCall
                && (method.Name == "Reflection_GetTypeClassification"
                    || method.Name == "Reflection_IsTypeAssignableFrom")).ToArray();
            if (methods.Length == 0)
                return false;

            var simInterface = module.AssemblyReferences.Single(reference => reference.Name == "SimIFace");
            var shared = dependencies.Resolve(simInterface).MainModule.GetType("Sims3.SimIFace.ReflectionShared");
            if (shared == null)
                throw new TypeLoadException("SimIFace does not expose ReflectionShared.");

            foreach (var method in methods)
            {
                bool classification = method.Name == "Reflection_GetTypeClassification";
                var result = classification ? MetadataType.UInt32 : MetadataType.Boolean;
                int inputs = classification ? 1 : 2;
                if (!IsReflectionSignature(method, result, inputs))
                    throw new InvalidOperationException("Unsupported internal reflection signature: " + method.FullName);

                var target = shared.Methods.Single(candidate => candidate.Name == method.Name
                    && candidate.IsPublic && candidate.HasBody
                    && IsReflectionSignature(candidate, result, inputs));
                method.ImplAttributes &= ~(MethodImplAttributes.InternalCall
                    | MethodImplAttributes.CodeTypeMask | MethodImplAttributes.ManagedMask);
                method.Body = new MethodBody(method);
                var il = method.Body.GetILProcessor();
                foreach (var parameter in method.Parameters)
                    il.Emit(OpCodes.Ldarg, parameter);
                il.Emit(OpCodes.Call, module.ImportReference(target));
                il.Emit(OpCodes.Ret);
            }
            return true;
        }

        private static bool IsReflectionSignature(MethodDefinition method, MetadataType result, int inputs)
        {
            return method.IsStatic && !method.HasGenericParameters
                && method.ReturnType.MetadataType == result && method.Parameters.Count == inputs
                && method.Parameters.All(parameter => parameter.ParameterType.FullName == "System.Type");
        }

        private static bool RedirectPersistedFieldLookup(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return false;
            var persistedClass = module.GetType("ScriptCore.PersistedClass");
            var imports = module.GetType("ScriptCore.PersistImports");
            if (persistedClass == null || imports == null)
                return false;

            var read = persistedClass.Methods.SingleOrDefault(method => method.Name == "Read"
                && method.HasBody && !method.IsStatic && method.ReturnType.MetadataType == MetadataType.Void
                && method.Parameters.Count == 2
                && method.Parameters[0].ParameterType.FullName == "Sims3.SimIFace.FastStreamReader"
                && method.Parameters[1].ParameterType.MetadataType == MetadataType.Int32);
            if (read == null)
                return false;

            bool changed = false;
            foreach (var instruction in read.Body.Instructions)
            {
                var target = instruction.Operand as MethodDefinition;
                if (instruction.OpCode != OpCodes.Call || target == null || target.DeclaringType != imports
                    || target.Name != "Serializer_LookupFieldOffsets" || !target.IsStatic
                    || target.ReturnType.MetadataType != MetadataType.UInt32 || target.Parameters.Count != 1
                    || target.Parameters[0].ParameterType.FullName != "ScriptCore.PersistFastField[]")
                    continue;

                var fallback = typeof(AssemblyRewriter).GetMethod("UseScalarFieldRead");
                instruction.Operand = module.ImportReference(fallback);
                changed = true;
            }
            return changed;
        }

        /// <summary>Selects the installed reader's per-field path for a persisted field table.</summary>
        public static uint UseScalarFieldRead(Array fields)
        {
            if (fields == null)
                throw new ArgumentNullException("fields");
            var element = fields.GetType().GetElementType();
            if (fields.Rank != 1 || fields.GetLowerBound(0) != 0 || element == null || !element.IsValueType
                || element.FullName != "ScriptCore.PersistFastField" || element.Assembly.GetName().Name != "ScriptCore")
                throw new ArgumentException("Unsupported persisted field array.", "fields");

            var offset = element.GetField("mRuntimeFieldHandleOrOffset", System.Reflection.BindingFlags.Instance
                | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic
                | System.Reflection.BindingFlags.DeclaredOnly);
            if (offset == null || offset.FieldType != typeof(IntPtr))
                throw new MissingFieldException(element.FullName, "mRuntimeFieldHandleOrOffset");

            if (fields.Length != 0)
            {
                // A negative first offset selects scalar field reads for the entire record.
                object first = fields.GetValue(0);
                offset.SetValue(first, new IntPtr(-1));
                fields.SetValue(first, 0);
            }
            return 0;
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
