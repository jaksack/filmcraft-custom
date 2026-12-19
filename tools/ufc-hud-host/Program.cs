using System.IO.Compression;
using System.Security.Cryptography;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

namespace JackCraft.UfcHud;

internal static class Program
{
    private const string Origin = "https://ufc-hud.jackcraft.invalid/";
    private const string Prefix = "UFC_HUD_Studio_Complete/";
    private const string ArchiveSha = "20c7f1c25de8241f79380be9626d38b132e6d131e01ec872b979613201155a7b";
    // Exact original file manifest. No source HTML, JS, graphics or flags are changed.
    private const string Manifest = """
README.txt|6d85fb69b0606c202637bde55c4320062c0ba3134bd369322dc5affcd83dcf44
Editable_UFC_HUD/README.txt|deaccaf44fe71719c6d7bd1c4b78eec30a163abc392e6abce990c7368bbb6375
Editable_UFC_HUD/Winner_By_TKO_HUD_Editable.svg|515de86b6b338c44686aec0de4152d3ace30f0c6756582e56921088a4e44a774
Editable_UFC_HUD/assets/rank_champion_C.png|3beddc6e1051c85fa35adc8656d3a31accefab937b83e36d6cffa67b9d94e349
Editable_UFC_HUD/assets/ufc_wordmark_white.png|6bbda2dbf0df5efc31814bc3c002be3f0df5aeef28476318b47b642bc10dc576
Editable_UFC_HUD/assets/rank_badges.js|5817383bec2325a5cb30dc12481206350a760542773368c85ff169289dbd5675
Editable_UFC_HUD/assets/rank_interim_IC.png|f91b306b067d2e701bb977ac1cfd655d28fd5fd2dc496aa2e633e7ccafb143a6
Editable_UFC_HUD/assets/Flag.png|64bb730bd9fb70c2f160ed3c7ab294a22dfed128862a20af07f74c9c97543e9e
Editable_UFC_HUD/assets/flags.js|99e8b424543509bf5a52484bb0c078a882ba4e50e0f36f2fc08719e881c922da
Editable_UFC_HUD/Editable_HUD_Editor.html|3ab493a8676c57a580f852539d39eef53b21e4ebb1ec658feddd83e33e44edd7
Editable_UFC_HUD/Official_Decision_HUD_Editable.svg|2dd989d5f2bbea4462950d660ca745428dcbc57e00f34fef1a0f13b8cccd5aea
Timer_Timeline.txt|01872e3082bacf93aa3fde9fa529ea8a3eafd299c5638f7dbd961c38e1856cef
Build_ProRes4444.bat|d2bb0757d86405f4172e438355297dd0475e1188a1782a96dca99333a90911e5
assets/jszip.min.js|acc7e41455a80765b5fd9c7ee1b8078a6d160bbbca455aeae854de65c947d59e
assets/ufc_wordmark_white.png|6bbda2dbf0df5efc31814bc3c002be3f0df5aeef28476318b47b642bc10dc576
assets/JSZip-LICENSE.txt|566c953c6090b1218ca6217dd7359d45dde46581968586dc607d59a78af6a9c4
UFC_HUD_Studio.html|b0797cb694b5e8441f51d44a8390b1dbe197c26706a5b9350b2aa714ae344bb7
Default_Timer_Setup.json|d636c8c2ae2291302fa201f340eded65a5999b8a8a6b781446146e313274c186
Fight_Timer_HUD.html|a5e4521845f5258747d60223729d1069e21afbfcb5cf625f3314571484af8674
""";
    private static readonly Dictionary<string, string> Files = Manifest
        .Split('\n', StringSplitOptions.RemoveEmptyEntries)
        .Select(s => s.TrimEnd('\r').Split('|'))
        .ToDictionary(a => a[0], a => a[1], StringComparer.Ordinal);
    private static string Hash(Stream stream) => Convert.ToHexString(SHA256.HashData(stream)).ToLowerInvariant();
    private static string HashFile(string path)
    {
        using var f = File.OpenRead(path);
        return Hash(f);
    }
    private static bool ValidFolder(string folder)
    {
        try
        {
            return Files.All(p => File.Exists(Path.Combine(folder, p.Key))
                && HashFile(Path.Combine(folder, p.Key)) == p.Value);
        }
        catch (IOException) { return false; }
        catch (UnauthorizedAccessException) { return false; }
    }
    private static void InstallZip(string zipPath, string folder)
    {
        // Accept exactly the expected content, including recompressed copies of the archive.
        var parent = Path.GetDirectoryName(folder)!;
        Directory.CreateDirectory(parent);
        var staging = Path.Combine(parent, "install-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(staging);
        try
        {
            using var zip = ZipFile.OpenRead(zipPath);
            var entries = zip.Entries.Where(e => !e.FullName.EndsWith("/")).ToArray();
            if (entries.Length != Files.Count || entries.Select(e => e.FullName).Distinct(StringComparer.Ordinal).Count() != Files.Count)
                throw new InvalidDataException("This is not the complete approved UFC HUD Studio package.");
            foreach (var pair in Files)
            {
                var entry = zip.GetEntry(Prefix + pair.Key) ?? throw new InvalidDataException("Missing file: " + pair.Key);
                if (entry.Length > 10_000_000) throw new InvalidDataException("Unexpected file size: " + pair.Key);
                // Only manifest names are written, never arbitrary paths from the ZIP.
                var target = Path.Combine(staging, pair.Key);
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                using (var input = entry.Open())
                using (var output = File.Create(target)) input.CopyTo(output);
                if (HashFile(target) != pair.Value) throw new InvalidDataException("File differs from the approved original: " + pair.Key);
            }
            Directory.CreateDirectory(Path.Combine(staging, "Editable_UFC_HUD", "assets", "flags"));
            if (Directory.Exists(folder)) Directory.Move(folder, folder + "-backup-" + Guid.NewGuid().ToString("N"));
            Directory.Move(staging, folder);
        }
        finally { if (Directory.Exists(staging)) Directory.Delete(staging, true); }
    }
    [STAThread]
    private static int Main(string[] args)
    {
        if (args.Length == 2 && args[0] == "--content-bridge") return ContentBridge.Run(args[1]);
        if (args.Length == 1 && args[0] == "--self-test")
        {
            using var input = new MemoryStream(System.Text.Encoding.UTF8.GetBytes("abc"));
            return Files.Count == 19 && Files.Values.All(h => h.Length == 64)
                && StudioIntegration.SelfTest() && ContentBridge.SelfTest() && ArchiveSha.Length == 64 && Hash(input) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
                ? 0 : 1;
        }
        ApplicationConfiguration.Initialize();
        using var mutex = new Mutex(true, @"Local\JackCraft-UfcHudStudio", out bool first);
        if (!first)
        {
            MessageBox.Show("UFC HUD Studio is already open.", "JackCraft", MessageBoxButtons.OK, MessageBoxIcon.Information);
            return 0;
        }
        var data = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "FilmCraft Custom", "UFC HUD Studio");
        var folder = Path.Combine(data, "Studio-2026-10-16");
        try
        {
            if (!ValidFolder(folder))
            {
                using var picker = new OpenFileDialog
                {
                    Title = "Choose your original UFC HUD Studio Rank Swatch Adjustment ZIP",
                    Filter = "UFC HUD Studio ZIP (*.zip)|*.zip",
                    CheckFileExists = true,
                    InitialDirectory = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "Downloads")
                };
                if (picker.ShowDialog() != DialogResult.OK) return 0;
                InstallZip(picker.FileName, folder);
            }
            using var form = new Form { Text = "UFC HUD Studio — JackCraft", Width = 1500, Height = 1000, MinimumSize = new Size(900, 650), StartPosition = FormStartPosition.CenterScreen };
            using var web = new WebView2 { Dock = DockStyle.Fill };
            form.Controls.Add(web);
            string? inbox = args.Length == 2 && args[0] == "--inbox" ? Path.GetFullPath(args[1]) : null;
            var integration = new StudioIntegration(form, data, inbox);
            form.Shown += async (_, _) =>
            {
                try
                {
                    var env = await CoreWebView2Environment.CreateAsync(userDataFolder: Path.Combine(data, "WebView2"));
                    if (form.IsDisposed) return;
                    await web.EnsureCoreWebView2Async(env);
                    var core = web.CoreWebView2;
                    core.SetVirtualHostNameToFolderMapping("ufc-hud.jackcraft.invalid", folder, CoreWebView2HostResourceAccessKind.Deny);
                    // No host objects or scripting bridge. Only the original local site is navigable.
                    core.Settings.AreHostObjectsAllowed = false;
                    core.Settings.IsWebMessageEnabled = false;
                    core.NavigationStarting += (_, e) => { if (!e.Uri.StartsWith(Origin, StringComparison.Ordinal)) e.Cancel = true; };
                    core.NewWindowRequested += (_, e) => e.Handled = true;
                    integration.Attach(core);
                    core.Navigate(Origin + "UFC_HUD_Studio.html");
                }
                catch (Exception e)
                {
                    MessageBox.Show("Could not start the studio window. Check that Microsoft Edge WebView2 Runtime is installed.\n\n" + e.Message, "JackCraft", MessageBoxButtons.OK, MessageBoxIcon.Error);
                    form.Close();
                }
            };
            Application.Run(form);
            return 0;
        }
        catch (Exception e)
        {
            MessageBox.Show(e.Message, "UFC HUD Studio setup", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }
}
