using System.IO;
using System.Net;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text.Json;

namespace EonRS.Launcher.Services;

/// <summary>Why a hub download was refused. <see cref="Code"/> is one of
/// not_https, too_large, hash_mismatch, http_error, bad_list.</summary>
public sealed class HubDownloadException(string code, string message) : Exception(message)
{
    public string Code { get; } = code;
}

/// <summary>One entry of the oras-modkit hub's resolved.json.</summary>
public sealed record HubMod(
    string Key, string Repo, string Url, string Status, string Reason,
    string Id, string Name, string Author, string Version, string Game,
    IReadOnlyList<string> Types, string Description, IReadOnlyList<string> Dependencies,
    string License, string Release, string ReleaseUrl, string Download, long Size, string Sha256,
    IReadOnlyList<string> Warnings)
{
    public bool IsOk => Status == "ok";
}

public sealed record HubList(DateTimeOffset? Updated, IReadOnlyDictionary<string, string> WarningTexts, IReadOnlyList<HubMod> Mods);

/// <summary>
/// Reads the community hub list and downloads mod packages. https only (every redirect is
/// checked too), no cookies, no credentials, a size cap, and the SHA-256 from the list is
/// checked before the file is handed on. No telemetry: the only requests are the list and the
/// package the player chose to install.
/// </summary>
public sealed class ModHubClient : IDisposable
{
    public const string DefaultListUrl = "https://lovinitvernon.github.io/oras-modkit/hub/resolved.json";
    public const long MaxPackageBytes = 64L * 1024 * 1024; // oras-modkit tools/hub.py MAX_PACKAGE
    public const long MaxListBytes = 8L * 1024 * 1024;
    private const int MaxRedirects = 5;

    private readonly HttpClient _http;

    public ModHubClient() : this(new SocketsHttpHandler
    {
        UseCookies = false,
        AllowAutoRedirect = false, // followed by hand so every hop is checked for https
        Credentials = null,
        PreAuthenticate = false,
        UseProxy = true,
        AutomaticDecompression = DecompressionMethods.None,
        ConnectTimeout = TimeSpan.FromSeconds(15),
    })
    { }

    public ModHubClient(HttpMessageHandler handler)
    {
        _http = new HttpClient(handler, disposeHandler: true) { Timeout = TimeSpan.FromMinutes(5) };
        _http.DefaultRequestHeaders.UserAgent.ParseAdd("eonRS-Launcher");
    }

    public static Uri RequireHttps(string url)
    {
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri))
            throw new HubDownloadException("not_https", $"`{url}` is not a web address.");
        if (uri.Scheme != Uri.UriSchemeHttps)
            throw new HubDownloadException("not_https", $"Refusing {uri.Scheme}:// — mods are only downloaded over https.");
        return uri;
    }

    private async Task<HttpResponseMessage> GetAsync(Uri uri, CancellationToken ct)
    {
        for (var hop = 0; ; hop++)
        {
            using var req = new HttpRequestMessage(HttpMethod.Get, uri);
            var res = await _http.SendAsync(req, HttpCompletionOption.ResponseHeadersRead, ct).ConfigureAwait(false);
            var code = (int)res.StatusCode;
            if (code is >= 300 and < 400 && res.Headers.Location is { } loc)
            {
                res.Dispose();
                if (hop >= MaxRedirects)
                    throw new HubDownloadException("http_error", "Too many redirects.");
                uri = RequireHttps(new Uri(uri, loc).ToString());
                continue;
            }
            if (!res.IsSuccessStatusCode)
            {
                res.Dispose();
                throw new HubDownloadException("http_error", $"The server answered {code} {res.ReasonPhrase}.");
            }
            return res;
        }
    }

    /// <summary>Copy the body into <paramref name="dest"/>, refusing more than <paramref name="max"/> bytes.</summary>
    private static async Task<long> CopyCappedAsync(HttpResponseMessage res, Stream dest, long max, CancellationToken ct)
    {
        if (res.Content.Headers.ContentLength is long declared && declared > max)
            throw new HubDownloadException("too_large", $"The package is {declared / (1024 * 1024)} MB, over the {max / (1024 * 1024)} MB limit.");
        await using var body = await res.Content.ReadAsStreamAsync(ct).ConfigureAwait(false);
        var buf = new byte[81920];
        long total = 0;
        int n;
        while ((n = await body.ReadAsync(buf, ct).ConfigureAwait(false)) > 0)
        {
            total += n;
            if (total > max)
                throw new HubDownloadException("too_large", $"The package is over the {max / (1024 * 1024)} MB limit.");
            await dest.WriteAsync(buf.AsMemory(0, n), ct).ConfigureAwait(false);
        }
        return total;
    }

    /// <summary>Fetch and parse the hub list. A local path is accepted too (for testing and screenshots).</summary>
    public async Task<HubList> FetchListAsync(string source, CancellationToken ct = default)
    {
        byte[] bytes;
        if (File.Exists(source))
        {
            bytes = await File.ReadAllBytesAsync(source, ct).ConfigureAwait(false);
        }
        else
        {
            using var res = await GetAsync(RequireHttps(source), ct).ConfigureAwait(false);
            using var ms = new MemoryStream();
            await CopyCappedAsync(res, ms, MaxListBytes, ct).ConfigureAwait(false);
            bytes = ms.ToArray();
        }
        return ParseList(bytes);
    }

    public static HubList ParseList(ReadOnlySpan<byte> json)
    {
        JsonDocument doc;
        try { doc = JsonDocument.Parse(json.ToArray()); }
        catch (JsonException e) { throw new HubDownloadException("bad_list", $"The hub list is not valid JSON: {e.Message}"); }
        using (doc)
        {
            var root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object)
                throw new HubDownloadException("bad_list", "The hub list is not a JSON object.");
            var texts = new Dictionary<string, string>();
            if (root.TryGetProperty("warnings", out var w) && w.ValueKind == JsonValueKind.Object)
                foreach (var p in w.EnumerateObject())
                    if (p.Value.ValueKind == JsonValueKind.String)
                        texts[p.Name] = p.Value.GetString() ?? "";
            DateTimeOffset? updated = root.TryGetProperty("updated", out var u) && u.ValueKind == JsonValueKind.String
                && DateTimeOffset.TryParse(u.GetString(), out var dt) ? dt : null;
            var mods = new List<HubMod>();
            if (root.TryGetProperty("mods", out var arr) && arr.ValueKind == JsonValueKind.Array)
                foreach (var m in arr.EnumerateArray())
                    if (m.ValueKind == JsonValueKind.Object)
                        mods.Add(new HubMod(
                            Str(m, "key"), Str(m, "repo"), Str(m, "url"), Str(m, "status"), Str(m, "reason"),
                            Str(m, "id"), Str(m, "name"), Str(m, "author"), Str(m, "version"), Str(m, "game"),
                            Strings(m, "types"), Str(m, "description"), Strings(m, "dependencies"),
                            Str(m, "license"), Str(m, "release"), Str(m, "release_url"), Str(m, "download"),
                            m.TryGetProperty("size", out var sz) && sz.TryGetInt64(out var szv) ? szv : 0,
                            Str(m, "sha256"), Strings(m, "warnings")));
            return new HubList(updated, texts, mods);
        }
    }

    /// <summary>
    /// Download <paramref name="url"/> to <paramref name="destPath"/> and check its SHA-256.
    /// The file is written next to the destination and only moved into place once it passed;
    /// on any failure nothing is left behind.
    /// </summary>
    public async Task DownloadVerifiedAsync(string url, string sha256, string destPath, long maxBytes = MaxPackageBytes, CancellationToken ct = default)
    {
        var uri = RequireHttps(url);
        var want = sha256.Trim().ToLowerInvariant();
        if (want.Length != 64 || !want.All(Uri.IsHexDigit))
            throw new HubDownloadException("hash_mismatch", "The hub list gives no valid SHA-256 for this package.");
        var part = destPath + ".part";
        try
        {
            using (var res = await GetAsync(uri, ct).ConfigureAwait(false))
            await using (var fs = new FileStream(part, FileMode.Create, FileAccess.Write, FileShare.None))
                await CopyCappedAsync(res, fs, maxBytes, ct).ConfigureAwait(false);
            string got;
            await using (var rs = File.OpenRead(part))
                got = Convert.ToHexStringLower(await SHA256.HashDataAsync(rs, ct).ConfigureAwait(false));
            if (got != want)
                throw new HubDownloadException("hash_mismatch", $"The download does not match the hub list (SHA-256 {got[..12]}…, expected {want[..12]}…).");
            File.Move(part, destPath, overwrite: true);
        }
        finally
        {
            try { File.Delete(part); } catch { }
        }
    }

    /// <summary>Compare dotted versions ("1.2.0" vs "1.10"); non-numeric parts compare as text.</summary>
    public static int CompareVersions(string a, string b)
    {
        static string[] Parts(string v) => v.Trim().TrimStart('v', 'V').Split(['.', '-', '+'], StringSplitOptions.None);
        var pa = Parts(a);
        var pb = Parts(b);
        for (var i = 0; i < Math.Max(pa.Length, pb.Length); i++)
        {
            var x = i < pa.Length ? pa[i] : "0";
            var y = i < pb.Length ? pb[i] : "0";
            var c = long.TryParse(x, out var xi) && long.TryParse(y, out var yi)
                ? xi.CompareTo(yi)
                : string.CompareOrdinal(x, y);
            if (c != 0) return Math.Sign(c);
        }
        return 0;
    }

    public void Dispose() => _http.Dispose();

    private static string Str(JsonElement e, string key) =>
        e.TryGetProperty(key, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() ?? "" : "";

    private static List<string> Strings(JsonElement e, string key)
    {
        var list = new List<string>();
        if (e.TryGetProperty(key, out var v) && v.ValueKind == JsonValueKind.Array)
            foreach (var x in v.EnumerateArray())
                if (x.ValueKind == JsonValueKind.String && x.GetString() is { } s) list.Add(s);
        return list;
    }
}
