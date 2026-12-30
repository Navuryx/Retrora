using CUE4Parse.FileProvider;
using CUE4Parse.Compression;
using CUE4Parse.Encryption.Aes;
using CUE4Parse.MappingsProvider.Usmap;
using CUE4Parse.UE4.IO;
using CUE4Parse.UE4.Assets.Exports.Engine;
using CUE4Parse.UE4.Assets.Exports.Texture;
using CUE4Parse.UE4.Objects.Core.Misc;
using CUE4Parse.UE4.Versions;
using System.Text.Json;
using CUE4Parse_Conversion;
using CUE4Parse_Conversion.Options;
using CUE4Parse_Conversion.Textures.BC;

if (args.Length == 7 && args[3] == "--inspect-event")
    return await WinterfestDefinitions.Run(args[0], args[1], args[2], args[4], args[5], args[6]);
if (args.Length == 7 && args[3] == "--inspect-world")
    return await WinterfestWorld.Run(args[0], args[1], args[2], args[4], args[5], args[6]);
if (args.Length == 7 && args[3] == "--export-terrain")
    return await WinterfestWorld.Run(args[0], args[1], args[2], args[4], args[5], args[6], true);
if (args.Length == 6 && args[3] == "--probe-legacy-world")
    return await ApolloWorld.Probe(args[0], args[1], args[2], args[4], args[5]);
if (args.Length == 6 && args[2] == "--legacy-world")
    return await ApolloWorld.Export(args[0], args[1], args[3], args[4], args[5]);
if (args.Length == 8 && args[3] == "--export-landscape-weights")
    return await WinterfestLandscapeWeights.Run(args[0], args[1], args[2], args[4], args[5], args[6], args[7]);
if (args.Length == 8 && args[3] == "--export-landscape-assets")
    return await WinterfestLandscapeWeights.Run(args[0], args[1], args[2], args[4], args[5], args[6], args[7], true);
if (args.Length == 7 && args[3] == "--export-world-meshes")
    return await WinterfestWorldMeshes.Run(args[0], args[1], args[2], args[4], args[5], args[6]);
if (args.Length == 7 && args[3] == "--probe-world-mesh-layout")
    return await WinterfestWorldMeshes.Run(args[0], args[1], args[2], args[4], args[5], args[6], true);
if (args.Length == 7 && args[3] == "--inspect-world-cells")
    return await WinterfestCells.Run(args[0], args[1], args[2], args[4], args[5], args[6]);
if (args.Length == 7 && args[3] == "--inspect-cell-actors")
    return await WinterfestCellActors.Run(args[0], args[1], args[2], args[4], args[5], args[6]);
if (args.Length == 7 && args[3] == "--export-cell-geometry")
    return await WinterfestCellActors.Run(args[0], args[1], args[2], args[4], args[5], args[6], true);
if (args.Length == 7 && args[3] == "--inspect-presentation")
    return await WinterfestPresentation.Run(args[0], args[1], args[2], args[4], args[5], args[6]);
if (args.Length == 7 && args[3] == "--export-presentation")
    return await WinterfestPresentation.Run(args[0], args[1], args[2], args[4], args[5], args[6], true);
if (args.Length == 7 && args[3] == "--inspect-presentation-templates")
    return await WinterfestPresentation.Run(args[0], args[1], args[2], args[4], args[5], args[6], false, true);
if (args.Length == 7 && args[3] == "--export-lobby-idle")
    return await WinterfestIdle.Run(args[0], args[1], args[2], args[4], args[5], args[6]);
if (args.Length == 7 && args[1] == "interface-fonts" && args[3] == "--export-interface-fonts" && args[6] == "GAME_UE5_4")
    return await WinterfestInterfaceFonts.Run(args[0], args[2], args[4], args[5]);

if (args.Length is not (3 or 4 or 5 or 6) || (args.Length == 4 && args[3] is not ("--verify-raw" or "--verify-event")) || (args.Length == 6 && args[5] is not ("--stream" or "--legacy")) || !Directory.Exists(args[0]) || string.IsNullOrWhiteSpace(args[1]))
{
    Console.Error.WriteLine("Usage: ModernCosmetics <pak-directory> <asset-filter-or-event-catalog> <report.json> [--verify-raw | --verify-event | keys.json mappings.usmap [--stream | --legacy]]");
    Console.Error.WriteLine("Event package inspection: ModernCosmetics <pak-directory> <event-catalog> <report.json> --inspect-event <keys.json> <mappings.usmap or -> <GAME_UE5_3 or GAME_UE5_4>");
    Console.Error.WriteLine("Original world sample: ModernCosmetics <pak-directory> <terrain-path> <report.json> --export-world-meshes <keys.json> <mappings.usmap> <GAME_UE5_3 or GAME_UE5_4>");
    Console.Error.WriteLine("Apollo world: ModernCosmetics <12.41-pak-directory> <heights.bin> --legacy-world <keys.json> <mappings.usmap or -> <map-actors.json>");
    Console.Error.WriteLine("Original cell actors: ModernCosmetics <pak-directory> <generated-cell-path> <report.json> <--inspect-cell-actors or --export-cell-geometry> <keys.json> <mappings.usmap> GAME_UE5_4");
    Console.Error.WriteLine("Original presentation: ModernCosmetics <pak-directory> <index or original-asset-path> <report.json> <--inspect-presentation or --inspect-presentation-templates or --export-presentation> <keys.json> <mappings.usmap> GAME_UE5_4");
    return 2;
}

try
{
    if (args.Length == 6 && args[5] == "--legacy") CUE4Parse.Globals.FatalObjectSerializationErrors = true;
    using var provider = new DefaultFileProvider(args[0], SearchOption.TopDirectoryOnly,
        new VersionContainer(args.Length == 6 && args[5] == "--legacy" ? EGame.GAME_UE4_24 : EGame.GAME_UE5_LATEST), StringComparer.OrdinalIgnoreCase);
    provider.Initialize();
    if (args.Length == 6 && args[5] == "--stream")
    {
        var cache = Directory.CreateDirectory(Path.Join(Path.GetDirectoryName(Path.GetFullPath(args[2])), "asta-stream-cache"));
        provider.OnDemandOptions = new IoStoreOnDemandOptions
        {
            ChunkHostUri = new Uri("https://egdownload.fastly-edge.com/"),
            ChunkCacheDirectory = cache,
            Timeout = TimeSpan.FromSeconds(30)
        };
        foreach (var toc in Directory.EnumerateFiles(args[0], "*.uondemandtoc").Order())
            await provider.RegisterVfsAsync(new IoChunkToc(toc, provider.Versions));
    }
    await provider.MountAsync();
    if (args.Length >= 5)
    {
        using var metadata = JsonDocument.Parse(await File.ReadAllTextAsync(args[3]));
        var version = metadata.RootElement.GetProperty("version").GetString();
        if (string.IsNullOrWhiteSpace(version) || !Path.GetFullPath(args[0]).Contains(version, StringComparison.Ordinal))
            throw new InvalidDataException("Key metadata must match the archive build directory.");
        if (args.Length == 6 && args[5] == "--legacy" && version is not ("12.00" or "12.41"))
            throw new InvalidDataException("Legacy cosmetic export is supported only for 12.00 / 12.41.");
        provider.SubmitKey(new FGuid(), new FAesKey(metadata.RootElement.GetProperty("mainKey").GetString()!));
        foreach (var entry in metadata.RootElement.GetProperty("dynamicKeys").EnumerateArray())
            provider.SubmitKey(new FGuid(entry.GetProperty("guid").GetString()!), new FAesKey(entry.GetProperty("key").GetString()!));
        if (args[4] != "-") provider.MappingsContainer = new FileUsmapTypeMappingsProvider(args[4]);
        OodleHelper.Initialize();
        var detexPath = Path.Join(AppContext.BaseDirectory, "Detex.dll");
        if (!File.Exists(detexPath))
        {
            using var resource = typeof(DetexHelper).Assembly.GetManifestResourceStream("CUE4Parse_Conversion.Resources.Detex.dll") ?? throw new InvalidDataException("The texture decoder is missing from the installed conversion library.");
            using var destination = new FileStream(detexPath, FileMode.CreateNew);
            resource.CopyTo(destination);
        }
        DetexHelper.Initialize(detexPath);
    }
    provider.PostMount();
    if (args.Length == 4 && args[3] == "--verify-event")
        return await VerifyEvent(provider, args[0], args[1], args[2]);
    var files = provider.Files.Values.Where(file => file.Path.Contains(args[1], StringComparison.OrdinalIgnoreCase))
        .OrderBy(file => file.Path).Select(file => new { file.Path, file.Size }).ToArray();
    var report = new
    {
        source = Path.GetFullPath(args[0]),
        filter = args[1],
        mounted = provider.MountedVfs.Select(reader => reader.Name).Order().ToArray(),
        unavailable = provider.UnloadedVfs.Select(reader => new { reader.Name, reader.IsEncrypted, keyGuid = reader.EncryptionKeyGuid.ToString() }).ToArray(),
        files
    };
    var output = Path.GetFullPath(args[2]);
    Directory.CreateDirectory(Path.GetDirectoryName(output)!);
    await File.WriteAllTextAsync(output, JsonSerializer.Serialize(report, new JsonSerializerOptions { WriteIndented = true }));
    Console.WriteLine($"Mounted {provider.MountedVfs.Count} containers; {provider.UnloadedVfs.Count} unavailable; {files.Length} matching assets.");
    if (args.Length >= 5)
    {
        var definitions = files.Where(file => file.Path.EndsWith(".uasset", StringComparison.OrdinalIgnoreCase)
            && (file.Path.Contains("/Characters/Character_", StringComparison.OrdinalIgnoreCase)
                || Path.GetFileName(file.Path).StartsWith("CP_", StringComparison.OrdinalIgnoreCase)
                || Path.GetFileName(file.Path).StartsWith("Pickaxe_", StringComparison.OrdinalIgnoreCase)
                || Path.GetFileName(file.Path).StartsWith("Weapon_Pickaxe_", StringComparison.OrdinalIgnoreCase)
                || file.Path.Contains("/Weapons/FORT_Melee/Blueprints/B_", StringComparison.OrdinalIgnoreCase))).ToArray();
        var directory = Path.ChangeExtension(output, null) + "-definitions";
        Directory.CreateDirectory(directory);
        foreach (var file in definitions)
        {
            var exports = provider.LoadPackage(file.Path).GetExports().ToArray();
            var json = Newtonsoft.Json.JsonConvert.SerializeObject(exports, Newtonsoft.Json.Formatting.Indented);
            await File.WriteAllTextAsync(Path.Join(directory, Path.GetFileNameWithoutExtension(file.Path) + ".json"), json);
        }
        Console.WriteLine($"Read {definitions.Length} character definitions.");
        if (args.Length == 6)
        {
            var session = new ExportSession { MaxDegreeOfParallelism = 2 };
            var meshes = files.Where(file => file.Path.EndsWith(".uasset", StringComparison.OrdinalIgnoreCase)
                && (file.Path.Contains("/Characters/Player/", StringComparison.OrdinalIgnoreCase)
                    || file.Path.Contains("/Weapons/FORT_Melee/", StringComparison.OrdinalIgnoreCase))
                && file.Path.Contains("/Meshes/", StringComparison.OrdinalIgnoreCase)
                && !System.Text.RegularExpressions.Regex.IsMatch(Path.GetFileName(file.Path), "_(AnimBP|CtrlRig|Physics|Skeleton|PoseAsset|CapeColliders)", System.Text.RegularExpressions.RegexOptions.IgnoreCase));
            foreach (var file in meshes)
                foreach (var mesh in provider.LoadPackage(file.Path).GetExports().OfType<USkinnedAsset>())
                    session.Add(mesh);
            foreach (var file in files.Where(file => file.Path.EndsWith(".uasset", StringComparison.OrdinalIgnoreCase) && file.Path.Contains("/Textures/Icons/", StringComparison.OrdinalIgnoreCase)))
                foreach (var texture in provider.LoadPackage(file.Path).GetExports().OfType<UTexture2D>())
                    session.Add(texture);
            var results = await session.RunAsync(Path.ChangeExtension(output, null) + "-models", new ExportOptions(meshFormat: EMeshFormat.Gltf2));
            var summary = results.Select(result => new { result.Success, result.ObjectPath, result.DiskFilePaths, error = result.Error?.ToString() }).ToArray();
            await File.WriteAllTextAsync(Path.ChangeExtension(output, null) + "-exports.json", JsonSerializer.Serialize(summary, new JsonSerializerOptions { WriteIndented = true }));
            Console.WriteLine($"Exported {results.Count(result => result.Success)} assets; {results.Count(result => !result.Success)} failed.");
            if (results.Count == 0 || results.Any(result => !result.Success))
                return 1;
        }
    }
    if (args.Length == 4)
    {
        if (files.Length != 1 || !string.Equals(files[0].Path, args[1], StringComparison.OrdinalIgnoreCase))
            throw new InvalidDataException("Raw verification requires one exact asset path.");
        OodleHelper.Initialize();
        var bytes = provider.Files[files[0].Path].Read();
        var verification = new { path = files[0].Path, bytes = bytes.Length, sha256 = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(bytes)).ToLowerInvariant() };
        await File.WriteAllTextAsync(Path.ChangeExtension(output, null) + "-raw.json", JsonSerializer.Serialize(verification, new JsonSerializerOptions { WriteIndented = true }));
        Console.WriteLine($"Verified {bytes.Length} original asset bytes.");
    }
    return files.Length == 0 ? 1 : 0;
}
catch (Exception error)
{
    Console.Error.WriteLine($"Could not inspect archive: {error}");
    return 1;
}

static async Task<int> VerifyEvent(DefaultFileProvider provider, string paks, string catalogPath, string output)
{
    if (new FileInfo(catalogPath).Length > 16 * 1024 * 1024)
        throw new InvalidDataException("Event catalog exceeds the verification size limit.");
    using var catalog = JsonDocument.Parse(await File.ReadAllTextAsync(catalogPath));
    var metadataPath = Path.GetFullPath(Path.Combine(paks, "../../..", "Cloud/cloudcontent.json"));
    using var metadata = JsonDocument.Parse(await File.ReadAllTextAsync(metadataPath));
    var build = metadata.RootElement.GetProperty("BuildVersion").GetString();
    if (build != "++Fortnite+Release-28.01-CL-30313795" || catalog.RootElement.GetProperty("source_build").GetString() != build)
        throw new InvalidDataException("The original Winterfest source and catalog must match.");
    var eventAssets = catalog.RootElement.GetProperty("event_assets");
    var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
    var results = new List<object>();
    var failures = 0;
    var decoderPath = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(output))!, "winterfest-oodle-data-shared.dll");
    OodleHelper.Initialize(decoderPath);
    if (OodleHelper.Instance is null)
        throw new InvalidDataException("Could not initialize the full original-asset decoder.");
    foreach (var group in new[] { "daily_gifts", "schedules", "quest_bundles", "actors", "presentation" })
    {
        var entries = eventAssets.GetProperty(group);
        var expected = group switch { "daily_gifts" => 14, "schedules" => 2, "quest_bundles" => 4, _ => 6 };
        if (entries.GetArrayLength() != expected)
            throw new InvalidDataException($"Incomplete original Winterfest asset group: {group}");
        foreach (var asset in entries.EnumerateArray())
        {
            var path = asset.GetProperty("path").GetString() ?? throw new InvalidDataException("Missing event asset path.");
            if (!paths.Add(path) || paths.Count > 32 || !path.StartsWith("FortniteGame/Plugins/GameFeatures/BattlePassS28_Quests/Content/", StringComparison.Ordinal)
                || !path.Contains("Winterfest", StringComparison.OrdinalIgnoreCase) || !provider.Files.TryGetValue(path, out var file)
                || file.Size != asset.GetProperty("bytes").GetInt64() || file.Size <= 0 || file.Size > 8 * 1024 * 1024)
                throw new InvalidDataException($"Invalid or unavailable Winterfest event asset: {path}");
            try
            {
                var bytes = file.Read();
                if (bytes.LongLength != file.Size)
                    throw new InvalidDataException($"Truncated Winterfest event asset: {path}");
                results.Add(new { group, path, bytes = bytes.Length, sha256 = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(bytes)).ToLowerInvariant() });
            }
            catch (Exception error)
            {
                failures++;
                results.Add(new { group, path, error = error.Message });
            }
        }
    }
    if (paths.Count != 32)
        throw new InvalidDataException("The original Winterfest event asset set is incomplete.");
    await File.WriteAllTextAsync(output, JsonSerializer.Serialize(new { source_build = build, playable = false, failures, payloads = results }, new JsonSerializerOptions { WriteIndented = true }));
    Console.WriteLine($"Verified {results.Count - failures} original Winterfest 2023 event payloads; {failures} failed.");
    return failures == 0 ? 0 : 1;
}
