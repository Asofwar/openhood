using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.Reflection;
using System.Reflection.Emit;
using System.Text;

namespace OpenHood.Compat
{
    /// <summary>
    /// Times original bodies against replacements on the inputs of a record-mode log.
    /// Each side runs in a generated loop that calls the method directly, so both pay the
    /// same unboxing cost and no reflection cost.
    /// </summary>
    public static class ReplacementBench
    {
        private delegate void Loop(object[][] arguments, int rounds);

        /// <summary>
        /// Takes a UTF-8 log path and returns UTF-8 lines <c>id, calls, rounds, original ns/call,
        /// replacement ns/call, speedup</c>. Each side keeps its best of five timed passes.
        /// </summary>
        public static byte[] Run(byte[] pathUtf8)
        {
            return Encoding.UTF8.GetBytes(Run(Encoding.UTF8.GetString(pathUtf8), 200000));
        }

        /// <summary>Runs about <paramref name="callsPerPass"/> calls per side and pass.</summary>
        public static string Run(string path, int callsPerPass)
        {
            var stats = new SortedDictionary<string, long[]>(StringComparer.Ordinal);
            var byTarget = new SortedDictionary<string, List<RecordedCall>>(StringComparer.Ordinal);
            foreach (var call in ReplacementReplay.Load(path, stats))
            {
                List<RecordedCall> calls;
                if (!byTarget.TryGetValue(call.Target.Id, out calls))
                    byTarget.Add(call.Target.Id, calls = new List<RecordedCall>());
                calls.Add(call);
            }
            var report = new StringBuilder();
            foreach (var entry in byTarget)
            {
                var calls = entry.Value;
                var arguments = new object[calls.Count][];
                for (int index = 0; index < arguments.Length; index++)
                    arguments[index] = calls[index].Arguments;
                var original = Build(calls[0].Original, calls[0].Original);
                var replacement = Build(calls[0].Target.Replacement, calls[0].Original);
                int rounds = Math.Max(1, callsPerPass / arguments.Length);
                original(arguments, 1);
                replacement(arguments, 1);
                double best = double.MaxValue, bestReplacement = double.MaxValue;
                for (int pass = 0; pass < 5; pass++)
                {
                    best = Math.Min(best, Time(original, arguments, rounds));
                    bestReplacement = Math.Min(bestReplacement, Time(replacement, arguments, rounds));
                }
                double perCall = (double)arguments.Length * rounds;
                report.Append(entry.Key).Append('\t')
                    .Append(arguments.Length.ToString(CultureInfo.InvariantCulture)).Append('\t')
                    .Append(rounds.ToString(CultureInfo.InvariantCulture)).Append('\t')
                    .Append((best / perCall).ToString("0.0", CultureInfo.InvariantCulture)).Append('\t')
                    .Append((bestReplacement / perCall).ToString("0.0", CultureInfo.InvariantCulture)).Append('\t')
                    .Append((best / Math.Max(bestReplacement, 1e-9)).ToString("0.00", CultureInfo.InvariantCulture)).Append('\n');
            }
            return report.ToString();
        }

        private static double Time(Loop loop, object[][] arguments, int rounds)
        {
            var watch = Stopwatch.StartNew();
            loop(arguments, rounds);
            watch.Stop();
            return watch.Elapsed.TotalMilliseconds * 1000000.0;
        }

        // The argument types come from the original method so that enum and game types unbox
        // the same way on both sides.
        private static Loop Build(MethodInfo method, MethodInfo shape)
        {
            var parameters = shape.GetParameters();
            var loop = new DynamicMethod("bench_" + method.Name, typeof(void),
                new[] { typeof(object[][]), typeof(int) }, typeof(ReplacementBench).Module, true);
            var il = loop.GetILGenerator();
            var round = il.DeclareLocal(typeof(int));
            var index = il.DeclareLocal(typeof(int));
            var roundCheck = il.DefineLabel();
            var roundBody = il.DefineLabel();
            var callCheck = il.DefineLabel();
            var callBody = il.DefineLabel();

            il.Emit(OpCodes.Ldc_I4_0);
            il.Emit(OpCodes.Stloc, round);
            il.Emit(OpCodes.Br, roundCheck);
            il.MarkLabel(roundBody);
            il.Emit(OpCodes.Ldc_I4_0);
            il.Emit(OpCodes.Stloc, index);
            il.Emit(OpCodes.Br, callCheck);
            il.MarkLabel(callBody);
            for (int position = 0; position < parameters.Length; position++)
            {
                il.Emit(OpCodes.Ldarg_0);
                il.Emit(OpCodes.Ldloc, index);
                il.Emit(OpCodes.Ldelem_Ref);
                il.Emit(OpCodes.Ldc_I4, position);
                il.Emit(OpCodes.Ldelem_Ref);
                var type = parameters[position].ParameterType;
                if (type.IsValueType)
                    il.Emit(OpCodes.Unbox_Any, type);
                else if (type != typeof(object))
                    il.Emit(OpCodes.Castclass, type);
            }
            il.Emit(OpCodes.Call, method);
            if (method.ReturnType != typeof(void))
                il.Emit(OpCodes.Pop);
            il.Emit(OpCodes.Ldloc, index);
            il.Emit(OpCodes.Ldc_I4_1);
            il.Emit(OpCodes.Add);
            il.Emit(OpCodes.Stloc, index);
            il.MarkLabel(callCheck);
            il.Emit(OpCodes.Ldloc, index);
            il.Emit(OpCodes.Ldarg_0);
            il.Emit(OpCodes.Ldlen);
            il.Emit(OpCodes.Conv_I4);
            il.Emit(OpCodes.Blt, callBody);
            il.Emit(OpCodes.Ldloc, round);
            il.Emit(OpCodes.Ldc_I4_1);
            il.Emit(OpCodes.Add);
            il.Emit(OpCodes.Stloc, round);
            il.MarkLabel(roundCheck);
            il.Emit(OpCodes.Ldloc, round);
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Blt, roundBody);
            il.Emit(OpCodes.Ret);
            return (Loop)loop.CreateDelegate(typeof(Loop));
        }
    }
}
