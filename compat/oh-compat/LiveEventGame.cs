using System;
using System.Collections;
using System.Collections.Generic;
using System.Reflection;

namespace OpenHood.Compat
{
    // One member of the game that an event finds by name. Every member is
    // declared once in a static field, so a check against the installed
    // assemblies can resolve all of them without starting an event.
    internal sealed class LiveMember
    {
        private const BindingFlags Any = BindingFlags.Instance | BindingFlags.Static
            | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;

        internal static readonly List<LiveMember> Declared = new List<LiveMember>();

        private readonly string owner;
        private readonly string name;
        private readonly string[] parameters;

        private LiveMember(string owner, string name, string[] parameters)
        {
            this.owner = owner;
            this.name = name;
            this.parameters = parameters;
            Declared.Add(this);
        }

        // A property or a field, whichever the game declares.
        internal static LiveMember Value(string owner, string name)
        {
            return new LiveMember(owner, name, null);
        }

        // "&Type" is a parameter passed by reference, "List<Type>" a generic list.
        internal static LiveMember Method(string owner, string name, params string[] parameters)
        {
            return new LiveMember(owner, name, parameters);
        }

        internal static LiveMember Constructor(string owner, params string[] parameters)
        {
            return new LiveMember(owner, ".ctor", parameters);
        }

        public override string ToString()
        {
            return owner + "." + name + (parameters == null ? "" : "(" + string.Join(", ", parameters) + ")");
        }

        internal MemberInfo Find(LiveGame game)
        {
            var types = parameters == null ? null : Array.ConvertAll(parameters, game.Type);
            for (var level = game.Type(owner); level != null; level = level.BaseType)
            {
                MemberInfo found = types == null ? Data(level)
                    : name == ".ctor" ? level.GetConstructor(Any, null, types, null)
                    : (MemberInfo)level.GetMethod(name, Any, null, types, null);
                if (found != null)
                    return found;
                if (name == ".ctor")
                    break;
            }
            throw new MissingMemberException(ToString());
        }

        private MemberInfo Data(Type level)
        {
            foreach (var property in level.GetProperties(Any))
                if (property.Name == name && property.GetIndexParameters().Length == 0)
                    return property;
            return level.GetField(name, Any);
        }
    }

    // Reads and calls the game's assemblies for the requested events.
    internal sealed class LiveGame
    {
        private static readonly string[] Spaces =
        {
            "Sims3.Gameplay.", "Sims3.SimIFace.", "Sims3.SimIFace.CAS.", "Sims3.SimIFace.Enums.", "Sims3.UI.", "System.", ""
        };

        private static readonly LiveMember SelectedActor = LiveMember.Value("Core.PlumbBob", "SelectedActor");
        private static readonly LiveMember ActiveHousehold = LiveMember.Value("CAS.Household", "ActiveHousehold");
        private static readonly LiveMember HouseholdActors = LiveMember.Value("CAS.Household", "AllActors");
        private static readonly LiveMember SimDescriptionOf = LiveMember.Value("Actors.Sim", "SimDescription");
        private static readonly LiveMember FullName = LiveMember.Value("CAS.SimDescription", "FullName");
        private static readonly LiveMember ObjectIdOf = LiveMember.Value("Abstracts.GameObject", "ObjectId");
        private static readonly LiveMember GuidValue = LiveMember.Value("ObjectGuid", "mValue");
        private static readonly LiveMember QueryType = LiveMember.Method("Sims3.SimIFace.Queries",
            "GetObjects", "System.Type");
        private static readonly LiveMember QueryLot = LiveMember.Method("Sims3.SimIFace.Queries",
            "GetObjects", "System.Type", "UInt64");
        private static readonly LiveMember NewTask = LiveMember.Constructor("OneShotFunctionTask", "Function");
        private static readonly LiveMember AddObject = LiveMember.Method("Simulator", "AddObject", "Object");

        private readonly Assembly[] assemblies;
        private readonly object household;
        private readonly Dictionary<string, Type> types = new Dictionary<string, Type>();
        private readonly Dictionary<LiveMember, MemberInfo> members = new Dictionary<LiveMember, MemberInfo>();

        internal LiveGame(Assembly[] assemblies, object household)
        {
            this.assemblies = assemblies;
            this.household = household;
        }

        // A name without its namespace, as the table writes it.
        internal Type Type(string name)
        {
            Type found;
            if (types.TryGetValue(name, out found))
                return found;
            if (name.StartsWith("&"))
                found = Type(name.Substring(1)).MakeByRefType();
            else if (name.StartsWith("List<"))
                found = typeof(List<>).MakeGenericType(Type(name.Substring(5, name.Length - 6)));
            else
                found = Search(name);
            return types[name] = found;
        }

        private Type Search(string name)
        {
            foreach (string space in Spaces)
            {
                foreach (var assembly in assemblies)
                {
                    var found = assembly.GetType(space + name, false);
                    if (found != null)
                        return found;
                }
                var system = typeof(object).Assembly.GetType(space + name, false);
                if (system != null)
                    return system;
            }
            throw new TypeLoadException("the game's scripts have no type " + name);
        }

        internal MemberInfo Find(LiveMember member)
        {
            MemberInfo found;
            if (!members.TryGetValue(member, out found))
                members[member] = found = member.Find(this);
            return found;
        }

        internal object Get(LiveMember member, object target = null)
        {
            var found = Find(member);
            var property = found as PropertyInfo;
            return property != null ? property.GetValue(target, null) : ((FieldInfo)found).GetValue(target);
        }

        internal void Set(LiveMember member, object target, object value)
        {
            var found = Find(member);
            var property = found as PropertyInfo;
            if (property != null)
                property.SetValue(target, value, null);
            else
                ((FieldInfo)found).SetValue(target, value);
        }

        internal bool Is(LiveMember member, object target = null)
        {
            return (bool)Get(member, target);
        }

        // The name of a value stands for a value of an enumeration.
        internal object Call(LiveMember member, object target, params object[] arguments)
        {
            var method = (MethodBase)Find(member);
            var parameters = method.GetParameters();
            for (int i = 0; i < parameters.Length; i++)
                if (parameters[i].ParameterType.IsEnum && arguments[i] is string)
                    arguments[i] = Enum.Parse(parameters[i].ParameterType, (string)arguments[i]);
            var constructor = method as ConstructorInfo;
            return constructor != null ? constructor.Invoke(arguments) : method.Invoke(target, arguments);
        }

        // The game's calls may yield, so they need a script task of the game.
        internal void StartTask(MethodInfo entry)
        {
            var task = Call(NewTask, null, Delegate.CreateDelegate(Type("Function"), entry));
            Call(AddObject, null, task);
        }

        internal IEnumerable<object> Objects(string type)
        {
            return Items(Call(QueryType, null, Type(type)));
        }

        internal IEnumerable<object> Objects(string type, ulong lot)
        {
            return Items(Call(QueryLot, null, Type(type), lot));
        }

        internal static List<object> Items(object sequence)
        {
            var items = new List<object>();
            foreach (object item in (IEnumerable)sequence ?? new object[0])
                if (item != null)
                    items.Add(item);
            return items;
        }

        // The Sim the player controls, or the first one of the household.
        internal object Selected
        {
            get
            {
                object selected = Get(SelectedActor);
                if (selected != null)
                    return selected;
                var family = Family;
                return family.Count == 0 ? null : family[0];
            }
        }

        internal List<object> Family
        {
            get
            {
                // A new game gets its household in the session.
                object family = household ?? Get(ActiveHousehold);
                return family == null ? new List<object>() : Items(Get(HouseholdActors, family));
            }
        }

        internal object Description(object sim)
        {
            return Get(SimDescriptionOf, sim);
        }

        internal object Guid(object target)
        {
            return Get(ObjectIdOf, target);
        }

        // A Sim, a description of one, or another object.
        internal string Name(object value)
        {
            if (value == null)
                return "nobody";
            if (Type("CAS.SimDescription").IsInstanceOfType(value))
                return Convert.ToString(Get(FullName, value));
            string name = value.GetType().Name;
            if (Type("Actors.Sim").IsInstanceOfType(value))
            {
                object description = Description(value);
                name = description == null ? "a removed Sim" : Convert.ToString(Get(FullName, description));
            }
            return name + " 0x" + Number(value).ToString("X16");
        }

        internal ulong Number(object target)
        {
            return (ulong)Get(GuidValue, Guid(target));
        }

        internal bool IsOtherSim(object value)
        {
            return Type("Actors.Sim").IsInstanceOfType(value) && !ReferenceEquals(value, Selected);
        }

        internal static Exception Unwrap(Exception error)
        {
            while (error is TargetInvocationException && error.InnerException != null)
                error = error.InnerException;
            return error;
        }
    }
}
