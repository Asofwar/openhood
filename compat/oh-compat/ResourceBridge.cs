using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Xml;

namespace OpenHood.Compat
{
    /// <summary>Parses installed XML bytes for the managed Simulator facade.</summary>
    internal static class ResourceBridge
    {
        private const int MaxXmlBytes = 2048000;
        private static readonly XmlParser parser = Parse;
        private static Exception firstFailure;

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate IntPtr XmlParser(IntPtr data, UIntPtr length, IntPtr source);

        [DllImport("OpenHoodTaskBridge", EntryPoint = "oh_xml_enable", ExactSpelling = true)]
        private static extern int EnableNative(IntPtr callback);

        internal static void Enable()
        {
            if (EnableNative(Marshal.GetFunctionPointerForDelegate(parser)) != 1)
                throw new InvalidOperationException("Unable to initialize the installed XML resource bridge.");
        }

        internal static void CheckFailures()
        {
            Exception error = Volatile.Read(ref firstFailure);
            if (error != null)
                throw new InvalidOperationException("Unable to parse an installed XML resource: " + error.GetType().FullName);
        }

        /// The encoding of the XML declaration, unless the bytes contradict it.
        private static Encoding DeclaredEncoding(byte[] bytes)
        {
            string start = Encoding.ASCII.GetString(bytes, 0, Math.Min(bytes.Length, 200));
            Match name = Regex.Match(start, "^<\\?xml[^>]*\\sencoding\\s*=\\s*['\"]([^'\"]+)");
            try
            {
                Encoding declared = name.Success ? Encoding.GetEncoding(name.Groups[1].Value) : Encoding.UTF8;
                return declared.GetString(bytes, 0, Math.Min(bytes.Length, 5)) == "<?xml" ? declared : Encoding.UTF8;
            }
            catch (ArgumentException)
            {
                return Encoding.UTF8;
            }
            catch (NotSupportedException)
            {
                return Encoding.UTF8;
            }
        }

        private static IntPtr Parse(IntPtr data, UIntPtr length, IntPtr source)
        {
            try
            {
                ulong size = length.ToUInt64();
                if (data == IntPtr.Zero || size == 0 || size > MaxXmlBytes)
                    return IntPtr.Zero;

                var bytes = new byte[(int)size];
                Marshal.Copy(data, bytes, 0, bytes.Length);
                var settings = new XmlReaderSettings
                {
                    DtdProcessing = DtdProcessing.Prohibit,
                    XmlResolver = null,
                    MaxCharactersInDocument = MaxXmlBytes
                };
                var document = new XmlDocument { XmlResolver = null };
                try
                {
                    using (var stream = new MemoryStream(bytes, false))
                    using (var reader = XmlReader.Create(stream, settings))
                        document.Load(reader);
                }
                catch (XmlException error)
                {
                    // The settings refuse every document type, also a correct one.
                    string text;
                    using (var reader = new StreamReader(new MemoryStream(bytes, false), DeclaredEncoding(bytes), true))
                        text = reader.ReadToEnd();
                    var partial = new DamagedXml(text);
                    document = partial.Read();
                    if (partial.Stopped)
                        Console.Error.WriteLine("XML_DAMAGED key=" + Marshal.PtrToStringUni(source)
                            + " error=" + error.Message.Substring(0, Math.Min(error.Message.Length, 200)));
                }
                return OpaqueReferenceMarshaler.TransferResult(document);
            }
            catch (Exception error)
            {
                Interlocked.CompareExchange(ref firstFailure, error, null);
                return IntPtr.Zero;
            }
        }
    }

    /// <summary>
    /// Reads a document that is not well-formed as the original does: up to the
    /// first error, with the elements met before it. An end tag closes the
    /// current element without a look at its name. A document type is read over:
    /// it opens no file and defines no entity.
    /// </summary>
    internal sealed class DamagedXml
    {
        private readonly string text;
        private readonly XmlDocument document = new XmlDocument { XmlResolver = null };
        private int position;
        private int depth;

        /// Adding a node walks all elements around it, so that a file of
        /// nothing but start tags would hold the session for hours.
        private const int MaxDepth = 256;

        /// Whether the reading ended before the end of the document.
        internal bool Stopped { get; private set; }

        internal DamagedXml(string text)
        {
            this.text = text;
        }

        internal XmlDocument Read()
        {
            XmlNode parent = document;
            Stopped = true;
            try
            {
                while (parent != null && position < text.Length)
                    parent = Step(parent);
                Stopped = parent != document;
            }
            catch (XmlException)
            {
                // A name that no document can hold ends the reading as well.
            }
            catch (InvalidOperationException)
            {
                // So does a second root.
            }
            return document;
        }

        /// The element that holds what follows, or nothing after an error.
        private XmlNode Step(XmlNode parent)
        {
            if (text[position] != '<')
                return AddText(parent, Unescape(Until("<") ?? Rest()));
            if (Skip("<!--"))
                return Until("-->") != null && Skip("-->") ? parent : null;
            if (Skip("<?"))
                return Until("?>") != null && Skip("?>") ? parent : null;
            if (Skip("<![CDATA["))
            {
                string data = Until("]]>");
                return data != null && Skip("]]>") ? AddText(parent, data) : null;
            }
            if (Skip("</"))
            {
                bool closed = Name() != null && Space() && Skip(">");
                depth--;
                return closed && parent != document ? parent.ParentNode : null;
            }
            if (Skip("<!"))
                return Declaration(false) ? parent : null;
            position++;
            return Element(parent);
        }

        private XmlNode Element(XmlNode parent)
        {
            string name = Name();
            if (name == null)
                return null;
            XmlElement element = document.CreateElement(name);
            while (Space() && !Skip(">"))
            {
                if (Skip("/>"))
                {
                    parent.AppendChild(element);
                    return parent;
                }
                string attribute = Name();
                if (attribute == null || !Space() || !Skip("=") || !Space() || position == text.Length)
                    return null;
                string quote = text.Substring(position, 1);
                if (quote != "'" && quote != "\"")
                    return null;
                position++;
                string value = Unescape(Until(quote));
                if (value == null || !Skip(quote))
                    return null;
                element.SetAttribute(attribute, value);
            }
            parent.AppendChild(element);
            return ++depth > MaxDepth ? null : element;
        }

        /// What follows "<!": words and quoted texts up to the end sign.
        private bool Declaration(bool nested)
        {
            string kind = Name();
            bool type = kind == "DOCTYPE" && !nested;
            if (!type && kind != "ENTITY" && kind != "ELEMENT" && kind != "ATTLIST" && kind != "NOTATION")
                return false;
            bool empty = true;
            while (Space() && position < text.Length)
            {
                if (Skip(">"))
                    return !type || !empty;
                if (type && Skip("["))
                {
                    if (!InternalSubset())
                        return false;
                    continue;
                }
                string quote = text.Substring(position, 1);
                if (quote == "'" || quote == "\"")
                {
                    position++;
                    if (Until(quote) == null)
                        return false;
                    position++;
                }
                else
                {
                    while (position < text.Length && " \t\r\n>".IndexOf(text[position]) < 0)
                        position++;
                }
                empty = false;
            }
            return false;
        }

        private bool InternalSubset()
        {
            while (position < text.Length && !Skip("]"))
            {
                if (!Skip("<!"))
                    position++;
                else if (!Declaration(true))
                    return false;
            }
            return position < text.Length;
        }

        private XmlNode AddText(XmlNode parent, string value)
        {
            if (value == null)
                return null;
            if (parent != document && value.Trim(' ', '\t', '\r', '\n').Length != 0)
                parent.AppendChild(document.CreateTextNode(value));
            return parent;
        }

        private bool Skip(string token)
        {
            if (string.CompareOrdinal(text, position, token, 0, token.Length) != 0)
                return false;
            position += token.Length;
            return true;
        }

        private bool Space()
        {
            while (position < text.Length && " \t\r\n".IndexOf(text[position]) >= 0)
                position++;
            return true;
        }

        private string Until(string token)
        {
            int end = text.IndexOf(token, position, StringComparison.Ordinal);
            if (end < 0)
                return null;
            string part = text.Substring(position, end - position);
            position = end;
            return part;
        }

        private string Rest()
        {
            string part = text.Substring(position);
            position = text.Length;
            return part;
        }

        private string Name()
        {
            int start = position;
            while (position < text.Length && " \t\r\n/>=<'\"&".IndexOf(text[position]) < 0)
                position++;
            return position == start ? null : text.Substring(start, position - start);
        }

        /// Nothing for a reference that has no meaning.
        private static string Unescape(string value)
        {
            if (value == null || value.IndexOf('&') < 0)
                return value;
            var result = new StringBuilder();
            string[] parts = value.Split('&');
            result.Append(parts[0]);
            for (int index = 1; index < parts.Length; index++)
            {
                int end = parts[index].IndexOf(';');
                string character = end < 0 ? null : Character(parts[index].Substring(0, end));
                if (character == null)
                    return null;
                result.Append(character).Append(parts[index], end + 1, parts[index].Length - end - 1);
            }
            return result.ToString();
        }

        private static string Character(string name)
        {
            switch (name)
            {
                case "lt": return "<";
                case "gt": return ">";
                case "amp": return "&";
                case "quot": return "\"";
                case "apos": return "'";
            }
            bool hexadecimal = name.StartsWith("#x", StringComparison.Ordinal);
            if (name.Length < 2 || name[0] != '#')
                return null;
            int code;
            bool number = int.TryParse(name.Substring(hexadecimal ? 2 : 1),
                hexadecimal ? System.Globalization.NumberStyles.AllowHexSpecifier : System.Globalization.NumberStyles.None,
                System.Globalization.CultureInfo.InvariantCulture, out code);
            bool valid = number && code > 0 && code <= 0x10ffff && (code < 0xd800 || code > 0xdfff);
            return valid ? char.ConvertFromUtf32(code) : null;
        }
    }
}
