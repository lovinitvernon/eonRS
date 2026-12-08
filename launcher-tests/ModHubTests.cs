using System.Net;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using EonRS.Launcher.Services;
using Xunit;

namespace EonRS.Launcher.Tests;

/// <summary>Answers requests from a table instead of the network and records what was asked.</summary>
sealed class FakeServer : HttpMessageHandler
{
    public readonly Dictionary<string, Func<HttpResponseMessage>> Routes = new();
    public readonly List<HttpRequestMessage> Requests = new();

    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
    {
        Requests.Add(request);
        var url = request.RequestUri!.ToString();
        return Task.FromResult(Routes.TryGetValue(url, out var f) ? f() : new HttpResponseMessage(HttpStatusCode.NotFound));
    }

    public static HttpResponseMessage Bytes(byte[] data, bool withLength = true)
    {
        HttpContent content = withLength ? new ByteArrayContent(data) : new StreamContent(new NoLengthStream(data));
        if (!withLength) content.Headers.ContentLength = null;
        return new HttpResponseMessage(HttpStatusCode.OK) { Content = content };
    }

    public static HttpResponseMessage Redirect(string to)
    {
        var r = new HttpResponseMessage(HttpStatusCode.Found);
        r.Headers.Location = new Uri(to, UriKind.RelativeOrAbsolute);
        return r;
    }
}

/// <summary>A stream that cannot say how long it is, like a chunked response.</summary>
sealed class NoLengthStream(byte[] data) : MemoryStream(data)
{
    public override bool CanSeek => false;
    public override long Length => throw new NotSupportedException();
}

public sealed class ModHubTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "eonrs-hub-tests-" + Guid.NewGuid().ToString("N"));
    private readonly FakeServer _server = new();
    private readonly ModHubClient _client;
    private static readonly byte[] Package = Encoding.UTF8.GetBytes("PK\u0003\u0004 pretend zip");
    private static readonly string PackageSha = Convert.ToHexStringLower(SHA256.HashData(Package));

    public ModHubTests()
    {
        Directory.CreateDirectory(_dir);
        _client = new ModHubClient(_server);
    }

    public void Dispose()
    {
        _client.Dispose();
        try { Directory.Delete(_dir, true); } catch { }
    }

    private string Dest => Path.Combine(_dir, "mod.zip");
    private bool NothingLeft => Directory.GetFiles(_dir).Length == 0;

    [Fact]
    public async Task Downloads_and_verifies()
    {
        _server.Routes["https://example.test/mod.zip"] = () => FakeServer.Bytes(Package);
        await _client.DownloadVerifiedAsync("https://example.test/mod.zip", PackageSha.ToUpperInvariant(), Dest);
        Assert.Equal(Package, File.ReadAllBytes(Dest));
        Assert.Single(Directory.GetFiles(_dir));
    }

    [Fact]
    public async Task Sends_no_cookies_or_credentials()
    {
        _server.Routes["https://example.test/mod.zip"] = () => FakeServer.Bytes(Package);
        await _client.DownloadVerifiedAsync("https://example.test/mod.zip", PackageSha, Dest);
        var req = Assert.Single(_server.Requests);
        Assert.False(req.Headers.Contains("Cookie"));
        Assert.Null(req.Headers.Authorization);
    }

    [Fact]
    public async Task Refuses_hash_mismatch()
    {
        _server.Routes["https://example.test/mod.zip"] = () => FakeServer.Bytes(Package);
        var wrong = new string('0', 64);
        var e = await Assert.ThrowsAsync<HubDownloadException>(() => _client.DownloadVerifiedAsync("https://example.test/mod.zip", wrong, Dest));
        Assert.Equal("hash_mismatch", e.Code);
        Assert.True(NothingLeft);
    }

    [Fact]
    public async Task Refuses_missing_or_malformed_hash()
    {
        _server.Routes["https://example.test/mod.zip"] = () => FakeServer.Bytes(Package);
        var e = await Assert.ThrowsAsync<HubDownloadException>(() => _client.DownloadVerifiedAsync("https://example.test/mod.zip", "", Dest));
        Assert.Equal("hash_mismatch", e.Code);
        Assert.Empty(_server.Requests); // nothing is downloaded without a hash to check
    }

    [Fact]
    public async Task Refuses_too_large_by_declared_length()
    {
        _server.Routes["https://example.test/big.zip"] = () => FakeServer.Bytes(new byte[4096]);
        var e = await Assert.ThrowsAsync<HubDownloadException>(() =>
            _client.DownloadVerifiedAsync("https://example.test/big.zip", PackageSha, Dest, maxBytes: 1024));
        Assert.Equal("too_large", e.Code);
        Assert.True(NothingLeft);
    }

    [Fact]
    public async Task Refuses_too_large_without_declared_length()
    {
        _server.Routes["https://example.test/big.zip"] = () => FakeServer.Bytes(new byte[4096], withLength: false);
        var e = await Assert.ThrowsAsync<HubDownloadException>(() =>
            _client.DownloadVerifiedAsync("https://example.test/big.zip", PackageSha, Dest, maxBytes: 1024));
        Assert.Equal("too_large", e.Code);
        Assert.True(NothingLeft);
    }

    [Fact]
    public void Default_cap_is_64_MB() => Assert.Equal(64L * 1024 * 1024, ModHubClient.MaxPackageBytes);

    [Theory]
    [InlineData("http://example.test/mod.zip")]
    [InlineData("ftp://example.test/mod.zip")]
    [InlineData("file:///C:/mod.zip")]
    [InlineData("not a url")]
    public async Task Refuses_non_https(string url)
    {
        var e = await Assert.ThrowsAsync<HubDownloadException>(() => _client.DownloadVerifiedAsync(url, PackageSha, Dest));
        Assert.Equal("not_https", e.Code);
        Assert.Empty(_server.Requests);
        Assert.True(NothingLeft);
    }

    [Fact]
    public async Task Refuses_redirect_to_http()
    {
        _server.Routes["https://example.test/mod.zip"] = () => FakeServer.Redirect("http://cdn.example.test/mod.zip");
        _server.Routes["http://cdn.example.test/mod.zip"] = () => FakeServer.Bytes(Package);
        var e = await Assert.ThrowsAsync<HubDownloadException>(() => _client.DownloadVerifiedAsync("https://example.test/mod.zip", PackageSha, Dest));
        Assert.Equal("not_https", e.Code);
        Assert.Single(_server.Requests);
    }

    [Fact]
    public async Task Follows_https_redirect()
    {
        _server.Routes["https://github.test/release/mod.zip"] = () => FakeServer.Redirect("https://objects.test/blob");
        _server.Routes["https://objects.test/blob"] = () => FakeServer.Bytes(Package);
        await _client.DownloadVerifiedAsync("https://github.test/release/mod.zip", PackageSha, Dest);
        Assert.Equal(Package, File.ReadAllBytes(Dest));
    }

    [Fact]
    public async Task Refuses_http_list()
    {
        var e = await Assert.ThrowsAsync<HubDownloadException>(() => _client.FetchListAsync("http://example.test/resolved.json"));
        Assert.Equal("not_https", e.Code);
    }

    [Fact]
    public async Task Reads_list_from_local_file()
    {
        var path = Path.Combine(_dir, "resolved.json");
        File.WriteAllText(path, """
        { "version": 1, "updated": "2026-12-08T03:53:34Z",
          "warnings": { "patches_code": "It patches the game's code (code/)." },
          "mods": [
            { "key": "a/b", "repo": "a/b", "url": "https://github.com/a/b", "status": "ok", "id": "b", "name": "B",
              "author": "a", "version": "1.2.0", "game": "both", "types": ["data", "code"], "description": "",
              "dependencies": [], "license": "MIT", "release": "v1.2.0", "release_url": "", "download": "https://x/b.zip",
              "size": 1234, "sha256": "00", "warnings": ["patches_code"] },
            { "key": "c/d", "repo": "c/d", "url": "https://github.com/c/d", "status": "coming_soon", "warnings": [] }
          ] }
        """);
        var list = await _client.FetchListAsync(path);
        Assert.Equal(2, list.Mods.Count);
        Assert.True(list.Mods[0].IsOk);
        Assert.Equal(["data", "code"], list.Mods[0].Types);
        Assert.Equal("It patches the game's code (code/).", list.WarningTexts["patches_code"]);
        Assert.False(list.Mods[1].IsOk);
        Assert.Empty(_server.Requests);
    }

    [Fact]
    public void Bad_list_is_reported()
    {
        var e = Assert.Throws<HubDownloadException>(() => ModHubClient.ParseList("not json"u8));
        Assert.Equal("bad_list", e.Code);
    }

    [Theory]
    [InlineData("1.10.0", "1.9.0", 1)]
    [InlineData("1.0", "1.0.0", 0)]
    [InlineData("v2.0.0", "1.99", 1)]
    [InlineData("1.0.0", "1.0.1", -1)]
    public void Compares_versions(string a, string b, int expected) =>
        Assert.Equal(expected, ModHubClient.CompareVersions(a, b));
}
