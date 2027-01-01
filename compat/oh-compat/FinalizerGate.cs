using System;
using System.Collections.Generic;

namespace OpenHood.Compat
{
    /// <summary>
    /// The original collects finalizers and runs them one by one on the thread of the simulation, after
    /// the pass of the tasks. Mono runs them on a thread of its own at any moment. Each finalizer of the
    /// game therefore hands itself over here first, see AssemblyRewriter, and runs when the pass is over.
    /// </summary>
    public static class FinalizerGate
    {
        /// <summary>One finalizer, bound to its object. This keeps the object alive until it has run.</summary>
        public delegate void Finalizer();

        private static readonly object sync = new object();
        private static List<Finalizer> waiting = new List<Finalizer>();
        [ThreadStatic] private static bool draining;

        /// <summary>
        /// Keeps a finalizer for the simulation and answers true. Answers false on the thread that empties
        /// the queue: the finalizer and those of its base classes then run right there.
        /// </summary>
        public static bool Defer(Finalizer finalizer)
        {
            if (draining)
                return false;
            lock (sync)
                waiting.Add(finalizer);
            return true;
        }

        /// <summary>
        /// Runs what waits now. What comes in meanwhile belongs to the next call. As in the original, an
        /// error ends only its own finalizer. It goes to <paramref name="failed"/> with the object.
        /// </summary>
        public static void Drain(Action<object, Exception> failed)
        {
            List<Finalizer> taken;
            lock (sync)
            {
                if (waiting.Count == 0)
                    return;
                taken = waiting;
                waiting = new List<Finalizer>();
            }
            draining = true;
            try
            {
                foreach (var finalizer in taken)
                {
                    try { finalizer(); }
                    catch (Exception error) { failed(finalizer.Target, error); }
                }
            }
            finally { draining = false; }
        }
    }
}
