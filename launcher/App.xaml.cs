using System;
using System.Windows;

namespace EonRS.Launcher
{
    public partial class App : Application
    {
        public void SetTheme(string themeName)
        {
            var dictUri = themeName switch
            {
                "Contest" => new Uri("Themes/ContestTheme.xaml", UriKind.Relative),
                _ => new Uri("Themes/EonTheme.xaml", UriKind.Relative)
            };

            var dicts = Resources.MergedDictionaries;
            dicts.Clear();
            dicts.Add(new ResourceDictionary { Source = dictUri });
        }
    }
}