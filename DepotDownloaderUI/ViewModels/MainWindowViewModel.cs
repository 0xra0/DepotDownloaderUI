using System;
using System.Collections.ObjectModel;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Threading.Tasks;
using Avalonia.Threading;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;

namespace DepotDownloaderUI.ViewModels;

public partial class MainWindowViewModel : ViewModelBase
{
    // ── Authentication ──────────────────────────────────────────────────────
    [ObservableProperty] private string _username = string.Empty;
    [ObservableProperty] private string _password = string.Empty;
    [ObservableProperty] private bool _rememberPassword;
    [ObservableProperty] private bool _useQrCode;
    [ObservableProperty] private bool _noMobile;

    // ── Download settings ───────────────────────────────────────────────────
    [ObservableProperty] private string _appId = string.Empty;
    [ObservableProperty] private string _depotId = string.Empty;
    [ObservableProperty] private string _installDir = string.Empty;
    [ObservableProperty] private string _branch = "public";
    [ObservableProperty] private string _selectedOs = "Auto";
    [ObservableProperty] private string _selectedArch = "Auto";
    [ObservableProperty] private int _maxDownloads = 8;
    [ObservableProperty] private bool _validateFiles;
    [ObservableProperty] private bool _manifestOnly;

    // ── State ───────────────────────────────────────────────────────────────
    [ObservableProperty] private bool _isDownloading;
    [ObservableProperty] private bool _isTwoFactorVisible;
    [ObservableProperty] private string _twoFactorCode = string.Empty;
    [ObservableProperty] private string _twoFactorPrompt = string.Empty;
    [ObservableProperty] private double _progress;
    [ObservableProperty] private string _progressText = "Idle";
    [ObservableProperty] private string _statusText = string.Empty;
    [ObservableProperty] private bool _hasError;

    public string DownloadButtonText => IsDownloading ? "Downloading…" : "Start Download";

    public ObservableCollection<string> LogLines { get; } = [];

    public string[] OsOptions { get; } = ["Auto", "windows", "linux", "macos"];
    public string[] ArchOptions { get; } = ["Auto", "64", "32"];

    private Process? _process;
    private StreamWriter? _stdin;
    private CancellationTokenSource? _cts;

    // Matches lines like "  45.23% path/to/file.pak"
    private static readonly Regex ProgressRegex = new(@"^\s*(\d+(?:\.\d+)?)%\s+(.+)$", RegexOptions.Compiled);

    // ── Commands ─────────────────────────────────────────────────────────────

    [RelayCommand(CanExecute = nameof(CanDownload))]
    private async Task StartDownload()
    {
        if (string.IsNullOrWhiteSpace(AppId))
        {
            AppendLog("Error: App ID is required.");
            HasError = true;
            return;
        }

        HasError = false;
        IsDownloading = true;
        OnPropertyChanged(nameof(DownloadButtonText));
        Progress = 0;
        ProgressText = "Starting…";
        LogLines.Clear();
        StartDownloadCommand.NotifyCanExecuteChanged();
        CancelDownloadCommand.NotifyCanExecuteChanged();

        _cts = new CancellationTokenSource();

        try
        {
            await RunDepotDownloaderAsync(_cts.Token);
        }
        catch (OperationCanceledException)
        {
            AppendLog("Download cancelled.");
            ProgressText = "Cancelled";
        }
        catch (Exception ex)
        {
            AppendLog($"Fatal error: {ex.Message}");
            HasError = true;
            ProgressText = "Error";
        }
        finally
        {
            IsDownloading = false;
            OnPropertyChanged(nameof(DownloadButtonText));
            IsTwoFactorVisible = false;
            _stdin = null;
            _process = null;
            _cts?.Dispose();
            _cts = null;
            StartDownloadCommand.NotifyCanExecuteChanged();
            CancelDownloadCommand.NotifyCanExecuteChanged();
        }
    }

    private bool CanDownload() => !IsDownloading;

    [RelayCommand(CanExecute = nameof(IsDownloading))]
    private void CancelDownload()
    {
        _cts?.Cancel();
        try { _process?.Kill(entireProcessTree: true); } catch { }
    }

    [RelayCommand]
    private void SubmitTwoFactor()
    {
        if (_stdin is null || string.IsNullOrWhiteSpace(TwoFactorCode))
            return;

        try
        {
            _stdin.WriteLine(TwoFactorCode);
            _stdin.Flush();
            AppendLog($"> [2FA code submitted]");
        }
        catch { }

        TwoFactorCode = string.Empty;
        IsTwoFactorVisible = false;
    }

    [RelayCommand]
    private async Task BrowseDirectory()
    {
        // Raise an event the View handles (Avalonia storage picker must run from the View layer)
        BrowseRequested?.Invoke(this, EventArgs.Empty);
        await Task.CompletedTask;
    }

    public event EventHandler? BrowseRequested;

    // ── Core subprocess logic ─────────────────────────────────────────────────

    private async Task RunDepotDownloaderAsync(CancellationToken ct)
    {
        var exe = FindDepotDownloaderExe();
        if (exe is null)
        {
            AppendLog("Error: DepotDownloader executable not found. Build the CLI project first.");
            HasError = true;
            ProgressText = "Error";
            return;
        }

        var args = BuildArgs();
        AppendLog($"$ {Path.GetFileName(exe)} {args}");
        AppendLog(string.Empty);

        var psi = new ProcessStartInfo
        {
            FileName = exe,
            Arguments = args,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
            UseShellExecute = false,
            CreateNoWindow = true,
        };

        _process = new Process { StartInfo = psi, EnableRaisingEvents = true };
        _process.Start();
        _stdin = _process.StandardInput;
        _stdin.AutoFlush = true;

        var outTask = ReadStreamAsync(_process.StandardOutput, isError: false, ct);
        var errTask = ReadStreamAsync(_process.StandardError, isError: true, ct);

        await Task.WhenAll(outTask, errTask);
        await _process.WaitForExitAsync(ct);

        var exitCode = _process.ExitCode;
        AppendLog(string.Empty);

        if (exitCode == 0)
        {
            ProgressText = "Complete";
            Progress = 100;
            StatusText = "Download finished successfully.";
            AppendLog("Done.");
        }
        else
        {
            HasError = true;
            ProgressText = $"Exited ({exitCode})";
            StatusText = "Download finished with errors.";
        }
    }

    // Read stdout/stderr using a char buffer so we can detect Steam Guard prompts
    // that end with ": " instead of "\n" (Console.Error.Write, not WriteLine).
    private async Task ReadStreamAsync(StreamReader reader, bool isError, CancellationToken ct)
    {
        var buf = new char[512];
        var sb = new StringBuilder();

        try
        {
            while (!ct.IsCancellationRequested)
            {
                var n = await reader.ReadAsync(buf.AsMemory(), ct);
                if (n == 0) break;

                sb.Append(buf, 0, n);

                // Drain every complete newline-terminated line from the buffer
                while (true)
                {
                    var text = sb.ToString();
                    var nl = text.IndexOf('\n');
                    if (nl < 0) break;

                    var line = text[..nl].TrimEnd('\r');
                    sb.Remove(0, nl + 1);
                    var captured = line;
                    await Dispatcher.UIThread.InvokeAsync(() => HandleLine(captured, isError));
                }

                // Check if what remains in the buffer is a Steam Guard prompt
                // (no trailing newline — the CLI uses Console.Error.Write not WriteLine)
                if (isError)
                {
                    var pending = sb.ToString();
                    if (pending.Contains("STEAM GUARD", StringComparison.OrdinalIgnoreCase)
                        && pending.TrimEnd().EndsWith(':'))
                    {
                        var prompt = pending.Trim();
                        sb.Clear();
                        await Dispatcher.UIThread.InvokeAsync(() =>
                        {
                            IsTwoFactorVisible = true;
                            TwoFactorCode = string.Empty;
                            TwoFactorPrompt = prompt;
                            AppendLog($"[!] {prompt}");
                        });
                    }
                }
            }

            // Flush anything left in the buffer
            if (sb.Length > 0)
            {
                var remaining = sb.ToString().TrimEnd();
                if (!string.IsNullOrEmpty(remaining))
                    await Dispatcher.UIThread.InvokeAsync(() => HandleLine(remaining, isError));
            }
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            await Dispatcher.UIThread.InvokeAsync(() => AppendLog($"[stream error] {ex.Message}"));
        }
    }

    private void HandleLine(string line, bool isError)
    {
        // Check for 2FA prompts in stderr
        if (isError)
        {
            if (line.Contains("STEAM GUARD!", StringComparison.OrdinalIgnoreCase))
            {
                IsTwoFactorVisible = true;
                TwoFactorCode = string.Empty;
                TwoFactorPrompt = line.Trim();
            }
            AppendLog($"[!] {line}");
            return;
        }

        // Parse progress percentage
        var m = ProgressRegex.Match(line);
        if (m.Success && double.TryParse(m.Groups[1].Value, out var pct))
        {
            Progress = pct;
            ProgressText = $"{pct:F1}%  {TruncatePath(m.Groups[2].Value)}";
            StatusText = m.Groups[2].Value;
        }
        else if (line.StartsWith("Total downloaded:", StringComparison.OrdinalIgnoreCase))
        {
            Progress = 100;
            ProgressText = "100%";
        }

        AppendLog(line);
    }

    private void AppendLog(string line)
    {
        LogLines.Add(line);
        // Keep the log from growing unbounded
        while (LogLines.Count > 2000)
            LogLines.RemoveAt(0);
    }

    // ── Helpers ───────────────────────────────────────────────────────────────

    private string BuildArgs()
    {
        var args = $"-app {AppId}";

        if (!string.IsNullOrWhiteSpace(DepotId))
            args += $" -depot {DepotId}";

        if (!string.IsNullOrWhiteSpace(InstallDir))
            args += $" -dir \"{InstallDir}\"";

        if (!string.IsNullOrWhiteSpace(Branch) && Branch != "public")
            args += $" -branch {Branch}";

        if (SelectedOs != "Auto")
            args += $" -os {SelectedOs}";

        if (SelectedArch != "Auto")
            args += $" -osarch {SelectedArch}";

        if (MaxDownloads != 8)
            args += $" -max-downloads {MaxDownloads}";

        if (ValidateFiles)
            args += " -validate";

        if (ManifestOnly)
            args += " -manifest-only";

        if (UseQrCode)
        {
            args += " -qr";
        }
        else if (!string.IsNullOrWhiteSpace(Username))
        {
            args += $" -username \"{Username}\"";

            if (!string.IsNullOrWhiteSpace(Password))
                args += $" -password \"{Password}\"";

            if (RememberPassword)
                args += " -remember-password";

            if (NoMobile)
                args += " -no-mobile";
        }

        return args;
    }

    private static string? FindDepotDownloaderExe()
    {
        // Look next to the UI executable first
        var selfDir = AppContext.BaseDirectory;
        foreach (var name in new[] { "DepotDownloader", "depotdownloader", "DepotDownloader.exe" })
        {
            var candidate = Path.Combine(selfDir, name);
            if (File.Exists(candidate))
                return candidate;
        }

        // Then check PATH
        foreach (var name in new[] { "DepotDownloader", "depotdownloader" })
        {
            var inPath = FindInPath(name);
            if (inPath is not null) return inPath;
        }

        // Fallback: look for the .dll in the same dir to run via dotnet
        var dll = Path.Combine(selfDir, "DepotDownloader.dll");
        if (File.Exists(dll))
        {
            // We'll wrap this in a dotnet invocation — caller must handle
            // by prepending "dotnet" as exe and the dll as first arg.
            return dll;
        }

        // Walk up to sibling build output for dev builds
        var dir = selfDir;
        for (var i = 0; i < 6; i++)
        {
            dir = Path.GetDirectoryName(dir);
            if (dir is null) break;

            var devBin = Path.Combine(dir, "DepotDownloader", "bin");
            if (!Directory.Exists(devBin)) continue;

            foreach (var config in new[] { "Debug", "Release" })
            foreach (var tfm in new[] { "net10.0", "net9.0" })
            {
                var bin = Path.Combine(devBin, config, tfm, "DepotDownloader");
                if (File.Exists(bin)) return bin;
                bin += ".exe";
                if (File.Exists(bin)) return bin;
            }
        }

        return null;
    }

    private static string? FindInPath(string name)
    {
        var paths = Environment.GetEnvironmentVariable("PATH")?.Split(':') ?? [];
        foreach (var p in paths)
        {
            var full = Path.Combine(p, name);
            if (File.Exists(full)) return full;
        }
        return null;
    }

    private static string TruncatePath(string path, int maxLen = 55)
        => path.Length <= maxLen ? path : $"…{path[^(maxLen - 1)..]}";
}
