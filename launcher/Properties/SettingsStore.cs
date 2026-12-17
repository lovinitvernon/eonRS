using System.IO;
using System.Text.Json;

namespace EonRS.Launcher.Properties;

public static class SettingsStore
{
    private sealed class Settings
    {
        public string BaseGamePath { get; set; } = "";
        public string UpdateFilePath { get; set; } = "";
        public string DumpFolder { get; set; } = "";
        public string SystemFontPath { get; set; } = "";
        public string SelectedEdition { get; set; } = "alpha_sapphire";
        public string ResolutionScale { get; set; } = "3x";
        public string ScreenLayout { get; set; } = "large_top";
        public string WindowMode { get; set; } = "Windowed";
        public string PresentationFilter { get; set; } = "Linear";
        public bool ExperimentalWidescreen { get; set; }
        public bool UseGpuRenderer { get; set; } = true;
        public bool MuteAudio { get; set; }
        public bool DeveloperToolsEnabled { get; set; }
        public bool DevRecordSession { get; set; } = true;
        public bool DevBuildBeforeLaunch { get; set; } = true;
        public string DevInputScript { get; set; } = "";
        public string DevRenderFromVblank { get; set; } = "";
        public string DevExtraArgs { get; set; } = "";
        public string ThemeId { get; set; } = "duo";
        // Mods: the eonrs-cli bridge also writes EnabledMods and ModOrder (set_mod_enabled,
        // set_mod_order); call Reload() after those requests so Save() keeps its values.
        public string ModsFolder { get; set; } = "";
        // Prepared data (as-v1.4, system font); empty means WorkPaths.DefaultDataDir.
        public string DataFolder { get; set; } = "";
        public List<string> EnabledMods { get; set; } = [];
        public List<string> ModOrder { get; set; } = [];
    }

    private static readonly string ProfileRoot = Environment.GetEnvironmentVariable("EONRS_PLAYER_PROFILE") is { Length: > 0 } profile
        ? Path.GetFullPath(profile)
        : Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
        "eonRS");
    private static readonly string Folder = Path.Combine(ProfileRoot, "Launcher");
    public static readonly string FilePath = Path.Combine(Folder, "settings.json");
    public static readonly string PlayerSavePath = Path.Combine(ProfileRoot, "saves", "alpha-sapphire-v1.4.json");

    public static readonly string DefaultModsFolder = Path.Combine(ProfileRoot, "mods");
    private static Settings _settings = Load();

    public static string BaseGamePath
    {
        get => _settings.BaseGamePath;
        set { _settings.BaseGamePath = value?.Trim() ?? ""; Save(); }
    }
    public static string UpdateFilePath
    {
        get => _settings.UpdateFilePath;
        set { _settings.UpdateFilePath = value?.Trim() ?? ""; Save(); }
    }
    public static string DumpFolder
    {
        get => _settings.DumpFolder;
        set { _settings.DumpFolder = value?.Trim() ?? ""; Save(); }
    }
    /// <summary>The player's own system font (cbf_std.bcfnt.lz, a .bcfnt or a
    /// shared_font.bin dump). Only the path is kept here; the bridge copies the verified
    /// block into the user data folder.</summary>
    public static string SystemFontPath
    {
        get => _settings.SystemFontPath;
        set { _settings.SystemFontPath = value?.Trim() ?? ""; Save(); }
    }
    public static string SelectedEdition
    {
        get => _settings.SelectedEdition;
        set { _settings.SelectedEdition = value; Save(); }
    }
    public static string ResolutionScale
    {
        get => _settings.ResolutionScale;
        set { _settings.ResolutionScale = value; Save(); }
    }
    public static string ScreenLayout
    {
        get => _settings.ScreenLayout;
        set { _settings.ScreenLayout = value; Save(); }
    }
    public static string WindowMode
    {
        get => _settings.WindowMode;
        set { _settings.WindowMode = value; Save(); }
    }
    public static string PresentationFilter
    {
        get => _settings.PresentationFilter;
        set { _settings.PresentationFilter = value; Save(); }
    }
    public static bool ExperimentalWidescreen
    {
        get => _settings.ExperimentalWidescreen;
        set { _settings.ExperimentalWidescreen = value; Save(); }
    }
    public static bool UseGpuRenderer
    {
        get => _settings.UseGpuRenderer;
        set { _settings.UseGpuRenderer = value; Save(); }
    }
    public static bool MuteAudio
    {
        get => _settings.MuteAudio;
        set { _settings.MuteAudio = value; Save(); }
    }
    public static bool DeveloperToolsEnabled
    {
        get => _settings.DeveloperToolsEnabled;
        set { _settings.DeveloperToolsEnabled = value; Save(); }
    }
    public static bool DevRecordSession
    {
        get => _settings.DevRecordSession;
        set { _settings.DevRecordSession = value; Save(); }
    }
    public static bool DevBuildBeforeLaunch
    {
        get => _settings.DevBuildBeforeLaunch;
        set { _settings.DevBuildBeforeLaunch = value; Save(); }
    }
    public static string DevInputScript
    {
        get => _settings.DevInputScript;
        set { _settings.DevInputScript = value?.Trim() ?? ""; Save(); }
    }
    public static string DevRenderFromVblank
    {
        get => _settings.DevRenderFromVblank;
        set { _settings.DevRenderFromVblank = value?.Trim() ?? ""; Save(); }
    }
    public static string DevExtraArgs
    {
        get => _settings.DevExtraArgs;
        set { _settings.DevExtraArgs = value?.Trim() ?? ""; Save(); }
    }
    public static string ThemeId
    {
        get => _settings.ThemeId;
        set { _settings.ThemeId = value; Save(); }
    }

    /// <summary>Configured mods folder; empty means <see cref="DefaultModsFolder"/>.</summary>
    public static string ModsFolder
    {
        get => _settings.ModsFolder;
        set { _settings.ModsFolder = value?.Trim() ?? ""; Save(); }
    }
    public static string EffectiveModsFolder =>
        string.IsNullOrWhiteSpace(_settings.ModsFolder) ? DefaultModsFolder : _settings.ModsFolder;
    /// <summary>Configured prepared-data folder (settings.json <c>DataFolder</c>); empty means
    /// <see cref="EonRS.Launcher.Services.WorkPaths.DefaultDataDir"/> (&lt;work&gt;\data).</summary>
    public static string DataFolder
    {
        get => _settings.DataFolder;
        set { _settings.DataFolder = value?.Trim() ?? ""; Save(); }
    }
    public static string EffectiveDataFolder =>
        string.IsNullOrWhiteSpace(_settings.DataFolder) ? EonRS.Launcher.Services.WorkPaths.DefaultDataDir : _settings.DataFolder;
    public static IReadOnlyList<string> EnabledMods => _settings.EnabledMods;
    public static IReadOnlyList<string> ModOrder => _settings.ModOrder;

    /// <summary>Re-read settings.json after the bridge changed it.</summary>
    public static void Reload() => _settings = Load();

    private static Settings Load()
    {
        try
        {
            if (File.Exists(FilePath))
                return JsonSerializer.Deserialize<Settings>(File.ReadAllText(FilePath)) ?? new Settings();
        }
        catch { }
        return new Settings();
    }

    private static void Save()
    {
        Directory.CreateDirectory(Folder);
        File.WriteAllText(FilePath, JsonSerializer.Serialize(_settings, new JsonSerializerOptions { WriteIndented = true }));
    }
}
