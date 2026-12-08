using System.Windows;
using System.Windows.Media;

namespace EonRS.Launcher.Services;

public sealed record ThemeOption(string Id, string Name, string Description);

public static class ThemePalette
{
    public static readonly IReadOnlyList<ThemeOption> Options =
    [
        new("duo", "Eon Duo · Dusk", "Lighter Hoenn twilight sky, warm coral horizon & ocean glow"),
        new("latios", "Latios · Azure Dusk", "Crisp twilight-azure stratosphere & bright sapphire horizon"),
        new("latias", "Latias · Rose Dusk", "Warm Hoenn sunset, peach-rose clouds & amber sea shimmer"),
    ];

    public static string Normalize(string? id) =>
        id?.ToLowerInvariant() switch
        {
            "latios" => "latios",
            "latias" => "latias",
            _ => "duo",
        };

    public static string Next(string? currentId) =>
        Normalize(currentId) switch
        {
            "duo" => "latios",
            "latios" => "latias",
            _ => "duo",
        };

    public static ThemeOption GetOption(string? id)
    {
        var normalized = Normalize(id);
        return Options.First(o => o.Id == normalized);
    }

    public static void Apply(string? themeId)
    {
        var resources = Application.Current?.Resources;
        if (resources is null)
            return;

        switch (Normalize(themeId))
        {
            case "latios":
                SetSolid(resources, "Launcher.Window", "#FF0C1628");
                SetSolid(resources, "Launcher.Rail", "#EB0B1528");
                SetSolid(resources, "Launcher.TopBar", "#660C1628");
                SetSolid(resources, "Launcher.BottomBar", "#E80B1528");
                SetSolid(resources, "Launcher.CardGlass", "#D411223E");
                SetSolid(resources, "Launcher.CardGlassHover", "#E6172D52");
                SetSolid(resources, "Launcher.PopupBg", "#FA0F1E38");
                SetSolid(resources, "Launcher.Surface", "#991A325C");
                SetSolid(resources, "Launcher.SurfaceHover", "#CC234378");
                SetSolid(resources, "Launcher.SurfaceSunken", "#B3091224");
                SetSolid(resources, "Launcher.Border", "#3D6CB0F5");
                SetSolid(resources, "Launcher.BorderStrong", "#707CC4FF");
                SetSolid(resources, "Launcher.Accent", "#FF38BDF8");
                SetSolid(resources, "Launcher.AccentSecondary", "#FF60A5FA");
                SetSolid(resources, "Launcher.AccentTint", "#2C38BDF8");
                resources["Launcher.AccentGlowColor"] = ParseColor("#FF38BDF8");
                SetSolid(resources, "Launcher.InnerPageScrim", "#C80A1426");
                resources["Launcher.PlayGradient"] = Linear(0, 0, 1, 0,
                    ("#FF1D4ED8", 0.0), ("#FF0284C7", 0.55), ("#FF38BDF8", 1.0));
                resources["Launcher.PlayHoverGradient"] = Linear(0, 0, 1, 0,
                    ("#FF2563EB", 0.0), ("#FF0EA5E9", 0.55), ("#FF7DD3FC", 1.0));
                // Lighter azure dusk sky
                resources["Sky.Gradient"] = Linear(0.5, 0, 0.5, 1,
                    ("#FF13264D", 0.0), ("#FF1F4278", 0.38), ("#FF386CA4", 0.70), ("#FF7AB2D6", 1.0));
                resources["Sky.HorizonGlow"] = Radial(
                    ("#88BAE6FD", 0.0), ("#3838BDF8", 0.52), ("#001F4278", 1.0));
                resources["Ocean.Gradient"] = Linear(0.5, 0, 0.5, 1,
                    ("#FF2B6294", 0.0), ("#FF163862", 0.40), ("#FF0A1B36", 1.0));
                resources["Latios.Stream"] = Linear(0, 1, 1, 0,
                    ("#0038BDF8", 0.0), ("#AA7DD3FC", 0.55), ("#FFF0F9FF", 1.0));
                resources["Latias.Stream"] = Linear(0, 1, 1, 0,
                    ("#00818CF8", 0.0), ("#66FB7185", 0.6), ("#AAFFE4E6", 1.0));
                break;

            case "latias":
                SetSolid(resources, "Launcher.Window", "#FF180E1F");
                SetSolid(resources, "Launcher.Rail", "#EB1A0F22");
                SetSolid(resources, "Launcher.TopBar", "#66180E1F");
                SetSolid(resources, "Launcher.BottomBar", "#E81A0F22");
                SetSolid(resources, "Launcher.CardGlass", "#D42A1634");
                SetSolid(resources, "Launcher.CardGlassHover", "#E6381D46");
                SetSolid(resources, "Launcher.PopupBg", "#FA23122C");
                SetSolid(resources, "Launcher.Surface", "#9942214D");
                SetSolid(resources, "Launcher.SurfaceHover", "#CC562C63");
                SetSolid(resources, "Launcher.SurfaceSunken", "#B3140A1A");
                SetSolid(resources, "Launcher.Border", "#3DF472B6");
                SetSolid(resources, "Launcher.BorderStrong", "#70FB7185");
                SetSolid(resources, "Launcher.Accent", "#FFFB7185");
                SetSolid(resources, "Launcher.AccentSecondary", "#FFFDBA74");
                SetSolid(resources, "Launcher.AccentTint", "#2CFB7185");
                resources["Launcher.AccentGlowColor"] = ParseColor("#FFF43F5E");
                SetSolid(resources, "Launcher.InnerPageScrim", "#C8180D20");
                resources["Launcher.PlayGradient"] = Linear(0, 0, 1, 0,
                    ("#FFE11D48", 0.0), ("#FFF43F5E", 0.55), ("#FFFB923C", 1.0));
                resources["Launcher.PlayHoverGradient"] = Linear(0, 0, 1, 0,
                    ("#FFF43F5E", 0.0), ("#FFFB7185", 0.55), ("#FFFDBA74", 1.0));
                // Lighter warm rose/amber dusk sky
                resources["Sky.Gradient"] = Linear(0.5, 0, 0.5, 1,
                    ("#FF26183D", 0.0), ("#FF4D2958", 0.36), ("#FF9B4A65", 0.68), ("#FFECA384", 1.0));
                resources["Sky.HorizonGlow"] = Radial(
                    ("#88FDBA74", 0.0), ("#3DFB7185", 0.52), ("#004D2958", 1.0));
                resources["Ocean.Gradient"] = Linear(0.5, 0, 0.5, 1,
                    ("#FF7E3C59", 0.0), ("#FF3B1E3E", 0.42), ("#FF180C22", 1.0));
                resources["Latios.Stream"] = Linear(0, 1, 1, 0,
                    ("#0060A5FA", 0.0), ("#6660A5FA", 0.55), ("#AADBEAFE", 1.0));
                resources["Latias.Stream"] = Linear(0, 1, 1, 0,
                    ("#00F43F5E", 0.0), ("#AAFB7185", 0.55), ("#FFFFF7ED", 1.0));
                break;

            default:
                SetSolid(resources, "Launcher.Window", "#FF10172A");
                SetSolid(resources, "Launcher.Rail", "#EB0E1528");
                SetSolid(resources, "Launcher.TopBar", "#5510172A");
                SetSolid(resources, "Launcher.BottomBar", "#E80E1528");
                SetSolid(resources, "Launcher.CardGlass", "#D416213B");
                SetSolid(resources, "Launcher.CardGlassHover", "#E61E2C4F");
                SetSolid(resources, "Launcher.PopupBg", "#FA131D34");
                SetSolid(resources, "Launcher.Surface", "#99213158");
                SetSolid(resources, "Launcher.SurfaceHover", "#CC2D4273");
                SetSolid(resources, "Launcher.SurfaceSunken", "#B30B1122");
                SetSolid(resources, "Launcher.Border", "#3D7396D6");
                SetSolid(resources, "Launcher.BorderStrong", "#708BB2FA");
                SetSolid(resources, "Launcher.Accent", "#FF60A5FA");
                SetSolid(resources, "Launcher.AccentSecondary", "#FFFB7185");
                SetSolid(resources, "Launcher.AccentTint", "#2C60A5FA");
                resources["Launcher.AccentGlowColor"] = ParseColor("#FF5B9BFF");
                SetSolid(resources, "Launcher.InnerPageScrim", "#C80F172A");
                resources["Launcher.PlayGradient"] = Linear(0, 0, 1, 0,
                    ("#FF2563EB", 0.0), ("#FF7C3AED", 0.52), ("#FFE11D48", 1.0));
                resources["Launcher.PlayHoverGradient"] = Linear(0, 0, 1, 0,
                    ("#FF3B82F6", 0.0), ("#FF8B5CF6", 0.52), ("#FFF43F5E", 1.0));
                // Lighter Hoenn dusk sky: twilight indigo -> dusk periwinkle -> rose-coral -> warm peach horizon
                resources["Sky.Gradient"] = Linear(0.5, 0, 0.5, 1,
                    ("#FF1A2952", 0.0), ("#FF2E4378", 0.36), ("#FF6D588A", 0.66), ("#FFC47D88", 0.86), ("#FFE8A88A", 1.0));
                resources["Sky.HorizonGlow"] = Radial(
                    ("#88FDBA74", 0.0), ("#44F472B6", 0.45), ("#002E4378", 1.0));
                // Luminous dusk-reflected Hoenn sea horizon
                resources["Ocean.Gradient"] = Linear(0.5, 0, 0.5, 1,
                    ("#FF565E8A", 0.0), ("#FF2B3A67", 0.32), ("#FF162244", 0.68), ("#FF0C142B", 1.0));
                resources["Latios.Stream"] = Linear(0, 1, 1, 0,
                    ("#0038BDF8", 0.0), ("#AA7DD3FC", 0.52), ("#FFF0F9FF", 1.0));
                resources["Latias.Stream"] = Linear(0, 1, 1, 0,
                    ("#00F43F5E", 0.0), ("#AAFDA4AF", 0.52), ("#FFFFF1F2", 1.0));
                break;
        }
    }

    private static Color ParseColor(string hex) => (Color)ColorConverter.ConvertFromString(hex);

    private static void SetSolid(ResourceDictionary resources, string key, string hex)
    {
        var brush = new SolidColorBrush(ParseColor(hex));
        brush.Freeze();
        resources[key] = brush;
    }

    private static LinearGradientBrush Linear(double x1, double y1, double x2, double y2, params (string Hex, double Offset)[] stops)
    {
        var brush = new LinearGradientBrush { StartPoint = new Point(x1, y1), EndPoint = new Point(x2, y2) };
        foreach (var (hex, offset) in stops)
            brush.GradientStops.Add(new GradientStop(ParseColor(hex), offset));
        brush.Freeze();
        return brush;
    }

    private static RadialGradientBrush Radial(params (string Hex, double Offset)[] stops)
    {
        var brush = new RadialGradientBrush();
        foreach (var (hex, offset) in stops)
            brush.GradientStops.Add(new GradientStop(ParseColor(hex), offset));
        brush.Freeze();
        return brush;
    }
}
