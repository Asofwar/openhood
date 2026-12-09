using System.Collections;
using System.Collections.Generic;

namespace Sims3.Collections
{
    /// <summary>An indexed priority queue in increasing key order.</summary>
    public sealed class PriorityQueue : IEnumerable
    {
        private readonly List<Entry> items = new List<Entry>();

        /// <summary>Creates an empty queue.</summary>
        public PriorityQueue() { }

        /// <summary>Gets the number of queued values.</summary>
        public int Count { get { return items.Count; } }

        /// <summary>Gets the value at the given sorted position.</summary>
        public object this[int index] { get { return items[index].Value; } }

        /// <summary>Inserts a value after any existing values with the same priority.</summary>
        public void Add(long priority, object value)
        {
            int begin = 0;
            int end = items.Count;
            while (begin < end)
            {
                int middle = begin + (end - begin) / 2;
                if (items[middle].Priority <= priority)
                    begin = middle + 1;
                else
                    end = middle;
            }
            items.Insert(begin, new Entry(priority, value));
        }

        /// <summary>Removes and returns the value at the given sorted position.</summary>
        public object RemoveAt(int index)
        {
            object value = items[index].Value;
            items.RemoveAt(index);
            return value;
        }

        /// <summary>Enumerates values in sorted order.</summary>
        public IEnumerator GetEnumerator()
        {
            foreach (Entry item in items)
                yield return item.Value;
        }

        private struct Entry
        {
            internal readonly long Priority;
            internal readonly object Value;

            internal Entry(long priority, object value)
            {
                Priority = priority;
                Value = value;
            }
        }
    }
}
