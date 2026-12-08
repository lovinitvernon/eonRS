using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.Json;

namespace EonRS.Launcher.Services;

public sealed class BridgeBackendException(string code, string message) : Exception(message)
{
    public string Code { get; } = code;
}

public sealed class BridgeUnavailableException(string message, Exception? inner = null) : Exception(message, inner);

public sealed class BridgeClient : IAsyncDisposable
{
    public const int ProtocolVersion = 1;
    private readonly ConcurrentDictionary<string, TaskCompletionSource<JsonElement>> _pending = new();
    private readonly SemaphoreSlim _startLock = new(1, 1);
    private readonly SemaphoreSlim _writeLock = new(1, 1);
    private readonly JsonSerializerOptions _jsonOptions = new(JsonSerializerDefaults.Web);
    private Process? _process;
    private int _nextRequest;

    public async Task<JsonElement> RequestAsync(string operation, object? payload = null, CancellationToken cancellationToken = default)
    {
        await EnsureStartedAsync(cancellationToken).ConfigureAwait(false);
        var requestId = Interlocked.Increment(ref _nextRequest).ToString(System.Globalization.CultureInfo.InvariantCulture);
        var completion = new TaskCompletionSource<JsonElement>(TaskCreationOptions.RunContinuationsAsynchronously);
        _pending.TryAdd(requestId, completion);
        try
        {
            var frame = JsonSerializer.Serialize(new
            {
                protocol_version = ProtocolVersion,
                request_id = requestId,
                operation,
                payload = payload ?? new { },
            }, _jsonOptions);
            await _writeLock.WaitAsync(cancellationToken).ConfigureAwait(false);
            try
            {
                if (_process is null || _process.HasExited)
                    throw new BridgeUnavailableException("The eonrs-cli bridge is not running.");
                await _process.StandardInput.WriteLineAsync(frame.AsMemory(), cancellationToken).ConfigureAwait(false);
                await _process.StandardInput.FlushAsync(cancellationToken).ConfigureAwait(false);
            }
            finally { _writeLock.Release(); }
            return await completion.Task.WaitAsync(cancellationToken).ConfigureAwait(false);
        }
        catch
        {
            _pending.TryRemove(requestId, out _);
            throw;
        }
    }

    private async Task EnsureStartedAsync(CancellationToken cancellationToken)
    {
        await _startLock.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            if (_process is { HasExited: false })
                return;
            _process?.Dispose();
            _process = null;

            var adjacentCli = Path.Combine(AppContext.BaseDirectory, "eonrs-cli.exe");
            string? cliExe = File.Exists(adjacentCli) ? adjacentCli : null;
            string workingDir = AppContext.BaseDirectory;

            if (cliExe is null)
            {
                var root = RepositoryLocator.FindRoot();
                cliExe = RepositoryLocator.FindCliExecutable(root);
                workingDir = root;
            }

            var startInfo = new ProcessStartInfo
            {
                FileName = cliExe ?? "cargo",
                WorkingDirectory = workingDir,
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardInput = true,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                StandardInputEncoding = new UTF8Encoding(false),
                StandardOutputEncoding = new UTF8Encoding(false),
                StandardErrorEncoding = new UTF8Encoding(false),
            };
            // The bridge's own default data folder (mods ops, launch) follows the launcher's.
            startInfo.Environment[WorkPaths.DataDirEnv] = Properties.SettingsStore.EffectiveDataFolder;
            if (cliExe is not null)
            {
                startInfo.ArgumentList.Add("bridge");
            }
            else
            {
                startInfo.ArgumentList.Add("run");
                startInfo.ArgumentList.Add("-q");
                startInfo.ArgumentList.Add("-p");
                startInfo.ArgumentList.Add("eonrs-cli");
                startInfo.ArgumentList.Add("--");
                startInfo.ArgumentList.Add("bridge");
            }

            var process = new Process { StartInfo = startInfo, EnableRaisingEvents = true };
            if (!process.Start())
                throw new BridgeUnavailableException("Could not start eonrs-cli bridge.");
            _process = process;
            _ = ReadResponsesAsync(process);
            _ = DrainStderrAsync(process);
        }
        finally { _startLock.Release(); }
    }

    private async Task ReadResponsesAsync(Process process)
    {
        Exception? failure = null;
        try
        {
            while (await process.StandardOutput.ReadLineAsync().ConfigureAwait(false) is { } line)
            {
                using var doc = JsonDocument.Parse(line);
                var root = doc.RootElement;
                var requestId = root.GetProperty("request_id").GetString();
                if (string.IsNullOrEmpty(requestId) || !_pending.TryRemove(requestId, out var tcs))
                    continue;

                if (root.GetProperty("ok").GetBoolean())
                {
                    var result = root.TryGetProperty("result", out var r) ? r.Clone() : default;
                    tcs.TrySetResult(result);
                }
                else
                {
                    var err = root.GetProperty("error");
                    var code = err.GetProperty("code").GetString() ?? "error";
                    var msg = err.GetProperty("message").GetString() ?? "Bridge error.";
                    tcs.TrySetException(new BridgeBackendException(code, msg));
                }
            }
        }
        catch (Exception ex)
        {
            failure = new BridgeUnavailableException("eonrs-cli bridge terminated unexpectedly.", ex);
        }
        finally
        {
            var err = failure ?? new BridgeUnavailableException("eonrs-cli bridge closed.");
            foreach (var kv in _pending)
                if (_pending.TryRemove(kv.Key, out var tcs))
                    tcs.TrySetException(err);
        }
    }

    private static async Task DrainStderrAsync(Process process)
    {
        try
        {
            while (await process.StandardError.ReadLineAsync().ConfigureAwait(false) is not null) { }
        }
        catch { }
    }

    public async ValueTask DisposeAsync()
    {
        if (_process is { HasExited: false } p)
        {
            try { p.StandardInput.Close(); } catch { }
            try { await p.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(1)).ConfigureAwait(false); } catch { }
            try { if (!p.HasExited) p.Kill(true); } catch { }
        }
        _process?.Dispose();
        _process = null;
    }
}
