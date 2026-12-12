using System;
using System.Globalization;

namespace OpenHood.Compat.Replacements
{
    /// <summary>
    /// Tuning value parsers with the number rules of the game's own runtime library:
    /// invariant culture, no exceptions, no allocations on the common path.
    /// Specs: docs/perf/replacements/ParserFunctions.*.md.
    /// </summary>
    public static class ParserReplacements
    {
        private static readonly double[] powersOfTen =
        {
            1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11,
            1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
        };

        /// <summary>
        /// Parses a float with invariant culture and every number style. A value above the
        /// largest float fails; large negative values become negative infinity. Returns
        /// <paramref name="failureValue"/> unchanged on failure.
        /// </summary>
        public static float ParseFloat(string entry, float failureValue)
        {
            if (entry == null)
                return failureValue;
            double value;
            if (!TryParsePlainDecimal(entry, out value)
                && !double.TryParse(entry, NumberStyles.Any, CultureInfo.InvariantCulture, out value))
                return failureValue;
            if (value > float.MaxValue)
                return failureValue;
            return (float)value;
        }

        // Exact fast path: an optional sign, at most 15 significant digits and at most 22
        // fraction digits. The digits fit in a double without rounding and so does the power
        // of ten, so one correctly rounded division gives the correctly rounded result.
        // Zero is left to the full parser, which decides the sign of a negative zero.
        private static bool TryParsePlainDecimal(string text, out double value)
        {
            value = 0;
            int length = text.Length;
            int index = 0;
            bool negative = false;
            if (length != 0 && (text[0] == '-' || text[0] == '+'))
            {
                negative = text[0] == '-';
                index = 1;
            }
            long mantissa = 0;
            int digits = 0;
            int fraction = -1;
            for (; index < length; index++)
            {
                char c = text[index];
                if (c >= '0' && c <= '9')
                {
                    if (mantissa != 0 || c != '0')
                    {
                        if (++digits > 15)
                            return false;
                    }
                    mantissa = mantissa * 10 + (c - '0');
                    if (fraction >= 0)
                        fraction++;
                }
                else if (c == '.' && fraction < 0)
                {
                    fraction = 0;
                }
                else
                {
                    return false;
                }
            }
            if (mantissa == 0 || fraction > 22)
                return false;
            value = fraction > 0 ? mantissa / powersOfTen[fraction] : mantissa;
            if (negative)
                value = -value;
            return true;
        }

        /// <summary>
        /// Parses a decimal integer: leading white space, one optional ASCII sign, ASCII digits,
        /// then nothing but white space. A NUL character ends the input. Overflow and empty
        /// digit runs fail. Returns <paramref name="failureValue"/> on failure.
        /// </summary>
        public static int ParseInt(string entry, int failureValue)
        {
            if (entry == null)
                return failureValue;
            int length = entry.Length;
            int index = 0;
            while (index < length && char.IsWhiteSpace(entry[index]))
                index++;
            if (index == length)
                return failureValue;
            bool negative = false;
            if (entry[index] == '+' || entry[index] == '-')
            {
                negative = entry[index] == '-';
                index++;
            }
            int value = 0;
            bool any = false;
            for (; index < length; index++)
            {
                char c = entry[index];
                if (c >= '0' && c <= '9')
                {
                    int digit = c - '0';
                    if (negative)
                    {
                        if (value < (int.MinValue + digit) / 10)
                            return failureValue;
                        value = value * 10 - digit;
                    }
                    else
                    {
                        if (value > (int.MaxValue - digit) / 10)
                            return failureValue;
                        value = value * 10 + digit;
                    }
                    any = true;
                }
                else if (c == '\0')
                {
                    break;
                }
                else if (char.IsWhiteSpace(c))
                {
                    for (index++; index < length; index++)
                        if (!char.IsWhiteSpace(entry[index]))
                            return failureValue;
                    break;
                }
                else
                {
                    return failureValue;
                }
            }
            return any ? value : failureValue;
        }

        /// <summary>
        /// True only when the input, trimmed of the game runtime's 25 white-space characters,
        /// equals "true" ignoring case. Everything else, including null, is false.
        /// </summary>
        public static bool ParseBool(string entry)
        {
            if (entry == null)
                return false;
            int start = 0;
            int end = entry.Length;
            while (start < end && IsTrimmed(entry[start]))
                start++;
            while (end > start && IsTrimmed(entry[end - 1]))
                end--;
            return end - start == 4
                && (entry[start] | 0x20) == 't'
                && (entry[start + 1] | 0x20) == 'r'
                && (entry[start + 2] | 0x20) == 'u'
                && (entry[start + 3] | 0x20) == 'e';
        }

        // The fixed trim set of the game's runtime library. It differs from char.IsWhiteSpace:
        // U+200B and U+FEFF are trimmed, U+180E, U+202F and U+205F are not.
        private static bool IsTrimmed(char c)
        {
            if (c <= ' ')
                return c == ' ' || (c >= '\t' && c <= '\r');
            switch ((int)c)
            {
                case 0x0085:
                case 0x00A0:
                case 0x1680:
                case 0x200B:
                case 0x2028:
                case 0x2029:
                case 0x3000:
                case 0xFEFF:
                    return true;
            }
            return c >= (char)0x2000 && c <= (char)0x200A;
        }
    }
}
