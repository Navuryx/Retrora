using System.Text.Json;
using CUE4Parse.Compression;
using CUE4Parse.Encryption.Aes;
using CUE4Parse.FileProvider;
using CUE4Parse.MappingsProvider.Usmap;
using CUE4Parse.UE4.Objects.Core.Misc;
using CUE4Parse.UE4.Assets.Exports.Texture;
using CUE4Parse.UE4.Versions;
using CUE4Parse_Conversion.Textures;

internal static class ApolloWorld
{
    private sealed record LocalActor(string Kind, string Class, string Name, double X, double Y, double Z, double Yaw);

    internal static async Task<int> Export(string paks, string output, string keysPath, string mappingPath, string manifestPath)
    {
        try
        {
            using var keys = JsonDocument.Parse(await File.ReadAllTextAsync(keysPath));
            var version = keys.RootElement.GetProperty("version").GetString();
            if (version is not ("12.00" or "12.41"))
                throw new InvalidDataException("The archive metadata must identify version 12.00 or 12.41.");
            if (!Path.GetFullPath(paks).Contains(version, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException($"Choose the installed {version} pak directory.");
            using var provider = new DefaultFileProvider(paks, SearchOption.TopDirectoryOnly,
                new VersionContainer(EGame.GAME_UE4_24), StringComparer.OrdinalIgnoreCase);
            provider.Initialize();
            await provider.MountAsync();
            provider.SubmitKey(new FGuid(), new FAesKey(keys.RootElement.GetProperty("mainKey").GetString()!));
            foreach (var key in keys.RootElement.GetProperty("dynamicKeys").EnumerateArray())
                provider.SubmitKey(new FGuid(key.GetProperty("guid").GetString()!), new FAesKey(key.GetProperty("key").GetString()!));
            if (mappingPath != "-") provider.MappingsContainer = new FileUsmapTypeMappingsProvider(mappingPath);
            OodleHelper.Initialize();
            provider.PostMount();

            const string prefix = "FortniteGame/Content/Athena/Apollo/Maps/Landscape/Apollo_Terrain_LS_";
            var tilePaths = provider.Files.Keys.Where(path => path.StartsWith(prefix, StringComparison.Ordinal)
                && path.Length == prefix.Length + 7 && path[prefix.Length] is >= 'A' and <= 'H'
                && path[prefix.Length + 1] is >= '1' and <= '8' && path.EndsWith(".umap", StringComparison.Ordinal))
                .OrderBy(path => path, StringComparer.Ordinal).ToArray();
            var absentTiles = Enumerable.Range(0, 8).SelectMany(column => Enumerable.Range(1, 8)
                .Select(row => $"{(char)('A' + column)}{row}"))
                .Where(tile => !tilePaths.Contains(prefix + tile + ".umap", StringComparer.Ordinal)).ToArray();
            if (tilePaths.Length < 56)
                throw new InvalidDataException($"Unexpected Apollo landscape tile set: {tilePaths.Length} present, {string.Join(", ", absentTiles)} absent.");

            var heights = new Dictionary<(int X, int Y), short>();
            var actors = new List<object>();
            var components = 0;
            foreach (var tilePath in tilePaths)
            {
                var exports = provider.LoadPackage(tilePath).GetExports().ToArray();
                var proxy = exports.Single(export => export.GetType().Name == "ALandscapeStreamingProxy");
                using var proxyJson = JsonDocument.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(proxy));
                var proxyProperties = proxyJson.RootElement.GetProperty("Properties");
                var offset = proxyProperties.GetProperty("LandscapeSectionOffset");
                var rootReference = proxyProperties.GetProperty("RootComponent").GetProperty("ObjectPath").GetString()!;
                var rootIndex = int.Parse(rootReference[(rootReference.LastIndexOf('.') + 1)..]);
                using var rootJson = JsonDocument.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(exports[rootIndex]));
                var rootProperties = rootJson.RootElement.GetProperty("Properties");
                var location = rootProperties.GetProperty("RelativeLocation");
                var scale = rootProperties.GetProperty("RelativeScale3D");
                if (scale.GetProperty("X").GetDouble() != 128 || scale.GetProperty("Y").GetDouble() != 128)
                    throw new InvalidDataException($"Unexpected Apollo XY scale in {tilePath}.");
                var rootX = location.GetProperty("X").GetDouble();
                var rootY = location.GetProperty("Y").GetDouble();
                var rootZ = location.GetProperty("Z").GetDouble();
                var scaleZ = scale.GetProperty("Z").GetDouble();
                var offsetX = offset.GetProperty("X").GetInt32();
                var offsetY = offset.GetProperty("Y").GetInt32();
                var tileName = Path.GetFileNameWithoutExtension(tilePath);
                var tilePackage = "/Game/" + tilePath["FortniteGame/Content/".Length..^5];
                actors.Add(new { kind = "landscape", @class = "LandscapeStreamingProxy", package = tilePackage,
                    name = proxy.Name.ToString(), world = tileName, always_loaded = true,
                    location = new[] { rootX, rootY, rootZ }, world_location = new[] { rootX, rootY, rootZ } });

                foreach (var component in exports.Where(export => export.GetType().Name == "ULandscapeComponent"))
                {
                    using var componentJson = JsonDocument.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(component));
                    var properties = componentJson.RootElement.GetProperty("Properties");
                    var reference = properties.GetProperty("HeightmapTexture").GetProperty("ObjectPath").GetString()!;
                    var textureIndex = int.Parse(reference[(reference.LastIndexOf('.') + 1)..]);
                    if (exports[textureIndex] is not UTexture2D texture)
                        throw new InvalidDataException($"Missing Apollo heightmap texture in {tilePath}.");
                    var decoded = texture.Decode() ?? throw new InvalidDataException($"Unreadable heightmap texture in {tilePath}.");
                    var size = properties.GetProperty("ComponentSizeQuads").GetInt32() + 1;
                    if (decoded.Width != size || decoded.Height != size || decoded.Data.Length != size * size * 4
                        || decoded.PixelFormat.ToString() != "PF_B8G8R8A8")
                        throw new InvalidDataException($"Unsupported Apollo heightmap texture in {tilePath}.");
                    var baseX = properties.TryGetProperty("SectionBaseX", out var sectionX) ? sectionX.GetInt32() : 0;
                    var baseY = properties.TryGetProperty("SectionBaseY", out var sectionY) ? sectionY.GetInt32() : 0;
                    for (var y = 0; y < size; y++)
                    for (var x = 0; x < size; x++)
                    {
                        var pixel = (y * size + x) * 4;
                        var encoded = (decoded.Data[pixel + 2] << 8) | decoded.Data[pixel + 1];
                        var height = (short)Math.Clamp(Math.Round(rootZ + (encoded - 32768) * scaleZ / 128.0), short.MinValue + 1, short.MaxValue);
                        var worldX = checked((int)Math.Round(rootX / 128.0) + baseX - offsetX + x);
                        var worldY = checked((int)Math.Round(rootY / 128.0) + baseY - offsetY + y);
                        var key = (worldX, worldY);
                        if (heights.TryGetValue(key, out var existing) && Math.Abs(existing - height) > 2)
                            throw new InvalidDataException($"Conflicting Apollo landscape edges at {worldX}, {worldY}.");
                        heights[key] = height;
                    }
                    components++;
                }
            }

            if (heights.Count == 0) throw new InvalidDataException("The Apollo tiles contain no height data.");
            var minX = heights.Keys.Min(point => point.X);
            var minY = heights.Keys.Min(point => point.Y);
            var nx = heights.Keys.Max(point => point.X) - minX + 1;
            var ny = heights.Keys.Max(point => point.Y) - minY + 1;
            if (nx > 4096 || ny > 4096) throw new InvalidDataException("The Apollo terrain grid is unexpectedly large.");
            await using (var stream = File.Create(output))
            const int stride = 4;
            const int seaZ = -384;
            var nnx = (nx - 1) / stride + 1;
            var nny = (ny - 1) / stride + 1;
            using (var writer = new BinaryWriter(stream))
            {
                writer.Write(System.Text.Encoding.ASCII.GetBytes("RHM1"));
                writer.Write(minX * 128f);
                writer.Write(minY * 128f);
                writer.Write(128f * stride);
                writer.Write(nnx);
                writer.Write(nny);
                for (var oy = 0; oy < nny; oy++)
                for (var ox = 0; ox < nnx; ox++)
                {
                    var h = heights.GetValueOrDefault((minX + ox * stride, minY + oy * stride), short.MinValue);
                    if (h == short.MinValue || h < seaZ)
                        writer.Write(short.MinValue);
                    else
                        writer.Write((short)Math.Clamp(h - seaZ, 0, short.MaxValue));
                    writer.Write((short)0);
                }
            }
            var foundations = ReadFoundations(provider);
            actors.AddRange(foundations);
            actors.AddRange(ReadPoiActors(provider, foundations));
            var alwaysLoaded = tilePaths.Select(path => "/Game/" + path["FortniteGame/Content/".Length..^5])
                .Prepend("/Game/Athena/Apollo/Maps/Apollo_Terrain")
                .Append("/Game/Athena/Apollo/Maps/Apollo_POI_Foundations").ToArray();
            var sourceBuild = version == "12.00" ? "++Fortnite+Release-12.00-CL-11556442" : "++Fortnite+Release-12.41-CL-12905909";
            await File.WriteAllTextAsync(manifestPath, JsonSerializer.Serialize(new
            {
                build = version, source_build = sourceBuild, sea_z_shift = -seaZ,
                coverage = "landscape_and_foundation_streamed_actors", always_loaded = alwaysLoaded, pois = Array.Empty<object>(), actors
            }, new JsonSerializerOptions { WriteIndented = true }));
            Console.WriteLine($"Exported {components} Apollo landscape components across {tilePaths.Length} tiles to {nnx} x {nny} (stride {stride}, seaZ={seaZ}); actor manifest: {manifestPath}.");
            return 0;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"Could not export Apollo terrain: {error}");
            return 1;
        }
    }

    private static object[] ReadFoundations(DefaultFileProvider provider)
    {
        const string asset = "FortniteGame/Content/Athena/Apollo/Maps/Apollo_POI_Foundations.umap";
        const string package = "/Game/Athena/Apollo/Maps/Apollo_POI_Foundations";
        var exports = provider.LoadPackage(asset).GetExports().ToArray();
        var found = new List<object>();
        foreach (var candidate in exports.Where(export => export.GetType().Name == "UObject"))
        {
            using var actorJson = JsonDocument.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(candidate));
            var actor = actorJson.RootElement;
            if (!actor.TryGetProperty("Properties", out var properties)
                || !properties.TryGetProperty("AdditionalWorlds", out var worlds)
                || worlds.ValueKind != JsonValueKind.Array || worlds.GetArrayLength() == 0)
                continue;
            var rootReference = properties.GetProperty("RootComponent").GetProperty("ObjectPath").GetString()!;
            var rootIndex = int.Parse(rootReference[(rootReference.LastIndexOf('.') + 1)..]);
            using var rootJson = JsonDocument.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(exports[rootIndex]));
            var rootProperties = rootJson.RootElement.GetProperty("Properties");
            if (!rootProperties.TryGetProperty("RelativeLocation", out var location))
                throw new InvalidDataException($"Apollo POI foundation has no location: {candidate.Name}.");
            var x = location.GetProperty("X").GetDouble();
            var y = location.GetProperty("Y").GetDouble();
            var z = location.GetProperty("Z").GetDouble();
            var yaw = rootProperties.TryGetProperty("RelativeRotation", out var rotation)
                && rotation.TryGetProperty("Yaw", out var heading) ? heading.GetDouble() : 0;
            var streamed = worlds.EnumerateArray().Select(world => world.GetProperty("AssetPathName").GetString()!.Split('.')[0]).ToArray();
            var name = candidate.Name.ToString();
            var displayName = properties.TryGetProperty("Name", out var nameProperty)
                && nameProperty.TryGetProperty("LocalizedString", out var localized) ? localized.GetString() : null;
            found.Add(new { kind = "foundation", @class = actor.GetProperty("Class").GetString(), package,
                world = "Apollo_Terrain", name, path = $"{package}.Apollo_POI_Foundations.PersistentLevel.{name}",
                display_name = displayName, always_loaded = true, additional_worlds = streamed,
                location = new[] { x, y, z }, world_location = new[] { x, y, z }, world_yaw = yaw });
        }
        if (found.Count < 60) throw new InvalidDataException($"Expected at least 60 Apollo POI foundations, found {found.Count}.");
        return found.ToArray();
    }

    private static object[] ReadPoiActors(DefaultFileProvider provider, object[] foundations)
    {
        var packages = new Dictionary<string, LocalActor[]>(StringComparer.Ordinal);
        var placed = new List<object>();
        foreach (var foundation in JsonSerializer.SerializeToElement(foundations).EnumerateArray())
        {
            var position = foundation.GetProperty("world_location").EnumerateArray().Select(value => value.GetDouble()).ToArray();
            var yaw = foundation.GetProperty("world_yaw").GetDouble();
            var radians = yaw * Math.PI / 180.0;
            var cosine = Math.Cos(radians);
            var sine = Math.Sin(radians);
            foreach (var world in foundation.GetProperty("additional_worlds").EnumerateArray())
            {
                var package = world.GetString()!;
                if (!packages.TryGetValue(package, out var localActors))
                {
                    Console.WriteLine($"Reading Apollo POI package {packages.Count + 1}: {package}");
                    localActors = ReadLocalActors(provider, package);
                    packages.Add(package, localActors);
                }
                var worldName = package[(package.LastIndexOf('/') + 1)..];
                foreach (var actor in localActors)
                {
                    var x = position[0] + actor.X * cosine - actor.Y * sine;
                    var y = position[1] + actor.X * sine + actor.Y * cosine;
                    var z = position[2] + actor.Z;
                    placed.Add(new { kind = actor.Kind, @class = actor.Class, package, world = worldName,
                        name = actor.Name, path = $"{package}.{worldName}.PersistentLevel.{actor.Name}", always_loaded = false,
                        location = new[] { actor.X, actor.Y, actor.Z }, yaw = actor.Yaw,
                        world_location = new[] { x, y, z }, world_yaw = yaw + actor.Yaw });
                }
            }
        }
        if (placed.Count < 100) throw new InvalidDataException($"Expected at least 100 placed Apollo POI actors, found {placed.Count}.");
        return placed.ToArray();
    }

    private static LocalActor[] ReadLocalActors(DefaultFileProvider provider, string package)
    {
        var asset = "FortniteGame/Content/" + package["/Game/".Length..] + ".umap";
        if (!provider.Files.ContainsKey(asset)) throw new InvalidDataException($"Apollo POI package is unavailable: {package}.");
        var exports = provider.LoadPackage(asset).GetExports().ToArray();
        var found = new List<LocalActor>();
        foreach (var candidate in exports.Where(export => export.GetType().Name == "UObject"))
        {
            var name = candidate.Name.ToString();
            var kind = name.Contains("FloorLoot", StringComparison.OrdinalIgnoreCase) ? "floorloot"
                : name.Contains("PlayerStart", StringComparison.OrdinalIgnoreCase) ? "playerstart"
                : name.StartsWith("Tiered_Chest", StringComparison.OrdinalIgnoreCase) ? "chest"
                : name.StartsWith("Tiered_Short_Ammo", StringComparison.OrdinalIgnoreCase)
                    || name.Contains("AmmoBox", StringComparison.OrdinalIgnoreCase) ? "ammobox" : null;
            if (kind is null) continue;
            using var actorJson = JsonDocument.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(candidate));
            var actor = actorJson.RootElement;
            if (!actor.TryGetProperty("Outer", out var outer)
                || outer.GetProperty("ObjectName").GetString() != $"Level'{package[(package.LastIndexOf('/') + 1)..]}:PersistentLevel'"
                || !actor.TryGetProperty("Properties", out var properties)
                || !properties.TryGetProperty("RootComponent", out var root)
                || root.ValueKind != JsonValueKind.Object)
                continue;
            var reference = root.GetProperty("ObjectPath").GetString()!;
            var rootIndex = int.Parse(reference[(reference.LastIndexOf('.') + 1)..]);
            using var rootJson = JsonDocument.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(exports[rootIndex]));
            var rootProperties = rootJson.RootElement.GetProperty("Properties");
            var x = 0.0;
            var y = 0.0;
            var z = 0.0;
            if (rootProperties.TryGetProperty("RelativeLocation", out var location))
            {
                x = location.GetProperty("X").GetDouble();
                y = location.GetProperty("Y").GetDouble();
                z = location.GetProperty("Z").GetDouble();
            }
            var yaw = rootProperties.TryGetProperty("RelativeRotation", out var rotation)
                && rotation.TryGetProperty("Yaw", out var heading) ? heading.GetDouble() : 0;
            found.Add(new LocalActor(kind, actor.GetProperty("Class").GetString()!, name, x, y, z, yaw));
        }
        return found.ToArray();
    }

    internal static async Task<int> Probe(string paks, string asset, string output, string keysPath, string mappingPath)
    {
        try
        {
            using var keys = JsonDocument.Parse(await File.ReadAllTextAsync(keysPath));
            var version = keys.RootElement.GetProperty("version").GetString();
            if (version is not ("12.00" or "12.41"))
                throw new InvalidDataException("The archive metadata must identify version 12.00 or 12.41.");
            if (!Path.GetFullPath(paks).Contains(version, StringComparison.OrdinalIgnoreCase)
                || !asset.StartsWith("FortniteGame/Content/Athena/Apollo/Maps/", StringComparison.Ordinal)
                || !asset.EndsWith(".umap", StringComparison.Ordinal))
                throw new InvalidDataException($"Choose a {version} Apollo landscape package from the installed build.");
            using var provider = new DefaultFileProvider(paks, SearchOption.TopDirectoryOnly,
                new VersionContainer(EGame.GAME_UE4_24), StringComparer.OrdinalIgnoreCase);
            provider.Initialize();
            await provider.MountAsync();
            provider.SubmitKey(new FGuid(), new FAesKey(keys.RootElement.GetProperty("mainKey").GetString()!));
            foreach (var key in keys.RootElement.GetProperty("dynamicKeys").EnumerateArray())
                provider.SubmitKey(new FGuid(key.GetProperty("guid").GetString()!), new FAesKey(key.GetProperty("key").GetString()!));
            if (mappingPath != "-") provider.MappingsContainer = new FileUsmapTypeMappingsProvider(mappingPath);
            OodleHelper.Initialize();
            provider.PostMount();
            if (!provider.Files.ContainsKey(asset))
                throw new InvalidDataException("The selected Apollo landscape package is absent.");
            var exports = provider.LoadPackage(asset).GetExports().ToArray();
            var selected = exports.Where(export => export.GetType().Name == "ULandscapeComponent").Take(4)
                .Concat(exports.Where(export => export.GetType().Name == "ALandscapeStreamingProxy").Take(1))
                .Concat(exports.Where(export => export.Name.ToString() == "RootComponent0").Take(1))
                .Concat(exports.Where(export => export.GetType().Name.Contains("LevelStreaming", StringComparison.Ordinal)).Take(4))
                .Concat(exports.Where(export => export.GetType().Name.Contains("Foundation", StringComparison.Ordinal)).Take(4));
            var samples = selected.Select(export => new
                {
                    name = export.Name.ToString(),
                    type = export.GetType().Name,
                    definition = Newtonsoft.Json.JsonConvert.SerializeObject(export, Newtonsoft.Json.Formatting.None)
                }).ToArray();
            var textures = exports.OfType<UTexture2D>().Take(4).Select(texture =>
            {
                var decoded = texture.Decode();
                return new
                {
                    name = texture.Name.ToString(),
                    width = decoded?.Width,
                    height = decoded?.Height,
                    format = decoded?.PixelFormat.ToString(),
                    first = decoded?.Data.Take(32).ToArray()
                };
            }).ToArray();
            var report = new
            {
                asset,
                exports = exports.Length,
                types = exports.GroupBy(export => export.GetType().Name).ToDictionary(group => group.Key, group => group.Count()),
                textureIndexes = exports.Select((export, index) => new { export, index }).Where(entry => entry.export is UTexture2D).Select(entry => new { entry.index, name = entry.export.Name.ToString() }).ToArray(),
                samples,
                textures
            };
            await File.WriteAllTextAsync(output, JsonSerializer.Serialize(report, new JsonSerializerOptions { WriteIndented = true }));
            Console.WriteLine($"Inspected {exports.Length} Apollo exports and {samples.Length} landscape samples.");
            return samples.Length > 0 ? 0 : 1;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine($"Could not inspect Apollo terrain: {error.Message}");
            return 1;
        }
    }
}
