using System;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Xml;
using Mono.Cecil;
using OpCodes = Mono.Cecil.Cil.OpCodes;
using OpenHood.Compat;

internal static class PInvokeRedirectTests
{
    [DllImport("Sims3Common", EntryPoint = "Shared", CallingConvention = CallingConvention.Cdecl,
        CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.I1)]
    private static extern bool Aliased([MarshalAs(UnmanagedType.LPStr)] string value);

    [DllImport("Sims3Common.dll", EntryPoint = "Shared")]
    private static extern int Unchanged(int value);

    [DllImport("UTFConnector.dll", EntryPoint = "OriginalOpaque")]
    private static extern Type Opaque(Array first, int unmodified, object last);

    [DllImport("kernel32.dll", EntryPoint = "Shared")]
    private static extern IntPtr Unrelated();

    public static int Main()
    {
        byte[] original = File.ReadAllBytes(typeof(PInvokeRedirectTests).Assembly.Location);
        using (var input = AssemblyDefinition.ReadAssembly(new MemoryStream(original)))
        {
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(Row(input, "Aliased", "oh_alias\t\tSims3Common\tShared")
                + Row(input, "Opaque", "\t0,1,3")));
            byte[] rewritten = PInvokeRedirect.Rewrite(original);
            Require(PInvokeRedirect.Clear(), "all adjustments applied");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var before = Find(input, "Aliased");
                var after = Find(output, "Aliased");
                Require(after.PInvokeInfo.EntryPoint == "oh_alias", "alias");
                Require(after.PInvokeInfo.Module.Name == before.PInvokeInfo.Module.Name
                    && after.PInvokeInfo.Attributes == before.PInvokeInfo.Attributes, "import flags");
                Require(after.Attributes == before.Attributes && after.ImplAttributes == before.ImplAttributes, "method flags");
                Require(after.Parameters[0].MarshalInfo.NativeType == before.Parameters[0].MarshalInfo.NativeType
                    && after.MethodReturnType.MarshalInfo.NativeType == before.MethodReturnType.MarshalInfo.NativeType,
                    "existing marshal info");
                Require(Find(output, "Unchanged").PInvokeInfo.EntryPoint == "Shared", "unselected sibling");
                Require(Find(output, "Unrelated").PInvokeInfo.EntryPoint == "Shared", "unrelated import");

                var opaque = Find(output, "Opaque");
                Require(opaque.PInvokeInfo.EntryPoint == "OriginalOpaque", "opaque-only entry point");
                Require(opaque.MethodReturnType.HasFieldMarshal && IsOpaque(opaque.MethodReturnType.MarshalInfo), "result marker");
                Require(opaque.Parameters[0].HasFieldMarshal && IsOpaque(opaque.Parameters[0].MarshalInfo), "first marker");
                Require(!opaque.Parameters[1].HasMarshalInfo, "untouched middle argument");
                Require(opaque.Parameters[2].HasFieldMarshal && IsOpaque(opaque.Parameters[2].MarshalInfo), "last marker");
            }
            RejectRewrite(input, original, "Aliased", "\t1");
            RejectRewrite(input, original, "Opaque", "\t2");
            RejectRewrite(input, original, "Opaque", "\t4");
            RejectRewrite(input, original, "Unrelated", "oh_denied");
            RejectRewrite(input, original, "Aliased", "oh_alias\t\tSims3Common\tWrong");
            RejectRewrite(input, original, "Aliased", "oh_alias\t\tUTFConnector\tShared");
            Require(Throws<FormatException>(() => PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(
                Row(input, "Opaque", "\t1,1")))), "duplicate positions rejected");
            Require(Throws<FormatException>(() => PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(
                Row(input, "Aliased", "oh_duplicate") + Row(input, "Unchanged", "oh_duplicate")))), "duplicate aliases rejected");
        }

        var marshaler = OpaqueReferenceMarshaler.GetInstance(string.Empty);
        Require(marshaler.MarshalManagedToNative(null) == IntPtr.Zero, "null argument");
        Require(marshaler.MarshalNativeToManaged(IntPtr.Zero) == null, "null result");
        Require(marshaler.MarshalNativeToManaged(new IntPtr(-1)) == null, "foreign result");
        marshaler.CleanUpNativeData(new IntPtr(-1));
        object value = new object();
        IntPtr pointer = marshaler.MarshalManagedToNative(value);
        Require(pointer != IntPtr.Zero && ReferenceEquals(marshaler.MarshalNativeToManaged(pointer), value), "live owned handle");
        marshaler.CleanUpNativeData(pointer);
        marshaler.CleanUpNativeData(pointer);
        Require(marshaler.MarshalNativeToManaged(pointer) == null, "released owned handle");
        CheckXmlResult(marshaler);
        CheckUiLocalization();
        CheckWideStringResult("CASUtils", "CASUtils_CompoundBlendGetNameImpl", 1);
        CheckWideStringResult("CASUtils", "CASUtils_PartDataGetPresetImpl", 2);
        CheckWideStringResult("UIManager", "UIManager_GetStringPropertyImpl", 2);
        CheckWideStringResult("UIManager", "UIManager_GetWorldNameMetadataImpl", 1);
        CheckWideStringResult("UIManager", "UIManager_GetWorldMetadataImpl", 6);
        CheckWideStringResult("UIManager", "UIManager_GetSaveGameMetadataImpl", 3);
        CheckWideStringResult("UIManager", "UIManager_GetCustomMusicInfoImpl", 1);
        CheckWideStringResult("UIManager", "UIManager_ComboBoxGetValueImpl", 2);
        CheckWideStringResult("UserToolUtils", "UserToolUtils_FeaturedItemGenericImpl", 9);
        CheckStorefrontArrays();
        CheckWideStringResult("UIManager", "UIManager_GridGetCellTextValueImpl", 3);
        CheckWideStringResult("CASUtils", "CASUtils_FacialBlendGetNameImpl", 1);
        CheckWideStringResult("CASUtils", "CASUtils_SimOutfitGetPartPresetImpl", 2);
        CheckWideStringResult("DownloadContent", "DownloadContent_GetExportBinPackageNamesImpl", 0);
        CheckWideStringResult("DownloadContent", "DownloadContent_GetExportBinPackageInfoImpl", 1);
        CheckWideStringResult("GameUtils", "GameUtils_WorldFileSearchGetCurrentImpl", 1);
        CheckWideStringResult("World", "World_GetWorldFileName", 0);
        CheckWideStringResult("World", "World_GetWorldNameKey", 0);
        CheckWideStringResult("World", "World_GetFloorSurfaceTypeImpl", 2);
        CheckCameraFollowEvent();
        CheckSlotNamesResult();
        CheckSlotChildrenResult();
        CheckRoomIdsResult();
        CheckColorInfoResult();
        CheckHairInjection();
        CheckRoomIdAliases();
        CheckPlacementOutputs();
        CheckRoofPositions(false);
        CheckRoofPositions(true);
        CheckStreamBuffers();
        CheckFloatArrayArgument();
        CheckCameraShake();
        CheckRouteGoalArguments();
        CheckExclusions(false);
        CheckExclusions(true);
        CheckFloatArrayResult();
        CheckPuddleBuffer();
        CheckPondIdBuffer();
        CheckRoadPlacesBuffer();
        CheckWideStringResult("UTFConnectorUIManager", "UIManager_GetStringPropertyImpl", 2, "UTFConnector.dll");
        CheckWideStringResult("UTFConnectorUIManager", "UIManager_ComboBoxGetValueImpl", 2, "utfconnector");
        CheckWideStringResult("UTFConnectorSimulator", "Simulator_CreateScriptErrorFileImpl", 1, "UTFConnector");
        CheckWideStringResult("UTFConnectorSimulator", "Simulator_CreateDnPExportFileImpl", 1);
        CheckWideStringResult("UTFConnectorSimulator", "Simulator_CreateExportFileImpl", 2);
        CheckConnectorAdapters(null);
        CheckConnectorAdapters("palette");
        CheckConnectorAdapters("thumbnail");
        CheckConnectorAdapters("reset");
        Console.WriteLine("P/Invoke adjustments passed.");
        return 0;
    }

    private static void CheckStorefrontArrays()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var owner = new TypeDefinition("ScriptCore", "UserToolUtils",
                Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            var variant = new TypeDefinition("ScriptCore", "StringFromVariantMarshaler",
                Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(owner);
            module.Types.Add(variant);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var u = module.TypeSystem.UInt32;
            var wide = module.TypeSystem.UInt64;
            var b = module.TypeSystem.Boolean;
            Action<string, TypeReference, TypeReference[]> add = (name, result, args) =>
            {
                var method = new MethodDefinition(name, Mono.Cecil.MethodAttributes.Static
                    | Mono.Cecil.MethodAttributes.PInvokeImpl, new ArrayType(result));
                method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl,
                    "UserToolUtils_" + name + "Impl", native);
                foreach (var arg in args)
                    method.Parameters.Add(new ParameterDefinition(arg));
                method.MethodReturnType.MarshalInfo = new CustomMarshalInfo { ManagedType = variant };
                method.MethodReturnType.HasFieldMarshal = true;
                owner.Methods.Add(method);
            };
            add("GetFeaturedCASItemsListFiltered", wide, new[] { u, u, u, u, b });
            add("GetFeaturedItemsListFiltered", wide, new[] { u, u, wide, wide, wide, wide, u, u });
            add("GetFeaturedItemsList", wide, new[] { u });
            add("GetFeaturedMainMenuItemsList", wide, new TypeReference[0]);
            add("GetTNSFeatureItem", wide, new TypeReference[0]);
            add("GetTNSListFeatureItems", wide, new TypeReference[0]);
            add("GetMoodletEffectTextIds", u, new[] { u, wide, u });
            add("GetMoodletEffectTextValues", u, new[] { u, wide, u });
            fixture.Write(image);
            var aliases = new StringBuilder();
            foreach (var method in owner.Methods)
                aliases.Append("ScriptCore\t").Append(method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture))
                    .Append("\toh_").Append(method.Name).Append('\n');
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(aliases.ToString()));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "featured and moodlet aliases consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                foreach (var method in output.MainModule.GetType("ScriptCore.UserToolUtils").Methods)
                {
                    var info = method.MethodReturnType.MarshalInfo as CustomMarshalInfo;
                    var cookie = method.ReturnType.FullName == "System.UInt64[]" ? "featured-items" : string.Empty;
                    Require(info != null && info.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName
                        && (info.Cookie ?? string.Empty) == cookie && method.PInvokeInfo.EntryPoint == "oh_" + method.Name,
                        "storefront array ABI " + method.Name);
                }
            }
        }
        var reader = SlotNamesMarshaler.GetInstance("featured-items");
        var buffer = Marshal.AllocCoTaskMem(3 * sizeof(int));
        Marshal.Copy(new[] { 2, -1, int.MinValue }, 0, buffer, 3);
        var ids = (ulong[])reader.MarshalNativeToManaged(buffer);
        Require(ids.Length == 1 && ids[0] == 0x80000000FFFFFFFFUL, "full featured IDs");
        var empty = Marshal.AllocCoTaskMem(sizeof(int));
        Marshal.WriteInt32(empty, 0);
        Require(((ulong[])reader.MarshalNativeToManaged(empty)).Length == 0, "empty featured list");
    }

    private static void CheckCameraFollowEvent()
    {
        var bridge = typeof(OpaqueReferenceMarshaler).Assembly.GetType("OpenHood.Compat.CameraFollowBridge", true);
        MethodInfo deliver = bridge.GetMethod("Deliver", BindingFlags.Static | BindingFlags.NonPublic);
        const ulong owner = 0xFEDCBA9876543210;
        deliver.Invoke(null, new object[] { owner, 1u });
        Require(Sims3.SimIFace.CameraController.LastOwner == owner
            && Sims3.SimIFace.CameraController.Enabled, "camera follows a 64-bit object");
        deliver.Invoke(null, new object[] { owner, 0u });
        Require(Sims3.SimIFace.CameraController.LastOwner == owner
            && !Sims3.SimIFace.CameraController.Enabled, "camera drops its object");

        MethodInfo map = bridge.GetMethod("DeliverMap", BindingFlags.Static | BindingFlags.NonPublic);
        Require((int)map.Invoke(null, new object[] { 3u, 1u }) == 1
            && Sims3.SimIFace.CameraController.MapEnabled
            && !Sims3.SimIFace.CameraController.MaxZoom, "camera enters map mode");
        Require((int)map.Invoke(null, new object[] { 4u, 1u }) == 1
            && Sims3.SimIFace.CameraController.MaxZoom, "camera reaches normal zoom limit");
        Require((int)map.Invoke(null, new object[] { 3u, 0u }) == 1
            && !Sims3.SimIFace.CameraController.MapEnabled
            && Sims3.SimIFace.CameraController.MaxZoom, "camera leaves map mode");
        Require((int)map.Invoke(null, new object[] { 4u, 0u }) == 1
            && !Sims3.SimIFace.CameraController.MaxZoom, "camera leaves normal zoom limit");
    }

    private static void CheckUiLocalization()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("UI", new Version(1, 0)), "UI.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var service = new TypeDefinition("Sims3.UI", "LocalizedStringService",
                Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(service);
            var variant = new TypeDefinition("Sims3.UI", "StringFromVariantMarshaler",
                Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(variant);
            var native = new ModuleReference("UTFConnector.dll");
            module.ModuleReferences.Add(native);
            var names = new[] { "GetLocalizedStringByUInt64", "GetLocalizedStringByString",
                "GetLocalizedStringByStringKey", "ChangeLocale" };
            for (int i = 0; i < names.Length; i++)
            {
                var method = new MethodDefinition(names[i],
                    Mono.Cecil.MethodAttributes.Static | Mono.Cecil.MethodAttributes.PInvokeImpl,
                    i == 3 ? module.TypeSystem.Void : module.TypeSystem.String);
                method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl,
                    "LocalizedStringService_" + names[i], native);
                var key = new ParameterDefinition(i == 0 ? module.TypeSystem.UInt64 : module.TypeSystem.String);
                if (i != 0)
                {
                    key.MarshalInfo = new MarshalInfo(NativeType.LPWStr);
                    key.HasFieldMarshal = true;
                }
                method.Parameters.Add(key);
                method.MethodReturnType.MarshalInfo = new CustomMarshalInfo { ManagedType = variant };
                method.MethodReturnType.HasFieldMarshal = true;
                service.Methods.Add(method);
            }
            fixture.Write(image);
            var aliases = new StringBuilder();
            foreach (var method in service.Methods)
                aliases.Append("UI\t").Append(method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture))
                    .Append("\toh_").Append(method.Name).Append('\n');
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(aliases.ToString()));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "UI localization aliases consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var methods = output.MainModule.GetType("Sims3.UI.LocalizedStringService").Methods;
                for (int i = 0; i < names.Length; i++)
                {
                    var method = methods[i];
                    Require(method.PInvokeInfo.EntryPoint == "oh_" + names[i], "UI localization alias");
                    Require(i == 0 ? method.Parameters[0].ParameterType.MetadataType == MetadataType.UInt64
                        : method.Parameters[0].MarshalInfo.NativeType == NativeType.LPWStr, "UI key ABI");
                    Require(i == 3 ? method.ReturnType.MetadataType == MetadataType.Void
                        && !method.MethodReturnType.HasMarshalInfo
                        : method.MethodReturnType.MarshalInfo.NativeType == NativeType.LPWStr, "UI result ABI");
                }
            }
        }
    }

    private static MethodDefinition ConnectorMethod(TypeDefinition owner, ModuleReference library, string entry,
        TypeReference result, params TypeReference[] arguments)
    {
        var method = new MethodDefinition(entry, Mono.Cecil.MethodAttributes.Static
            | Mono.Cecil.MethodAttributes.PInvokeImpl, result);
        method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvWinapi, entry, library);
        foreach (var argument in arguments)
            method.Parameters.Add(new ParameterDefinition(argument));
        owner.Methods.Add(method);
        return method;
    }

    private static void CheckConnectorAdapters(string invalid)
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var ts = module.TypeSystem;
            var native = new ModuleReference("UTFConnector.dll");
            var common = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            module.ModuleReferences.Add(common);
            var facade = new AssemblyNameReference("SimIFace", new Version(1, 0));
            module.AssemblyReferences.Add(facade);
            Func<string, TypeReference> face = name => new TypeReference("Sims3.SimIFace", name, module, facade);
            var ui = new TypeDefinition("ScriptCore", "UTFConnectorUIManager", Mono.Cecil.TypeAttributes.Public, ts.Object);
            var sim = new TypeDefinition("ScriptCore", "UTFConnectorSimulator", Mono.Cecil.TypeAttributes.Public, ts.Object);
            var variant = new TypeDefinition("ScriptCore", "StringFromVariantMarshaler", Mono.Cecil.TypeAttributes.Public, ts.Object);
            module.Types.Add(ui);
            module.Types.Add(sim);
            module.Types.Add(variant);
            var palette = ConnectorMethod(ui, native, "UIManager_GetColorPickerSwatchesImpl",
                new ArrayType(ts.UInt32), ts.UInt64);
            palette.MethodReturnType.MarshalInfo = invalid == "palette"
                ? (MarshalInfo)new SafeArrayMarshalInfo { ElementType = (VariantType)23 }
                : new CustomMarshalInfo { ManagedType = variant };
            palette.MethodReturnType.HasFieldMarshal = true;
            var pixel = ConnectorMethod(ui, native, "UIManager_PickPixelImpl",
                new ArrayType(ts.Single), face("ResourceKey"), ts.Single, ts.Single);
            pixel.MethodReturnType.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.R4 };
            pixel.MethodReturnType.HasFieldMarshal = true;
            ConnectorMethod(ui, native, "UIManager_GetCASThumbnailImageImpl", ts.UInt32,
                face("ResourceKey"), ts.Int32, ts.UInt32, ts.UInt32,
                invalid == "thumbnail" ? face("ThumbnailSize") : ts.Boolean,
                invalid == "thumbnail" ? ts.Boolean : face("ThumbnailSize"));
            var wrongDll = ConnectorMethod(ui, common, "UIManager_GetStringPropertyImpl", ts.String, ts.UInt32, ts.UInt32);
            wrongDll.MethodReturnType.MarshalInfo = new CustomMarshalInfo { ManagedType = variant };
            wrongDll.MethodReturnType.HasFieldMarshal = true;

            var create = ConnectorMethod(sim, native, "Simulator_CreateObjectImpl",
                ts.UInt64, ts.UInt64, ts.UInt32, ts.UInt32, new ArrayType(ts.Byte));
            create.Parameters[3].MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.None };
            create.Parameters[3].HasFieldMarshal = true;
            var keys = ConnectorMethod(sim, native, "Simulator_GetAllSimulationObjectKeysImpl", new ArrayType(ts.UInt64));
            keys.MethodReturnType.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.UI8 };
            keys.MethodReturnType.HasFieldMarshal = true;
            ConnectorMethod(sim, native, "Simulator_AppendToScriptErrorFileImpl", ts.Boolean, ts.UInt32, new ArrayType(ts.Char));
            var yield = ConnectorMethod(sim, native, "Simulator_EnableYieldAnalysis", ts.Void,
                face("YieldAnalysisTaskHandler"), face("YieldAnalysisMethodHandler"), face("YieldAnalysisCallHandler"));
            foreach (var arg in yield.Parameters)
            {
                arg.MarshalInfo = new MarshalInfo(NativeType.IntF);
                arg.HasFieldMarshal = true;
            }
            var task = ConnectorMethod(sim, native, "Simulator_GetTaskImpl", face("ITask"), ts.UInt64, ts.Boolean);
            var wait = ConnectorMethod(sim, native, "Simulator_SleepImpl", ts.Boolean, ts.UInt32);
            wait.MethodReturnType.MarshalInfo = new MarshalInfo(NativeType.I1);
            wait.MethodReturnType.HasFieldMarshal = true;
            var sleep = new MethodDefinition("Sleep", Mono.Cecil.MethodAttributes.Public, ts.Void);
            sleep.Parameters.Add(new ParameterDefinition(ts.UInt32));
            sim.Methods.Add(sleep);
            var il = sleep.Body.GetILProcessor();
            var done = il.Create(OpCodes.Ret);
            il.Emit(OpCodes.Ldarg_1);
            il.Emit(OpCodes.Call, wait);
            il.Emit(invalid == "reset" ? OpCodes.Brtrue_S : OpCodes.Brfalse_S, done);
            il.Emit(OpCodes.Newobj, new MethodReference(".ctor", ts.Void, face("ResetException")) { HasThis = true });
            il.Emit(OpCodes.Throw);
            il.Append(done);
            fixture.Write(image);
            var aliases = new StringBuilder();
            foreach (var owner in new[] { ui, sim })
                foreach (var method in owner.Methods)
                    if (method.IsPInvokeImpl)
                        aliases.Append("ScriptCore\t").Append(method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture))
                            .Append("\toh_").Append(method.Name).Append(method == task ? "\t0\t" : "\t\t")
                            .Append(method.PInvokeInfo.Module.Name).Append('\t').Append(method.PInvokeInfo.EntryPoint).Append('\n');
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(aliases.ToString()));
            if (invalid != null)
            {
                Require(Throws<InvalidOperationException>(() => PInvokeRedirect.Rewrite(image.ToArray())),
                    "reject malformed connector " + invalid);
                Require(!PInvokeRedirect.Clear(), "malformed connector aliases unconsumed");
                return;
            }
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "all connector aliases consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var images = output.MainModule.GetType(ui.FullName).Methods;
                var simulation = output.MainModule.GetType(sim.FullName).Methods;
                var swatches = (CustomMarshalInfo)images[0].MethodReturnType.MarshalInfo;
                var rgba = (CustomMarshalInfo)images[1].MethodReturnType.MarshalInfo;
                Require(swatches.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName
                    && string.IsNullOrEmpty(swatches.Cookie), "connector variant swatches use counted words");
                Require(rgba.ManagedType.FullName == typeof(FloatArrayMarshaler).FullName
                    && rgba.Cookie == "result", "connector pixel values use counted floats");
                Require(images[2].Parameters[4].ParameterType.MetadataType == MetadataType.Boolean
                    && images[2].Parameters[5].ParameterType.FullName == "Sims3.SimIFace.ThumbnailSize",
                    "the native alias receives the original managed thumbnail order");
                Require(((CustomMarshalInfo)images[3].MethodReturnType.MarshalInfo).ManagedType.FullName == variant.FullName,
                    "a connector UI declaration on the wrong module is not adapted");
                Require(((CustomMarshalInfo)simulation[0].Parameters[3].MarshalInfo).Cookie == "bytes", "connector creation bytes");
                Require(((CustomMarshalInfo)simulation[1].MethodReturnType.MarshalInfo).Cookie == "simulation-keys",
                    "connector resource keys");
                Require(((CustomMarshalInfo)simulation[2].Parameters[1].MarshalInfo).Cookie == "chars", "connector error text");
                foreach (var arg in simulation[3].Parameters)
                    Require(IsOpaque(arg.MarshalInfo), "connector yield delegate");
                Require(IsOpaque(simulation[4].MethodReturnType.MarshalInfo), "connector task result");
                Require(simulation[5].PInvokeInfo.EntryPoint == "oh_Simulator_SleepImpl"
                    && simulation[5].PInvokeInfo.Module.Name == native.Name, "connector sleep keeps module and token alias");
                var code = simulation[6].Body.Instructions;
                Require(code[2].OpCode == OpCodes.Pop
                    && code[3].OpCode == OpCodes.Ldtoken && ((TypeReference)code[3].Operand).FullName == "Sims3.SimIFace.ResetException"
                    && code[4].OpCode == OpCodes.Call && ((MethodReference)code[4].Operand).Name == "InterruptRemovedSleep"
                    && code[5].OpCode == OpCodes.Ret, "connector sleep checks for a reset after every wait");
            }
        }
    }

    private static void CheckWideStringResult(string typeName, string entryPoint, int arguments,
        string originalModule = "Sims3Common.dll")
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var ui = new TypeDefinition("ScriptCore", typeName, Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(ui);
            var variant = new TypeDefinition("ScriptCore", "StringFromVariantMarshaler",
                Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(variant);
            var native = new ModuleReference(originalModule);
            module.ModuleReferences.Add(native);
            var getter = new MethodDefinition("Get", Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, module.TypeSystem.String);
            getter.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, entryPoint, native);
            for (int i = 0; i < arguments; i++)
                getter.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
            getter.MethodReturnType.MarshalInfo = new CustomMarshalInfo { ManagedType = variant };
            getter.MethodReturnType.HasFieldMarshal = true;
            ui.Methods.Add(getter);
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + getter.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_get_string\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), entryPoint + " alias consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var method = output.MainModule.GetType("ScriptCore." + typeName).Methods[0];
                Require(method.PInvokeInfo.EntryPoint == "oh_get_string"
                    && method.MethodReturnType.MarshalInfo.NativeType == NativeType.LPWStr,
                    entryPoint + " passes through the alias as a wide result");
            }
        }
    }

    private static void CheckXmlResult(ICustomMarshaler marshaler)
    {
        var bridge = typeof(OpaqueReferenceMarshaler).Assembly.GetType("OpenHood.Compat.ResourceBridge", true);
        MethodInfo parse = bridge.GetMethod("Parse", BindingFlags.Static | BindingFlags.NonPublic);
        byte[] preamble = Encoding.Unicode.GetPreamble();
        byte[] content = Encoding.Unicode.GetBytes("<?xml version=\"1.0\" encoding=\"utf-16\"?><root>\u0416</root>");
        byte[] bytes = new byte[preamble.Length + content.Length];
        Buffer.BlockCopy(preamble, 0, bytes, 0, preamble.Length);
        Buffer.BlockCopy(content, 0, bytes, preamble.Length, content.Length);

        IntPtr result = ParseXml(parse, bytes);
        var document = marshaler.MarshalNativeToManaged(result) as XmlDocument;
        Require(document != null && document.DocumentElement.InnerText == "\u0416", "XML result retains its encoding");
        Require(marshaler.MarshalNativeToManaged(result) == null, "XML result is consumed on first read");

        IntPtr nextResult = ParseXml(parse, bytes);
        marshaler.CleanUpNativeData(result);
        Require(nextResult != result && marshaler.MarshalNativeToManaged(nextResult) is XmlDocument,
            "late cleanup cannot release a later result");
        CheckDamagedXml(marshaler, bridge, parse);

    }

    /// A document of a mod is read up to its first error, and an end tag closes
    /// the current element under any name. None of them ends the session.
    private static void CheckDamagedXml(ICustomMarshaler marshaler, Type bridge, MethodInfo parse)
    {
        foreach (string[] sample in new[]
        {
            new[] { "<a><b x='1'>t</c><d/></a>", "<a><b x=\"1\">t</b><d /></a>" },
            new[] { "<a><b x='&lt;&#65;'>t &amp; u</b><c>", "<a><b x=\"&lt;A\">t &amp; u</b><c /></a>" },
            new[] { "<?xml version='1.0'?><!-- n --><a>\n <b><![CDATA[1<2]]></b>\n <c y=></a>", "<a><b>1&lt;2</b></a>" },
            new[] { "<a><b/>&none;<c/></a>", "<a><b /></a>" },
            new[] { "<a/></a><b/>", "<a />" },
            new[] { "<a/><b/>", "<a />" },
            new[] { "<a><b/></a", "<a><b /></a>" },
            // A document type is read over and defines nothing; a reference
            // to an entity of it is an unknown one.
            new[] { "<?xml version='1.0'?>\n<!DOCTYPE a>\n<a><b/></a>", "<a><b /></a>" },
            new[] { "<!DOCTYPE a SYSTEM 'file:///c:/none.dtd'><a>1<b/></a>", "<a>1<b /></a>" },
            new[] { "<!DOCTYPE a [<!ELEMENT a (#PCDATA)> <!ENTITY x \"]>\">]><a><b/>&x;<c/></a>", "<a><b /></a>" },
            new[] { "<!DOCTYPE a [<!ENTITY x SYSTEM 'c:/windows/win.ini'>]><a>&x;</a>", "<a />" },
            new[] { "<!DOCTYPE><a/>", "" },
            new[] { "<!doctype a><a/>", "" },
            new[] { "<!DOCTYPE a [<!ENTITY x", "" },
            new[] { "not a document", "" }
        })
        {
            IntPtr result = ParseXml(parse, Encoding.UTF8.GetBytes(sample[0]));
            var document = marshaler.MarshalNativeToManaged(result) as XmlDocument;
            Require(document != null && document.OuterXml == sample[1],
                "damaged XML " + sample[0] + " gives " + (document == null ? "no document" : document.OuterXml));
        }
        byte[] latin = Encoding.GetEncoding("iso-8859-1").GetBytes(
            "<?xml version='1.0' encoding='iso-8859-1'?><!DOCTYPE a><a>\u00e9</a>");
        var accented = marshaler.MarshalNativeToManaged(ParseXml(parse, latin)) as XmlDocument;
        Require(accented != null && accented.InnerText == "\u00e9", "a document type keeps the declared encoding");
        var levels = new StringBuilder();
        while (levels.Length < 2000000)
            levels.Append("<a>");
        var watch = System.Diagnostics.Stopwatch.StartNew();
        Require(ParseXml(parse, Encoding.UTF8.GetBytes(levels.ToString())) != IntPtr.Zero
            && watch.Elapsed.TotalSeconds < 10, "a file of start tags ends the reading, not the session");
        Require(ParseXml(parse, new byte[2048001]) == IntPtr.Zero, "a longer resource has no document");
        bridge.GetMethod("CheckFailures", BindingFlags.Static | BindingFlags.NonPublic).Invoke(null, null);
    }

    private static void CheckSlotNamesResult()
    {
        var marshaler = SlotNamesMarshaler.GetInstance(string.Empty);
        Require(marshaler.MarshalNativeToManaged(IntPtr.Zero) == null, "empty slot result");
        IntPtr buffer = Marshal.AllocCoTaskMem(sizeof(uint) * 4);
        Marshal.WriteInt32(buffer, 3);
        Marshal.WriteInt32(buffer, sizeof(uint), -1);
        Marshal.WriteInt32(buffer, sizeof(uint) * 2, 0);
        Marshal.WriteInt32(buffer, sizeof(uint) * 3, 14);
        var names = (uint[])marshaler.MarshalNativeToManaged(buffer);
        Require(names.Length == 3 && names[0] == uint.MaxValue && names[1] == 0 && names[2] == 14,
            "slot result preserves order and unsigned values");
    }

    private static void CheckSlotChildrenResult()
    {
        var marshaler = SlotNamesMarshaler.GetInstance("slot-children");
        Require(marshaler.MarshalNativeToManaged(IntPtr.Zero) == null, "empty slot children");
        IntPtr buffer = Marshal.AllocCoTaskMem(5 * sizeof(int));
        Marshal.Copy(new[] { 4, 3, int.MinValue, -1, 42 }, 0, buffer, 5);
        var children = (ulong[])marshaler.MarshalNativeToManaged(buffer);
        Require(children.Length == 2 && children[0] == 0x8000000000000003UL
            && children[1] == 0x0000002AFFFFFFFFUL, "both halves of each slot child survive in order");
        IntPtr odd = Marshal.AllocCoTaskMem(sizeof(int));
        Marshal.WriteInt32(odd, 1);
        Require(Throws<MarshalDirectiveException>(() => marshaler.MarshalNativeToManaged(odd)),
            "a partial slot child is rejected");
    }

    private static void CheckHairInjection()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var cas = new TypeDefinition("ScriptCore", "CASUtils", Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            var part = new TypeDefinition("Sims3.SimIFace.CAS", "CASPart", Mono.Cecil.TypeAttributes.Public);
            var variant = new TypeDefinition("ScriptCore", "StringFromVariantMarshaler",
                Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(cas);
            module.Types.Add(part);
            module.Types.Add(variant);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var entry = new MethodDefinition("Inject", Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, module.TypeSystem.String);
            entry.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, "CASUtils_InjectHairColorsImpl", native);
            entry.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
            entry.Parameters.Add(new ParameterDefinition(part));
            entry.Parameters.Add(new ParameterDefinition(module.TypeSystem.String)
            {
                MarshalInfo = new MarshalInfo(NativeType.LPWStr), HasFieldMarshal = true
            });
            entry.Parameters.Add(new ParameterDefinition(new ArrayType(module.TypeSystem.UInt32))
            {
                MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.None }, HasFieldMarshal = true
            });
            entry.MethodReturnType.MarshalInfo = new CustomMarshalInfo { ManagedType = variant };
            entry.MethodReturnType.HasFieldMarshal = true;
            cas.Methods.Add(entry);
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + entry.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_inject\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "hair injection alias consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var method = output.MainModule.GetType("ScriptCore.CASUtils").Methods[0];
                var info = method.Parameters[3].MarshalInfo as CustomMarshalInfo;
                Require(method.MethodReturnType.MarshalInfo.NativeType == NativeType.LPWStr
                    && method.Parameters[2].MarshalInfo.NativeType == NativeType.LPWStr
                    && info != null && info.Cookie == "color-input"
                    && info.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName,
                    "hair injection receives counted colors and returns an owned wide string");
                var marshaler = SlotNamesMarshaler.GetInstance(info.Cookie);
                var data = marshaler.MarshalManagedToNative(new uint[] { 0xff000001u, 2, 3, 4 });
                try
                {
                    Require(Marshal.ReadInt32(data) == 4 && unchecked((uint)Marshal.ReadInt32(data, 4)) == 0xff000001u,
                        "hair color count and unsigned alpha");
                }
                finally { marshaler.CleanUpNativeData(data); }
            }
        }
    }

    private static void CheckColorInfoResult()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var cas = new TypeDefinition("ScriptCore", "CASUtils", Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            var key = new TypeDefinition("Sims3.SimIFace", "ResourceKey", Mono.Cecil.TypeAttributes.Public);
            module.Types.Add(cas);
            module.Types.Add(key);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var method = new MethodDefinition("ReadColor", Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, new ArrayType(module.TypeSystem.Byte));
            method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, "CASUtils_GetColorInfoBytesImpl", native);
            method.Parameters.Add(new ParameterDefinition(key));
            method.MethodReturnType.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.UI1 };
            method.MethodReturnType.HasFieldMarshal = true;
            cas.Methods.Add(method);
            var hair = new MethodDefinition("ReadHair", Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, new ArrayType(module.TypeSystem.UInt32));
            hair.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, "CASUtils_ExtractHairColorImpl", native);
            hair.Parameters.Add(new ParameterDefinition(module.TypeSystem.String)
            {
                MarshalInfo = new MarshalInfo(NativeType.LPWStr),
                HasFieldMarshal = true
            });
            hair.MethodReturnType.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.UI4 };
            hair.MethodReturnType.HasFieldMarshal = true;
            cas.Methods.Add(hair);
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_color\nScriptCore\t"
                + hair.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_hair\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "color alias consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var result = output.MainModule.GetType("ScriptCore.CASUtils").Methods[0].MethodReturnType;
                var info = result.MarshalInfo as CustomMarshalInfo;
                Require(info != null && info.Cookie == "color-bytes"
                    && info.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName, "color byte array alias");
                var colors = output.MainModule.GetType("ScriptCore.CASUtils").Methods[1];
                info = colors.MethodReturnType.MarshalInfo as CustomMarshalInfo;
                Require(info != null && string.IsNullOrEmpty(info.Cookie)
                    && info.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName
                    && colors.Parameters[0].MarshalInfo.NativeType == NativeType.LPWStr,
                    "hair colors use the unsigned word marshaler and retain the full wide string");
            }
        }
        var marshaler = SlotNamesMarshaler.GetInstance("color-bytes");
        Require(marshaler.MarshalNativeToManaged(IntPtr.Zero) == null, "absent color resource");
        var buffer = Marshal.AllocCoTaskMem(sizeof(int) + 3);
        Marshal.WriteInt32(buffer, 3);
        Marshal.Copy(new byte[] { 0, 255, 7 }, 0, IntPtr.Add(buffer, sizeof(int)), 3);
        var bytes = (byte[])marshaler.MarshalNativeToManaged(buffer);
        Require(bytes.Length == 3 && bytes[0] == 0 && bytes[1] == 255 && bytes[2] == 7, "opaque color bytes");
        var empty = Marshal.AllocCoTaskMem(sizeof(int));
        Marshal.WriteInt32(empty, 0);
        Require(((byte[])marshaler.MarshalNativeToManaged(empty)).Length == 0, "present zero-length resource");
        var bad = Marshal.AllocCoTaskMem(sizeof(int));
        Marshal.WriteInt32(bad, -1);
        Require(Throws<MarshalDirectiveException>(() => marshaler.MarshalNativeToManaged(bad)), "invalid byte count");
    }

    private static void CheckStreamBuffers()
    {
        var bytes = StreamBufferMarshaler.GetInstance("bytes");
        Require(bytes.MarshalManagedToNative(null) == IntPtr.Zero, "null stream buffer");
        var data = new byte[] { 1, 2, 3, 4 };
        var block = bytes.MarshalManagedToNative(data);
        try
        {
            Require(Marshal.ReadIntPtr(block, IntPtr.Size).ToInt32() == 4, "stream buffer count");
            Marshal.WriteByte(Marshal.ReadIntPtr(block), 2, 42);
            Require(data[2] == 42, "stream writes target the original array");
        }
        finally { bytes.CleanUpNativeData(block); }
        var chars = StreamBufferMarshaler.GetInstance("chars");
        Require(Throws<MarshalDirectiveException>(() => chars.MarshalManagedToNative(data)), "stream buffer type");
        char[] units = new[] { 'A', '\u03a9' };
        block = chars.MarshalManagedToNative(units);
        try
        {
            Require(Marshal.ReadIntPtr(block, IntPtr.Size).ToInt32() == 2
                && Marshal.ReadInt16(Marshal.ReadIntPtr(block), 2) == units[1], "UTF16 storage");
        }
        finally { chars.CleanUpNativeData(block); }
    }

    private static void CheckRoofPositions(bool above)
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var ts = module.TypeSystem;
            var world = new TypeDefinition("ScriptCore", "World", Mono.Cecil.TypeAttributes.Public, ts.Object);
            module.Types.Add(world);
            var native = new ModuleReference("Sims3Common");
            module.ModuleReferences.Add(native);
            var import = new MethodDefinition(above ? "World_FindPointsOnRoofsAbove" : "World_FindPointsOnRoofs",
                Mono.Cecil.MethodAttributes.Static | Mono.Cecil.MethodAttributes.PInvokeImpl, ts.Boolean);
            import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, import.Name, native);
            world.Methods.Add(import);
            var caller = new MethodDefinition("Request", Mono.Cecil.MethodAttributes.Static, ts.Boolean);
            world.Methods.Add(caller);
            var il = caller.Body.GetILProcessor();
            TypeReference positions = new ByReferenceType(new ArrayType(ts.Single));
            foreach (var type in new[] { ts.UInt64, above ? positions : ts.UInt32, positions })
            {
                var argument = new ParameterDefinition(type);
                if (type == positions)
                {
                    argument.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.R4 };
                    argument.HasFieldMarshal = true;
                }
                import.Parameters.Add(argument);
                var copy = new ParameterDefinition(type);
                caller.Parameters.Add(copy);
                il.Emit(Mono.Cecil.Cil.OpCodes.Ldarg, copy);
            }
            il.Emit(Mono.Cecil.Cil.OpCodes.Call, import);
            il.Emit(Mono.Cecil.Cil.OpCodes.Ret);
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + import.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_roof\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "roof alias consumed");
            using (var result = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var methods = result.MainModule.GetType("ScriptCore.World").Methods;
                var args = methods[0].Parameters;
                Require(args[2].ParameterType.FullName == "System.IntPtr&" && !args[2].HasMarshalInfo,
                    "native roof output");
                Require(methods[1].Parameters[2].ParameterType.FullName == "System.Single[]&", "managed roof output");
                if (above)
                {
                    var shape = args[1].MarshalInfo as CustomMarshalInfo;
                    Require(args[1].ParameterType.FullName == "System.Single[]" && shape != null
                        && shape.ManagedType.Name == "FloatArrayMarshaler", "borrowed roof seeds");
                }
                else
                    Require(args[1].ParameterType.MetadataType == MetadataType.UInt32, "point count");
                int loads = 0;
                int transfers = 0;
                foreach (var instruction in methods[1].Body.Instructions)
                {
                    if (instruction.OpCode == Mono.Cecil.Cil.OpCodes.Ldind_Ref) ++loads;
                    var target = instruction.Operand as MethodReference;
                    if (target != null && target.Name == "AdoptRoadValues") ++transfers;
                }
                Require(loads == (above ? 1 : 0) && transfers == 1, "one roof result, seed input only");
            }
        }
    }

    private static void CheckPlacementOutputs()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var world = new TypeDefinition("ScriptCore", "World", Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(world);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var ts = module.TypeSystem;
            var import = new MethodDefinition("World_TestObjectPlacementPE", Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, ts.Boolean);
            import.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, import.Name, native);
            world.Methods.Add(import);
            var wrapper = new MethodDefinition("Wrapper", Mono.Cecil.MethodAttributes.Static, ts.Boolean);
            world.Methods.Add(wrapper);
            var il = wrapper.Body.GetILProcessor();
            var output = new ByReferenceType(new ArrayType(ts.UInt64));
            foreach (var type in new TypeReference[] { ts.UInt64, ts.UInt32, new ByReferenceType(ts.Single),
                ts.UInt32, new ByReferenceType(ts.UInt32), output, output })
            {
                var parameter = new ParameterDefinition(type);
                if (type == output)
                {
                    parameter.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.UI8 };
                    parameter.HasFieldMarshal = true;
                }
                import.Parameters.Add(parameter);
                var copy = new ParameterDefinition(type);
                wrapper.Parameters.Add(copy);
                il.Emit(Mono.Cecil.Cil.OpCodes.Ldarg, copy);
            }
            il.Emit(Mono.Cecil.Cil.OpCodes.Call, import);
            il.Emit(Mono.Cecil.Cil.OpCodes.Ret);
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + import.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_pe\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "placement alias consumed");
            using (var result = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var methods = result.MainModule.GetType("ScriptCore.World").Methods;
                for (int i = 5; i < 7; ++i)
                {
                    Require(methods[0].Parameters[i].ParameterType.FullName == "System.IntPtr&"
                        && !methods[0].Parameters[i].HasMarshalInfo, "native placement output");
                    Require(methods[1].Parameters[i].ParameterType.FullName == "System.UInt64[]&",
                        "managed placement output remains an array");
                }
                int transfers = 0;
                foreach (var instruction in methods[1].Body.Instructions)
                {
                    var target = instruction.Operand as MethodReference;
                    if (target != null && target.Name == "AdoptPlacementValues")
                        ++transfers;
                }
                Require(transfers == 2, "one adoption per placement output");
            }
        }
    }

    private static void CheckRoomIdAliases()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var world = new TypeDefinition("ScriptCore", "World", Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            var definition = new TypeDefinition("Sims3.SimIFace", "eRoomDefinition", Mono.Cecil.TypeAttributes.Public);
            module.Types.Add(world);
            module.Types.Add(definition);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var flags = new TypeDefinition("Sims3.SimIFace", "FloorFeatureFlags", Mono.Cecil.TypeAttributes.Public);
            module.Types.Add(flags);
            foreach (string name in new[] { "GetDoorRooms", "GetConnectedRooms", "GetInsideRoomsAtLevel", "GetTilesWithFloorFeatures" })
            {
                bool tiles = name == "GetTilesWithFloorFeatures";
                var method = new MethodDefinition(name, Mono.Cecil.MethodAttributes.Static
                    | Mono.Cecil.MethodAttributes.PInvokeImpl, new ArrayType(tiles ? module.TypeSystem.UInt64 : module.TypeSystem.Int32));
                method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, "World_" + name + "Impl", native);
                method.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt64));
                if (name != "GetDoorRooms" && !tiles)
                    method.Parameters.Add(new ParameterDefinition(module.TypeSystem.Int32));
                method.Parameters.Add(new ParameterDefinition(name == "GetConnectedRooms" ? module.TypeSystem.Int32 : definition));
                if (tiles)
                {
                    method.Parameters.Add(new ParameterDefinition(flags));
                    method.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt16));
                }
                method.MethodReturnType.MarshalInfo = new SafeArrayMarshalInfo { ElementType = tiles ? VariantType.UI8 : VariantType.I4 };
                method.MethodReturnType.HasFieldMarshal = true;
                world.Methods.Add(method);
            }
            foreach (bool set in new[] { false, true })
            {
                var name = set ? "SetGameObjTuningData" : "GetGameObjTuningData";
                var method = new MethodDefinition(name, Mono.Cecil.MethodAttributes.Static
                    | Mono.Cecil.MethodAttributes.PInvokeImpl,
                    set ? module.TypeSystem.Void : new ArrayType(module.TypeSystem.Byte));
                method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, "World_" + name + "Impl", native);
                method.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt64));
                var shape = new SafeArrayMarshalInfo { ElementType = VariantType.UI1 };
                if (set)
                    method.Parameters.Add(new ParameterDefinition(new ArrayType(module.TypeSystem.Byte))
                        { MarshalInfo = shape, HasFieldMarshal = true });
                else
                {
                    method.MethodReturnType.MarshalInfo = shape;
                    method.MethodReturnType.HasFieldMarshal = true;
                }
                world.Methods.Add(method);
            }
            fixture.Write(image);
            var aliases = new StringBuilder();
            foreach (var method in world.Methods)
                aliases.Append("ScriptCore\t").Append(method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture))
                    .Append("\toh_").Append(method.Name).Append('\n');
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(aliases.ToString()));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "room aliases consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                foreach (var method in output.MainModule.GetType("ScriptCore.World").Methods)
                {
                    if (method.Name == "SetGameObjTuningData")
                    {
                        var input = method.Parameters[1].MarshalInfo as CustomMarshalInfo;
                        Require(input != null && input.Cookie == "bytes"
                            && input.ManagedType.FullName == typeof(StreamBufferMarshaler).FullName, method.Name);
                        continue;
                    }
                    var info = method.MethodReturnType.MarshalInfo as CustomMarshalInfo;
                    string cookie = method.Name == "GetGameObjTuningData" ? "stream-result"
                        : method.Name == "GetTilesWithFloorFeatures" ? "floor-tiles" : "room-ids";
                    Require(info != null && info.Cookie == cookie
                        && info.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName, method.Name);
                }
            }
        }
    }

    private static void CheckRoomIdsResult()
    {
        var marshaler = SlotNamesMarshaler.GetInstance("room-ids");
        Require(marshaler.MarshalNativeToManaged(IntPtr.Zero) == null, "empty door result");
        IntPtr buffer = Marshal.AllocCoTaskMem(sizeof(int) * 4);
        Marshal.Copy(new[] { 3, -1, 0, 5 }, 0, buffer, 4);
        var rooms = (int[])marshaler.MarshalNativeToManaged(buffer);
        Require(rooms.Length == 3 && rooms[0] == -1 && rooms[1] == 0 && rooms[2] == 5,
            "door results preserve direction and signed IDs");
        var tiles = SlotNamesMarshaler.GetInstance("floor-tiles");
        Require(tiles.MarshalNativeToManaged(IntPtr.Zero) == null, "no floor features");
        buffer = Marshal.AllocCoTaskMem(sizeof(int) * 5);
        Marshal.Copy(new[] { 4, 0x00020001, unchecked((int)0x8123ffff), 0, 0 }, 0, buffer, 5);
        var packed = (ulong[])tiles.MarshalNativeToManaged(buffer);
        Require(packed.Length == 2 && packed[0] == 0x8123ffff00020001UL && packed[1] == 0,
            "packed floor locations preserve both signed fields and a zero tile");
    }

    private static void CheckRouteGoalArguments()
    {
        var roomsMarshal = RouteRoomMarshaler.GetInstance(string.Empty);
        Require(roomsMarshal.MarshalManagedToNative(null) == IntPtr.Zero, "null room list");
        foreach (var list in new[] { new int[0], new[] { -1, 0, int.MaxValue, -1 } })
        {
            IntPtr data = roomsMarshal.MarshalManagedToNative(list);
            try
            {
                Require(Marshal.ReadInt32(data) == list.Length, "route room count");
                for (int i = 0; i < list.Length; ++i)
                    Require(Marshal.ReadInt32(data, (i + 1) * sizeof(int)) == list[i], "signed route room");
            }
            finally { roomsMarshal.CleanUpNativeData(data); }
        }
        var slotsMarshal = SlotNamesMarshaler.GetInstance("slot-input");
        Require(slotsMarshal.MarshalManagedToNative(null) == IntPtr.Zero, "null slot names");
        foreach (var list in new[] { new uint[0], new uint[] { uint.MaxValue, 0, 0x80000000, uint.MaxValue } })
        {
            IntPtr data = slotsMarshal.MarshalManagedToNative(list);
            try
            {
                Require(Marshal.ReadInt32(data) == list.Length, "route slot count");
                for (int i = 0; i < list.Length; ++i)
                    Require(unchecked((uint)Marshal.ReadInt32(data, (i + 1) * sizeof(uint))) == list[i], "unsigned route slot");
            }
            finally { slotsMarshal.CleanUpNativeData(data); }
        }
        string[] names = {
            "Route_AddPointDestination", "Route_AddLotDestination",
            "Route_AddRadialRangeDestination", "Route_SetValidRooms", "Route_AddSlotArrayDestination"
        };
        int[] counts = { 6, 5, 14, 4, 9 };
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var route = new TypeDefinition("ScriptCore", "Route", Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(route);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            for (int i = 0; i < names.Length; ++i)
            {
                bool rooms = i == 3;
                var method = new MethodDefinition(names[i], Mono.Cecil.MethodAttributes.Static
                    | Mono.Cecil.MethodAttributes.PInvokeImpl, rooms ? module.TypeSystem.Void : module.TypeSystem.Boolean);
                method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, names[i], native);
                for (int j = 0; j < counts[i]; ++j)
                {
                    bool hashes = i == 4 && j == 7;
                    if (i == 4 ? j != 5 && !hashes && j != 8 : j != (rooms ? 2 : 3))
                    {
                        method.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
                        continue;
                    }
                    var element = hashes ? module.TypeSystem.UInt32 : rooms ? module.TypeSystem.Int32 : module.TypeSystem.Single;
                    var array = new ParameterDefinition(new ArrayType(element));
                    array.MarshalInfo = new SafeArrayMarshalInfo {
                        ElementType = hashes ? VariantType.UI4 : rooms ? VariantType.I4 : VariantType.R4
                    };
                    array.HasFieldMarshal = true;
                    method.Parameters.Add(array);
                }
                route.Methods.Add(method);
            }
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + route.Methods[0].MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_point\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "route alias consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var methods = output.MainModule.GetType("ScriptCore.Route").Methods;
                for (int i = 0; i < methods.Count; i++)
                {
                    foreach (int index in i == 4 ? new[] { 5, 7, 8 } : new[] { i == 3 ? 2 : 3 })
                    {
                        var marshal = methods[i].Parameters[index].MarshalInfo as CustomMarshalInfo;
                        string expected = index == 7 ? "SlotNamesMarshaler" :
                            i == 3 ? "RouteRoomMarshaler" : "FloatArrayMarshaler";
                        Require(marshal != null && marshal.ManagedType.Name == expected
                            && (index != 7 || marshal.Cookie == "slot-input"), names[i] + " counted array " + index);
                    }
                }
            }
        }
    }

    private static void CheckExclusions(bool placement)
    {
        string entry = placement ? "World_TestObjectPlacementPQI" : "RouteManager_IsOkToIdleAtCurrentLocation";
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var manager = new TypeDefinition("ScriptCore", placement ? "World" : "RouteManager",
                Mono.Cecil.TypeAttributes.Public, module.TypeSystem.Object);
            module.Types.Add(manager);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            var method = new MethodDefinition(entry, Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, placement ? module.TypeSystem.Boolean : module.TypeSystem.UInt32);
            method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, entry, native);
            method.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt64));
            if (placement)
                method.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
            var ids = new ParameterDefinition(new ArrayType(module.TypeSystem.UInt64));
            ids.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.UI8 };
            ids.HasFieldMarshal = true;
            method.Parameters.Add(ids);
            if (placement)
            {
                foreach (string name in new[] { "Vector3", "Quaternion" })
                {
                    var value = new TypeDefinition("Sims3.SimIFace", name, Mono.Cecil.TypeAttributes.SequentialLayout,
                        module.ImportReference(typeof(ValueType)));
                    module.Types.Add(value);
                    method.Parameters.Add(new ParameterDefinition(new ByReferenceType(value)));
                }
            }
            else
            {
                method.Parameters.Add(new ParameterDefinition(module.TypeSystem.Single));
                method.Parameters.Add(new ParameterDefinition(module.TypeSystem.UInt32));
            }
            manager.Methods.Add(method);
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_exclusions\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), entry + " alias consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var arguments = output.MainModule.GetType(manager.FullName).Methods[0].Parameters;
                int index = placement ? 2 : 1;
                var info = arguments[index].MarshalInfo as CustomMarshalInfo;
                Require(info != null && info.ManagedType.FullName == typeof(SlotNamesMarshaler).FullName
                    && info.Cookie == "object-ids", entry + " exclusions use a counted UInt64 array");
                for (int i = 0; i < arguments.Count; ++i)
                    Require(i == index || !arguments[i].HasMarshalInfo, entry + " other arguments unchanged");
            }
        }

        var marshaler = SlotNamesMarshaler.GetInstance("object-ids");
        Require(marshaler.MarshalManagedToNative(null) == IntPtr.Zero, entry + " null exclusions");
        foreach (var values in new[] { new ulong[0], new ulong[] { 0, 0x8765432101234567, ulong.MaxValue, 0x8765432101234567 } })
        {
            IntPtr data = marshaler.MarshalManagedToNative(values);
            try
            {
                Require(data != IntPtr.Zero && Marshal.ReadInt32(data) == values.Length, entry + " exclusion count");
                for (int i = 0; i < values.Length; ++i)
                    Require(unchecked((ulong)Marshal.ReadInt64(data, sizeof(int) + i * sizeof(ulong))) == values[i],
                        entry + " 64-bit exclusion");
            }
            finally { marshaler.CleanUpNativeData(data); }
        }
    }

    private static void CheckCameraShake()
    {
        using (var fixture = AssemblyDefinition.CreateAssembly(
            new AssemblyNameDefinition("ScriptCore", new Version(1, 0)), "ScriptCore.dll", ModuleKind.Dll))
        using (var image = new MemoryStream())
        {
            var module = fixture.MainModule;
            var camera = new TypeDefinition("ScriptCore", "CameraController", Mono.Cecil.TypeAttributes.Public,
                module.TypeSystem.Object);
            module.Types.Add(camera);
            var native = new ModuleReference("Sims3Common.dll");
            module.ModuleReferences.Add(native);
            const string name = "Camera_Shake";
            var method = new MethodDefinition(name, Mono.Cecil.MethodAttributes.Static
                | Mono.Cecil.MethodAttributes.PInvokeImpl, module.TypeSystem.Void);
            method.PInvokeInfo = new PInvokeInfo(PInvokeAttributes.CallConvCdecl, name, native);
            method.Parameters.Add(new ParameterDefinition(module.TypeSystem.Single));
            for (int i = 0; i < 4; ++i)
            {
                var values = new ParameterDefinition(new ArrayType(module.TypeSystem.Single));
                values.MarshalInfo = new SafeArrayMarshalInfo { ElementType = VariantType.R4 };
                values.HasFieldMarshal = true;
                method.Parameters.Add(values);
            }
            camera.Methods.Add(method);
            fixture.Write(image);
            PInvokeRedirect.Configure(Encoding.UTF8.GetBytes("ScriptCore\t"
                + method.MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\toh_shake\n"));
            var rewritten = PInvokeRedirect.Rewrite(image.ToArray());
            Require(PInvokeRedirect.Clear(), "camera alias consumed");
            using (var output = AssemblyDefinition.ReadAssembly(new MemoryStream(rewritten)))
            {
                var parameters = output.MainModule.GetType("ScriptCore.CameraController").Methods[0].Parameters;
                Require(!parameters[0].HasMarshalInfo, "shake duration is a scalar");
                for (int i = 1; i <= 4; ++i)
                {
                    var marshal = parameters[i].MarshalInfo as CustomMarshalInfo;
                    Require(marshal != null && marshal.ManagedType.Name == "FloatArrayMarshaler",
                        "camera curve has a count at position " + i);
                }
            }
        }
    }

    private static void CheckFloatArrayArgument()
    {
        var marshaler = FloatArrayMarshaler.GetInstance(string.Empty);
        Require(marshaler.MarshalManagedToNative(null) == IntPtr.Zero, "null float array");
        IntPtr buffer = marshaler.MarshalManagedToNative(new[] { 0f, 1f });
        var values = new float[2];
        Marshal.Copy(IntPtr.Add(buffer, sizeof(int)), values, 0, 2);
        Require(Marshal.ReadInt32(buffer) == 2 && values[0] == 0f && values[1] == 1f,
            "float array argument carries its count and values");
        marshaler.CleanUpNativeData(buffer);
    }

    private static void CheckFloatArrayResult()
    {
        var marshaler = FloatArrayMarshaler.GetInstance("result");
        Require(marshaler.MarshalNativeToManaged(IntPtr.Zero) == null, "null float result");
        IntPtr buffer = Marshal.AllocCoTaskMem(sizeof(int) + 2 * sizeof(float));
        Marshal.WriteInt32(buffer, 2);
        Marshal.Copy(new[] { 0.5f, -1f }, 0, IntPtr.Add(buffer, sizeof(int)), 2);
        var values = (float[])marshaler.MarshalNativeToManaged(buffer);
        Require(values.Length == 2 && values[0] == 0.5f && values[1] == -1f,
            "float result carries its count and values");
        marshaler.CleanUpNativeData(buffer);
    }

    private static void CheckPuddleBuffer()
    {
        var kept = new float[3];
        Require(!PuddleBridge.Take(IntPtr.Zero, ref kept) && kept.Length == 3, "no puddles keep the array");
        IntPtr buffer = Marshal.AllocCoTaskMem(sizeof(int) + 6 * sizeof(float));
        Marshal.WriteInt32(buffer, 6);
        Marshal.Copy(new[] { 1f, 2f, 3f, 4f, 5f, 6f }, 0, IntPtr.Add(buffer, sizeof(int)), 6);
        float[] positions = kept;
        Require(PuddleBridge.Take(buffer, ref positions) && positions.Length == 6 && positions[5] == 6f,
            "puddle triples replace the array");
    }

    private static void CheckPondIdBuffer()
    {
        var kept = new uint[2];
        Require(!PondBridge.TakeIds(IntPtr.Zero, ref kept) && kept.Length == 2, "an unknown lot keeps the array");
        IntPtr empty = Marshal.AllocCoTaskMem(2 * sizeof(int));
        Marshal.WriteInt32(empty, 1);
        Marshal.WriteInt32(empty, sizeof(int), 0);
        uint[] none = kept;
        Require(PondBridge.TakeIds(empty, ref none) && none.Length == 0, "a lot without ponds gives an empty array");
        IntPtr buffer = Marshal.AllocCoTaskMem(4 * sizeof(int));
        Marshal.WriteInt32(buffer, 3);
        Marshal.WriteInt32(buffer, sizeof(int), 2);
        Marshal.WriteInt32(buffer, 2 * sizeof(int), 7);
        Marshal.WriteInt32(buffer, 3 * sizeof(int), 9);
        uint[] ids = kept;
        Require(PondBridge.TakeIds(buffer, ref ids) && ids.Length == 2 && ids[0] == 7 && ids[1] == 9,
            "pond ids replace the array");
    }

    private static void CheckRoadPlacesBuffer()
    {
        float[] positions;
        float[] rotations;
        Require(!RoadPlacesBridge.Take(IntPtr.Zero, out positions, out rotations) && positions == null
            && rotations == null, "an unsupported search gives no places");
        IntPtr few = Marshal.AllocCoTaskMem(3 * sizeof(int));
        Marshal.WriteInt32(few, 2);
        Marshal.WriteInt32(few, sizeof(int), 0);
        Marshal.WriteInt32(few, 2 * sizeof(int), 0);
        Require(!RoadPlacesBridge.Take(few, out positions, out rotations) && positions == null,
            "too few places answer false");
        IntPtr buffer = Marshal.AllocCoTaskMem((3 + 7) * sizeof(int));
        Marshal.WriteInt32(buffer, 9);
        Marshal.WriteInt32(buffer, sizeof(int), 1);
        Marshal.WriteInt32(buffer, 2 * sizeof(int), 1);
        Marshal.Copy(new[] { 1f, 2f, 3f, 0f, 0.5f, 0f, 0.75f }, 0, IntPtr.Add(buffer, 3 * sizeof(int)), 7);
        Require(RoadPlacesBridge.Take(buffer, out positions, out rotations) && positions.Length == 3
            && positions[2] == 3f && rotations.Length == 4 && rotations[1] == 0.5f && rotations[3] == 0.75f,
            "a place splits into its position and rotation");
    }

    private static IntPtr ParseXml(MethodInfo parse, byte[] bytes)
    {
        GCHandle pin = GCHandle.Alloc(bytes, GCHandleType.Pinned);
        try
        {
            return (IntPtr)parse.Invoke(null, new object[] { pin.AddrOfPinnedObject(), new UIntPtr((uint)bytes.Length), IntPtr.Zero });
        }
        finally
        {
            pin.Free();
        }
    }

    private static bool IsOpaque(MarshalInfo marshal)
    {
        var custom = marshal as CustomMarshalInfo;
        return custom != null && custom.ManagedType.FullName == typeof(OpaqueReferenceMarshaler).FullName;
    }

    private static void RejectRewrite(AssemblyDefinition input, byte[] original, string method, string fields)
    {
        PInvokeRedirect.Configure(Encoding.UTF8.GetBytes(Row(input, method, fields)));
        Require(Throws<InvalidOperationException>(() => PInvokeRedirect.Rewrite(original)), "invalid adjustment rejected");
        Require(!PInvokeRedirect.Clear(), "invalid adjustment unconsumed");
    }

    private static string Row(AssemblyDefinition assembly, string method, string fields)
    {
        return assembly.Name.Name + "\t"
            + Find(assembly, method).MetadataToken.ToInt32().ToString(CultureInfo.InvariantCulture) + "\t" + fields + "\n";
    }

    private static MethodDefinition Find(AssemblyDefinition assembly, string name)
    {
        foreach (var method in assembly.MainModule.GetType(typeof(PInvokeRedirectTests).FullName).Methods)
            if (method.Name == name)
                return method;
        throw new InvalidOperationException("Fixture method missing: " + name);
    }

    private static bool Throws<T>(Action action) where T : Exception
    {
        try
        {
            action();
            return false;
        }
        catch (T)
        {
            return true;
        }
    }

    private static void Require(bool condition, string scenario)
    {
        if (!condition)
            throw new InvalidOperationException("Synthetic P/Invoke check failed: " + scenario);
    }
}

namespace Sims3.SimIFace
{
    internal static class CameraController
    {
        internal static ulong LastOwner;
        internal static bool Enabled;
        internal static bool MapEnabled;
        internal static bool MaxZoom;

        private static void OnCameraMapViewEnabled(bool enabled)
        {
            MapEnabled = enabled;
        }

        private static void OnCameraAtMaxZoom(bool enabled)
        {
            MaxZoom = enabled;
        }

        private static void OnCameraFollowEnabled(ulong owner, bool enabled)
        {
            LastOwner = owner;
            Enabled = enabled;
        }
    }
}
