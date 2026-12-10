using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using MethodInfo = System.Reflection.MethodInfo;
using MethodAttributes = Mono.Cecil.MethodAttributes;
using MethodBody = Mono.Cecil.Cil.MethodBody;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>How a rewritten method dispatches its calls.</summary>
    public enum ReplacementMode
    {
        /// <summary>Run only the original body.</summary>
        Original = 0,
        /// <summary>Run only the replacement.</summary>
        Replacement = 1,
        /// <summary>Run both, return the original result and log any difference.</summary>
        Shadow = 2,
        /// <summary>Like shadow, and also write every call's inputs and result to the log.</summary>
        Record = 3,
    }

    /// <summary>One entry of the replacement registry.</summary>
    public sealed class ReplacementTarget
    {
        /// <summary>Stable short name used in configuration, logs and docs.</summary>
        public readonly string Id;
        /// <summary>Simple name of the assembly that declares the target.</summary>
        public readonly string Assembly;
        /// <summary>Cecil full name of the declaring type; nested types use '/'.</summary>
        public readonly string Type;
        /// <summary>Method name.</summary>
        public readonly string Method;
        /// <summary>Cecil signature: <c>ReturnType(Param1,Param2)</c> with full type names.</summary>
        public readonly string Signature;
        /// <summary>Static method in a compatibility assembly that implements the target.</summary>
        public readonly MethodInfo Replacement;
        /// <summary>
        /// True when running both the original and the replacement for one call is harmless,
        /// which shadow and record modes require.
        /// </summary>
        public readonly bool Pure;
        /// <summary>
        /// Full name of an attribute whose marked methods the host should list from metadata
        /// before loading (see <see cref="MarkedMethods"/>), or null.
        /// </summary>
        public readonly string MarkerAttribute;

        public ReplacementTarget(string id, string assembly, string type, string method, string signature,
            MethodInfo replacement, bool pure)
            : this(id, assembly, type, method, signature, replacement, pure, null)
        {
        }

        public ReplacementTarget(string id, string assembly, string type, string method, string signature,
            MethodInfo replacement, bool pure, string markerAttribute)
        {
            if (string.IsNullOrEmpty(id) || id.IndexOfAny(new[] { ',', ';', '=', '\t', '\n', ' ' }) >= 0
                || id == "all" || id[0] == '-')
                throw new ArgumentException("Invalid replacement id.", "id");
            if (replacement == null || !replacement.IsStatic || replacement.IsGenericMethodDefinition
                || !replacement.IsPublic || !replacement.DeclaringType.IsVisible)
                throw new ArgumentException("Replacement must be a public non-generic static method of a public type.", "replacement");
            Id = id;
            Assembly = assembly;
            Type = type;
            Method = method;
            Signature = signature;
            Replacement = replacement;
            Pure = pure;
            MarkerAttribute = markerAttribute;
        }
    }

    /// <summary>
    /// Registry of method replacements and the in-memory rewriter that installs them.
    /// A rewritten method keeps its original body in a private sibling method named
    /// <c>Name$oh_original</c> and dispatches every call by the mode of its slot in
    /// <see cref="ReplacementGate"/>, so a replacement can be switched off at run time.
    /// </summary>
    public static class MethodReplacement
    {
        /// <summary>Suffix of the private method that keeps the original body.</summary>
        public const string OriginalSuffix = "$oh_original";

        private static readonly object sync = new object();
        private static readonly List<ReplacementTarget> registry = new List<ReplacementTarget>(ReplacementCatalog.Builtin());
        private static Dictionary<string, ReplacementMode> pending;
        private static readonly HashSet<string> applied = new HashSet<string>(StringComparer.Ordinal);
        private static int cacheHits;

        /// <summary>Images served from the local rewrite cache in this process.</summary>
        public static int CacheHits
        {
            get { lock (sync) return cacheHits; }
        }

        /// <summary>Adds a registry entry, for tests and locally built catalogs.</summary>
        public static void Register(ReplacementTarget target)
        {
            if (target == null)
                throw new ArgumentNullException("target");
            lock (sync)
            {
                foreach (var existing in registry)
                    if (existing.Id == target.Id)
                        throw new InvalidOperationException("Duplicate replacement id " + target.Id + ".");
                registry.Add(target);
            }
        }

        /// <summary>Returns a snapshot of the registry.</summary>
        public static ReplacementTarget[] Targets()
        {
            lock (sync)
                return registry.ToArray();
        }

        /// <summary>
        /// Selects the methods to rewrite for the next images. The UTF-8 text is a list of
        /// items separated by commas, semicolons or line breaks: <c>id</c>, <c>id=mode</c>,
        /// <c>-id</c>, <c>all</c> or <c>all=mode</c>, where mode is <c>on</c>, <c>off</c>,
        /// <c>shadow</c> or <c>record</c>. Later items win. Methods named with <c>off</c> are
        /// still rewritten so that they can be switched on at run time.
        /// </summary>
        public static bool Configure(byte[] configuration)
        {
            if (configuration == null)
                throw new ArgumentNullException("configuration");
            Dictionary<string, ReplacementMode> modes;
            lock (sync)
            {
                modes = Parse(new UTF8Encoding(false, true).GetString(configuration), registry, true);
                foreach (var target in registry)
                {
                    ReplacementMode mode;
                    if (modes.TryGetValue(target.Id, out mode) && mode >= ReplacementMode.Shadow && !target.Pure)
                        throw new FormatException("Replacement " + target.Id + " has side effects and cannot run in "
                            + Name(mode) + " mode.");
                }
                pending = modes;
                applied.Clear();
            }
            return true;
        }

        /// <summary>
        /// Describes the configured set for the host as UTF-8 lines: <c>assembly\tName</c> for
        /// each assembly that declares a configured target (only those images need rewriting)
        /// and <c>marker\tNamespace\tName</c> for each attribute whose marked methods the host
        /// should pass to <see cref="MarkedMethods.Set"/>.
        /// </summary>
        public static byte[] Plan()
        {
            lock (sync)
            {
                if (pending == null)
                    throw new InvalidOperationException("Configure method replacements first.");
                var lines = new SortedSet<string>(StringComparer.Ordinal);
                foreach (var target in registry)
                {
                    if (!pending.ContainsKey(target.Id))
                        continue;
                    lines.Add("assembly\t" + target.Assembly);
                    if (target.MarkerAttribute != null)
                    {
                        int dot = target.MarkerAttribute.LastIndexOf('.');
                        lines.Add("marker\t" + target.MarkerAttribute.Substring(0, Math.Max(dot, 0)) + "\t"
                            + target.MarkerAttribute.Substring(dot + 1));
                    }
                }
                var text = new StringBuilder();
                foreach (var line in lines)
                    text.Append(line).Append('\n');
                return Encoding.UTF8.GetBytes(text.ToString());
            }
        }

        /// <summary>Rewrites every configured target declared in the image. Returns the input when there is none.</summary>
        public static byte[] Rewrite(byte[] image)
        {
            if (image == null)
                throw new ArgumentNullException("image");
            lock (sync)
            {
                if (pending == null)
                    throw new InvalidOperationException("Configure method replacements before rewriting.");
                if (pending.Count == 0)
                    return image;
                var cache = ReplacementCache.Open(pending.Keys, ReplacementGate.SlotCount);
                ReplacementTarget[] cachedTargets = null;
                byte[] cached = cache == null ? null : cache.TryLoad(image, registry, out cachedTargets);
                if (cached != null)
                {
                    cacheHits++;
                    foreach (var target in cachedTargets)
                    {
                        if (applied.Contains(target.Id))
                            throw new InvalidOperationException("Replacement " + target.Id + " matched twice.");
                        ReplacementGate.Allocate(target, pending[target.Id]);
                        applied.Add(target.Id);
                    }
                    return cached;
                }
                var before = new List<string>(applied);
                var rewritten = AssemblyRewriter.WithDependencies(resolver => RewriteLocked(image, resolver));
                if (cache != null && !ReferenceEquals(rewritten, image))
                {
                    var installed = new List<string>();
                    foreach (var target in registry)
                        if (applied.Contains(target.Id) && !before.Contains(target.Id))
                            installed.Add(target.Id);
                    cache.Store(image, installed, rewritten);
                }
                return rewritten;
            }
        }

        /// <summary>
        /// Ends configuration. Returns UTF-8 ids of configured targets that no image declared,
        /// one per line; an empty result means every configured target was installed.
        /// </summary>
        public static byte[] Clear()
        {
            lock (sync)
            {
                var missing = new StringBuilder();
                if (pending != null)
                {
                    foreach (var id in pending.Keys)
                        if (!applied.Contains(id))
                            missing.Append(id).Append('\n');
                }
                pending = null;
                return Encoding.UTF8.GetBytes(missing.ToString());
            }
        }

        private static byte[] RewriteLocked(byte[] image, MemoryAssemblyResolver resolver)
        {
            using (var input = new MemoryStream(image, false))
            using (var assembly = AssemblyDefinition.ReadAssembly(input, resolver.Reader()))
            {
                var module = assembly.MainModule;
                bool changed = false;
                foreach (var target in registry)
                {
                    ReplacementMode mode;
                    if (target.Assembly != assembly.Name.Name || !pending.TryGetValue(target.Id, out mode))
                        continue;
                    var method = FindTarget(module, target);
                    if (method == null)
                        continue;
                    if (applied.Contains(target.Id))
                        throw new InvalidOperationException("Replacement " + target.Id + " matched twice.");
                    int slot = ReplacementGate.Allocate(target, mode);
                    Install(module, method, target, slot);
                    applied.Add(target.Id);
                    changed = true;
                }
                if (!changed)
                    return image;
                if (assembly.Name.HasPublicKey || (module.Attributes & ModuleAttributes.StrongNameSigned) != 0)
                    throw new InvalidOperationException("Cannot replace methods in a strong-named image.");
                using (var output = new MemoryStream())
                {
                    assembly.Write(output);
                    return output.ToArray();
                }
            }
        }

        private static MethodDefinition FindTarget(ModuleDefinition module, ReplacementTarget target)
        {
            var type = module.GetType(target.Type);
            if (type == null)
                return null;
            MethodDefinition found = null;
            foreach (var method in type.Methods)
            {
                if (method.Name != target.Method || SignatureOf(method) != target.Signature)
                    continue;
                found = method;
            }
            return found;
        }

        /// <summary>Formats a method signature the way <see cref="ReplacementTarget.Signature"/> expects.</summary>
        public static string SignatureOf(MethodReference method)
        {
            var text = new StringBuilder(method.ReturnType.FullName).Append('(');
            for (int index = 0; index < method.Parameters.Count; index++)
            {
                if (index != 0)
                    text.Append(',');
                text.Append(method.Parameters[index].ParameterType.FullName);
            }
            return text.Append(')').ToString();
        }

        private static void Install(ModuleDefinition module, MethodDefinition method, ReplacementTarget target, int slot)
        {
            if (!method.HasBody || method.IsConstructor || method.HasGenericParameters
                || method.DeclaringType.HasGenericParameters)
                throw new InvalidOperationException("Replacement " + target.Id + " targets an unsupported method shape.");
            foreach (var parameter in method.Parameters)
                if (parameter.ParameterType.IsByReference || parameter.ParameterType.IsPointer)
                    throw new InvalidOperationException("Replacement " + target.Id + " targets a by-reference parameter.");

            var replacement = target.Replacement;
            var replacementParameters = replacement.GetParameters();
            int offset = method.HasThis ? 1 : 0;
            if (replacementParameters.Length != method.Parameters.Count + offset)
                throw new InvalidOperationException("Replacement " + target.Id + " has a different parameter count.");
            if (method.HasThis)
                RequireCompatible(target, method.DeclaringType, replacementParameters[0].ParameterType, "this");
            for (int index = 0; index < method.Parameters.Count; index++)
                RequireCompatible(target, method.Parameters[index].ParameterType,
                    replacementParameters[index + offset].ParameterType, method.Parameters[index].Name);
            bool isVoid = method.ReturnType.MetadataType == MetadataType.Void;
            if (isVoid != (replacement.ReturnType == typeof(void)))
                throw new InvalidOperationException("Replacement " + target.Id + " has a different result.");
            if (!isVoid)
                RequireCompatible(target, method.ReturnType, replacement.ReturnType, "result");

            var original = MoveBody(method);

            var body = method.Body;
            var il = body.GetILProcessor();
            var mode = new VariableDefinition(module.TypeSystem.Int32);
            body.Variables.Add(mode);
            body.InitLocals = true;
            var modes = module.ImportReference(typeof(ReplacementGate).GetField("Modes"));
            var replacementCall = module.ImportReference(replacement);

            var notOriginal = il.Create(OpCodes.Ldloc, mode);
            il.Emit(OpCodes.Ldsfld, modes);
            il.Emit(OpCodes.Ldc_I4, slot);
            il.Emit(OpCodes.Ldelem_I4);
            il.Emit(OpCodes.Stloc, mode);
            il.Emit(OpCodes.Ldloc, mode);
            il.Emit(OpCodes.Brtrue, notOriginal);
            LoadArguments(il, method);
            il.Emit(OpCodes.Call, original);
            il.Emit(OpCodes.Ret);

            il.Append(notOriginal);
            if (target.Pure && !isVoid)
            {
                var observe = il.Create(OpCodes.Ldc_I4, slot);
                il.Emit(OpCodes.Ldc_I4_1);
                il.Emit(OpCodes.Bne_Un, observe);
                EmitReplacementCall(il, method, replacementCall, replacement);
                il.Emit(OpCodes.Ret);

                il.Append(observe);
                il.Emit(OpCodes.Ldloc, mode);
                LoadArguments(il, method);
                il.Emit(OpCodes.Call, original);
                EmitReplacementCall(il, method, replacementCall, replacement);
                EmitArgumentArray(il, module, method);
                var gate = module.ImportReference(typeof(ReplacementGate).GetMethod("Observe"));
                var instance = new GenericInstanceMethod(gate);
                instance.GenericArguments.Add(method.ReturnType);
                il.Emit(OpCodes.Call, instance);
                il.Emit(OpCodes.Ret);
            }
            else
            {
                il.Emit(OpCodes.Pop);
                EmitReplacementCall(il, method, replacementCall, replacement);
                il.Emit(OpCodes.Ret);
            }
        }

        private static void RequireCompatible(ReplacementTarget target, TypeReference type, Type replacementType, string name)
        {
            if (IsCompatible(type, replacementType))
                return;
            throw new InvalidOperationException("Replacement " + target.Id + " cannot take " + type.FullName
                + " as " + replacementType.FullName + " for " + name + ".");
        }

        private static bool IsCompatible(TypeReference type, Type replacementType)
        {
            if (type.FullName == replacementType.FullName.Replace('+', '/') && IsFrameworkScope(type))
                return true;
            var definition = type.Resolve();
            if (definition == null)
                return false;
            if (definition.IsEnum)
            {
                foreach (var field in definition.Fields)
                    if (!field.IsStatic)
                        return field.FieldType.FullName == replacementType.FullName;
                return false;
            }
            return !type.IsValueType && !definition.IsValueType && replacementType == typeof(object);
        }

        private static bool IsFrameworkScope(TypeReference type)
        {
            var element = type.GetElementType();
            var scope = element.Scope as AssemblyNameReference;
            string name = scope != null ? scope.Name : element.Module.Assembly.Name.Name;
            return name == "mscorlib" || name == "System" || name == "System.Core" || name == "System.Xml";
        }

        private static MethodDefinition MoveBody(MethodDefinition method)
        {
            var original = new MethodDefinition(method.Name + OriginalSuffix,
                MethodAttributes.Private | MethodAttributes.HideBySig | (method.IsStatic ? MethodAttributes.Static : 0),
                method.ReturnType);
            original.ImplAttributes = method.ImplAttributes;
            foreach (var parameter in method.Parameters)
                original.Parameters.Add(new ParameterDefinition(parameter.Name, parameter.Attributes, parameter.ParameterType));
            method.DeclaringType.Methods.Add(original);

            var from = method.Body;
            var to = original.Body;
            to.InitLocals = from.InitLocals;
            to.MaxStackSize = from.MaxStackSize;
            foreach (var variable in from.Variables)
                to.Variables.Add(variable);
            foreach (var instruction in from.Instructions)
            {
                var parameter = instruction.Operand as ParameterDefinition;
                if (parameter != null)
                    instruction.Operand = parameter == from.ThisParameter ? to.ThisParameter : original.Parameters[parameter.Index];
                to.Instructions.Add(instruction);
            }
            foreach (var handler in from.ExceptionHandlers)
                to.ExceptionHandlers.Add(handler);

            method.Body = new MethodBody(method);
            return original;
        }

        private static void LoadArguments(ILProcessor il, MethodDefinition method)
        {
            int count = method.Parameters.Count + (method.HasThis ? 1 : 0);
            for (int index = 0; index < count; index++)
                il.Emit(OpCodes.Ldarg, Argument(method, index));
        }

        private static ParameterDefinition Argument(MethodDefinition method, int index)
        {
            if (method.HasThis)
                return index == 0 ? method.Body.ThisParameter : method.Parameters[index - 1];
            return method.Parameters[index];
        }

        private static void EmitReplacementCall(ILProcessor il, MethodDefinition method, MethodReference call, MethodInfo replacement)
        {
            LoadArguments(il, method);
            il.Emit(OpCodes.Call, call);
            if (replacement.ReturnType == typeof(object) && method.ReturnType.MetadataType != MetadataType.Object)
                il.Emit(OpCodes.Castclass, method.ReturnType);
        }

        private static void EmitArgumentArray(ILProcessor il, ModuleDefinition module, MethodDefinition method)
        {
            il.Emit(OpCodes.Ldc_I4, method.Parameters.Count);
            il.Emit(OpCodes.Newarr, module.TypeSystem.Object);
            for (int index = 0; index < method.Parameters.Count; index++)
            {
                var type = method.Parameters[index].ParameterType;
                il.Emit(OpCodes.Dup);
                il.Emit(OpCodes.Ldc_I4, index);
                il.Emit(OpCodes.Ldarg, method.Parameters[index]);
                if (type.IsValueType)
                    il.Emit(OpCodes.Box, type);
                il.Emit(OpCodes.Stelem_Ref);
            }
        }

        /// <summary>Parses a configuration against the given targets; unknown ids fail when strict.</summary>
        public static Dictionary<string, ReplacementMode> Parse(string text, List<ReplacementTarget> targets, bool strict)
        {
            var modes = new Dictionary<string, ReplacementMode>(StringComparer.Ordinal);
            foreach (var raw in text.Split(new[] { ',', ';', '\n', '\r' }, StringSplitOptions.RemoveEmptyEntries))
            {
                string item = raw.Trim();
                if (item.Length == 0)
                    continue;
                ReplacementMode mode = ReplacementMode.Replacement;
                bool remove = false;
                if (item[0] == '-')
                {
                    remove = true;
                    item = item.Substring(1);
                }
                int equals = item.IndexOf('=');
                if (equals >= 0)
                {
                    if (remove)
                        throw new FormatException("Replacement item -" + item + " cannot have a mode.");
                    mode = ParseMode(item.Substring(equals + 1).Trim());
                    item = item.Substring(0, equals).Trim();
                }
                bool matched = false;
                foreach (var target in targets)
                {
                    if (item != "all" && item != target.Id)
                        continue;
                    matched = true;
                    if (remove)
                        modes.Remove(target.Id);
                    else
                        modes[target.Id] = mode;
                }
                if (!matched && item != "all" && strict)
                    throw new FormatException("Unknown method replacement " + item + ".");
            }
            return modes;
        }

        private static ReplacementMode ParseMode(string text)
        {
            switch (text)
            {
                case "on": return ReplacementMode.Replacement;
                case "off": return ReplacementMode.Original;
                case "shadow": return ReplacementMode.Shadow;
                case "record": return ReplacementMode.Record;
            }
            throw new FormatException("Unknown replacement mode " + text + ".");
        }

        internal static string Name(ReplacementMode mode)
        {
            switch (mode)
            {
                case ReplacementMode.Original: return "off";
                case ReplacementMode.Replacement: return "on";
                case ReplacementMode.Shadow: return "shadow";
                default: return "record";
            }
        }
    }
}
