using System.Diagnostics;
using System.Globalization;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace JackCraft.UfcHud;

// A separate command-line mode of the already bundled Windows host. No browser
// cookies, passwords or tokens are exposed to the editor, command arguments, logs,
// export manifests or project files. All network requests use documented APIs.
internal sealed class ContentBridge(string root)
{
    private sealed class Friendly(string message) : Exception(message) { }
    private static readonly HttpClient Api = new(new HttpClientHandler { AllowAutoRedirect = false })
        { Timeout = TimeSpan.FromMinutes(15) };
    private static readonly HttpClient Media = new() { Timeout = TimeSpan.FromMinutes(15) };
    private const string TwitchScopes = "channel:manage:clips";
    private const string GoogleScopes = "https://www.googleapis.com/auth/youtube.upload https://www.googleapis.com/auth/youtube.readonly";
    private const string MetaVersion = "v27.0";
    private static readonly string[] Providers = ["twitch", "youtube", "instagram", "facebook", "obs", "kick"];

    internal static int Run(string root)
    {
        // WinExe has no console window; Rust supplies explicit inherited pipes.
        using var input = new StreamReader(Console.OpenStandardInput(), Encoding.UTF8);
        using var output = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { AutoFlush = true };
        try
        {
            string line = input.ReadLine() ?? throw new Friendly("Missing Content Studio request.");
            if (line.Length > 1_000_000) throw new Friendly("Request is too large.");
            var request = JsonNode.Parse(line)?.AsObject() ?? throw new Friendly("Invalid request.");
            var bridge = new ContentBridge(Path.GetFullPath(root));
            Directory.CreateDirectory(bridge.rootPath);
            // Only one operation may change an account's rotating tokens at a time.
            using var mutex = new Mutex(false, @"Local\JackCraft-ContentBridge-v1");
            bool held;
            try { held = mutex.WaitOne(0); } catch (AbandonedMutexException) { held = true; }
            if (!held) throw new Friendly("Another Content Studio operation is running.");
            try
            {
                var result = bridge.Dispatch(request).GetAwaiter().GetResult();
                output.WriteLine(JsonSerializer.Serialize(new { ok = true, result }));
            }
            finally { mutex.ReleaseMutex(); }
            return 0;
        }
        catch (Friendly ex) { output.WriteLine(JsonSerializer.Serialize(new { ok = false, error = ex.Message })); return 1; }
        catch (Exception ex)
        {
            // Exception strings from HTTP libraries may contain signed URLs or OAuth data.
            output.WriteLine(JsonSerializer.Serialize(new { ok = false, error = "Content Studio operation failed (" + ex.GetType().Name + "). Check your connection and account settings." }));
            return 1;
        }
    }
    private string rootPath => root;
    private static string Text(JsonNode? n, string key) => n?[key]?.ToString() ?? "";
    private static string Need(JsonNode n, string key)
    {
        string s = Text(n, key);
        return string.IsNullOrWhiteSpace(s) ? throw new Friendly("Missing " + key + ".") : s;
    }
    private static string E(string value) => Uri.EscapeDataString(value);
    private static string Query(params (string key, string value)[] fields) =>
        string.Join("&", fields.Select(x => E(x.key) + "=" + E(x.value)));
    private static string Timestamp(DateTimeOffset dt) => dt.UtcDateTime.ToString("yyyy-MM-dd'T'HH:mm:ss'Z'", CultureInfo.InvariantCulture);
    private static string Base64Url(byte[] bytes) => Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');
    private static string Digest(string x) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(x))).ToLowerInvariant();
    private static string NumericId(string x) => x.Length is > 0 and <= 40 && x.All(char.IsAsciiDigit)
        ? x : throw new Friendly("The platform returned an invalid account or media identifier.");
    private static void Open(string url) => Process.Start(new ProcessStartInfo(url) { UseShellExecute = true });
    private static JsonArray Array(JsonNode? n, string key) => n?[key] as JsonArray ?? new JsonArray();
    private string AccountFile(string provider)
    {
        if (!Providers.Contains(provider)) throw new Friendly("Unsupported account.");
        return Path.Combine(root, "Credentials", provider + ".bin");
    }
    private JsonObject? Load(string provider)
    {
        var path = AccountFile(provider);
        if (!File.Exists(path)) return null;
        if (new FileInfo(path).Length > 1_000_000) throw new Friendly("Credential file is invalid.");
        return JsonNode.Parse(Protect(File.ReadAllBytes(path), false))?.AsObject();
    }
    private JsonObject Account(string provider) => Load(provider) ?? throw new Friendly("Connect " + provider + " first.");
    private void Save(string provider, JsonObject account)
    {
        string path = AccountFile(provider);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try { File.WriteAllBytes(temp, Protect(Encoding.UTF8.GetBytes(account.ToJsonString()), true)); File.Move(temp, path, true); }
        finally { if (File.Exists(temp)) File.Delete(temp); }
    }
    // App registrations are distinct from account authorisations. Share only
    // developer application configuration, never a user token, across profiles.
    private ContentBridge RegistrationStore()
    {
        string home = root;
        var dir = new DirectoryInfo(root);
        if (dir.Parent?.Name == "Social Profiles" &&
            dir.Name.Length is > 0 and <= 64 && dir.Name.All(char.IsAsciiDigit))
            home = dir.Parent.Parent!.FullName;
        return new ContentBridge(Path.Combine(home, "App Registrations"));
    }
    private static bool CanReuseRegistration(string provider, JsonObject? a) =>
        (provider is "twitch" or "youtube" or "kick") &&
        !string.IsNullOrWhiteSpace(Text(a, "client")) &&
        (provider != "kick" || !string.IsNullOrWhiteSpace(Text(a, "secret")));
    private JsonObject? Registration(string provider)
    {
        if (provider is not ("twitch" or "youtube" or "kick")) return null;
        var saved = RegistrationStore().Load(provider);
        if (CanReuseRegistration(provider, saved)) return saved;
        // Older installations can reuse the current account's app configuration;
        // this does not reuse the existing account's authorization.
        var legacy = Load(provider);
        if (!CanReuseRegistration(provider, legacy)) return null;
        string client = Need(legacy!, "client"), secret = Text(legacy, "secret");
        RememberRegistration(provider, client, secret);
        return new JsonObject { ["client"] = client, ["secret"] = secret };
    }
    private JsonObject RequireRegistration(string provider) =>
        Registration(provider) ?? throw new Friendly("Register the developer application first.");
    private void RememberRegistration(string provider, string client, string secret = "")
    {
        RegistrationStore().Save(provider, new JsonObject { ["client"] = client, ["secret"] = secret });
    }
    private object Status() => Providers.Select(p =>
    {
        bool setup;
        try { setup = Registration(p) != null; } catch { setup = false; }
        try { var a = Load(p); return new { provider = p, connected = a != null, name = Text(a, "name"), id = Text(a, "id"), appRegistered = setup }; }
        catch { return new { provider = p, connected = false, name = "Reconnect required", id = "", appRegistered = setup }; }
    }).ToArray();

    // Windows DPAPI CurrentUser, with UI disabled. No new NuGet dependency.
    [StructLayout(LayoutKind.Sequential)] private struct Blob { public int size; public IntPtr data; }
    [DllImport("crypt32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CryptProtectData(ref Blob input, string? description, IntPtr entropy, IntPtr reserved, IntPtr prompt, uint flags, out Blob output);
    [DllImport("crypt32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CryptUnprotectData(ref Blob input, IntPtr description, IntPtr entropy, IntPtr reserved, IntPtr prompt, uint flags, out Blob output);
    [DllImport("kernel32.dll")] private static extern IntPtr LocalFree(IntPtr memory);
    private static byte[] Protect(byte[] bytes, bool encrypt)
    {
        var input = new Blob { size = bytes.Length, data = Marshal.AllocHGlobal(bytes.Length) };
        Blob result = default;
        try
        {
            Marshal.Copy(bytes, 0, input.data, bytes.Length);
            bool success = encrypt
                ? CryptProtectData(ref input, "JackCraft Content Studio", IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 1, out result)
                : CryptUnprotectData(ref input, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero, 1, out result);
            if (!success || result.size <= 0 || result.size > 2_000_000) throw new Friendly("Windows could not unlock the local account credentials.");
            var output = new byte[result.size];
            Marshal.Copy(result.data, output, 0, output.Length);
            return output;
        }
        finally
        {
            if (result.data != IntPtr.Zero) LocalFree(result.data);
            Marshal.FreeHGlobal(input.data);
            CryptographicOperations.ZeroMemory(bytes);
        }
    }
    internal static bool SelfTest()
    {
        try
        {
            byte[] original = Encoding.UTF8.GetBytes("content bridge test");
            byte[] protectedBytes = Protect(original.ToArray(), true);
            byte[] decrypted = Protect(protectedBytes, false);
            return decrypted.SequenceEqual(original) && Digest("abc").Length == 64 && E("a&b") == "a%26b" && RegistrationSelfTest();
        }
        catch { return false; }
    }

    private static bool RegistrationSelfTest()
    {
        string home = Path.Combine(Path.GetTempPath(), "jackcraft-registration-test-" + Guid.NewGuid().ToString("N"));
        try
        {
            var first = new ContentBridge(home);
            var second = new ContentBridge(Path.Combine(home, "Social Profiles", "123"));
            first.Save("twitch", new JsonObject { ["client"] = "fixture-id", ["token"] = "fixture-user-token" });
            if (second.Registration("twitch") != null) return false;
            first.RememberRegistration("twitch", "fixture-id");
            var reusable = second.Registration("twitch");
            if (Text(reusable,"client") != "fixture-id" || reusable?["token"] != null || second.Load("twitch") != null)
                return false;
            second.RememberRegistration("kick", "fixture-kick-id", "fixture-app-secret");
            var kick = first.Registration("kick");
            return Text(kick,"client") == "fixture-kick-id" && Text(kick,"secret") == "fixture-app-secret" && first.Load("kick") == null;
        }
        finally { if (Directory.Exists(home)) Directory.Delete(home, true); }
    }
    private static async Task<JsonObject> Response(HttpResponseMessage r, string action)
    {
        if (!r.IsSuccessStatusCode) throw new Friendly(action + " failed (HTTP " + (int)r.StatusCode + "). Check account permissions and try again.");
        return JsonNode.Parse(await r.Content.ReadAsStringAsync())?.AsObject() ?? throw new Friendly(action + " returned no data.");
    }
    private static async Task<JsonObject> Form(string url, params (string key, string value)[] fields)
    {
        using var data = new FormUrlEncodedContent(fields.Select(x => new KeyValuePair<string,string>(x.key, x.value)));
        using var r = await Api.PostAsync(url, data);
        return await Response(r, "Authorisation");
    }
    private static async Task<JsonObject> Get(string url, string token, string? client = null)
    {
        using var req = new HttpRequestMessage(HttpMethod.Get, url);
        req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", token);
        if (client != null) req.Headers.Add("Client-Id", client);
        using var r = await Api.SendAsync(req);
        return await Response(r, "Account request");
    }
    private static async Task<JsonObject> Post(string url, string token, params (string key, string value)[] fields)
    {
        using var req = new HttpRequestMessage(HttpMethod.Post, url);
        req.Headers.Authorization = new AuthenticationHeaderValue("Bearer", token);
        req.Content = new FormUrlEncodedContent(fields.Select(x => new KeyValuePair<string,string>(x.key,x.value)));
        using var r = await Api.SendAsync(req);
        return await Response(r, "Platform request");
    }
    private static void TokenFields(JsonObject account, JsonObject token)
    {
        account["token"] = Need(token, "access_token");
        string refresh = Text(token, "refresh_token");
        if (refresh.Length > 0) account["refresh"] = refresh;
        long seconds = long.TryParse(Text(token,"expires_in"), NumberStyles.Integer, CultureInfo.InvariantCulture, out var expiry) ? expiry : 3600;
        account["expires"] = DateTimeOffset.UtcNow.AddSeconds(Math.Clamp(seconds, 30, 86400 * 90)).ToUnixTimeSeconds();
    }
    private async Task<object> ConnectTwitch(JsonObject request)
    {
        string client = (request["useSaved"]?.GetValue<bool>() == true ? Need(RequireRegistration("twitch"), "client") : Need(request, "clientId")).Trim();
        var start = await Form("https://id.twitch.tv/oauth2/device", ("client_id", client), ("scopes", TwitchScopes));
        string device = Need(start, "device_code");
        string uri = Need(start, "verification_uri");
        if (!Uri.TryCreate(uri, UriKind.Absolute, out var parsed) || parsed.Scheme != "https" || parsed.Host != "www.twitch.tv")
            throw new Friendly("Unexpected Twitch verification address.");
        Open(uri);
        var deadline = DateTimeOffset.UtcNow.AddSeconds(Math.Min(600, start["expires_in"]?.GetValue<int>() ?? 600));
        int interval = Math.Clamp(start["interval"]?.GetValue<int>() ?? 5, 5, 60);
        while (DateTimeOffset.UtcNow < deadline)
        {
            await Task.Delay(TimeSpan.FromSeconds(interval));
            using var form = new FormUrlEncodedContent(new Dictionary<string,string> {
                ["client_id"] = client, ["scopes"] = TwitchScopes, ["device_code"] = device,
                ["grant_type"] = "urn:ietf:params:oauth:grant-type:device_code" });
            using var r = await Api.PostAsync("https://id.twitch.tv/oauth2/token", form);
            if (!r.IsSuccessStatusCode)
            {
                var reason = JsonNode.Parse(await r.Content.ReadAsStringAsync());
                string msg = Text(reason, "message");
                if (msg == "authorization_pending") continue;
                if (msg == "slow_down") { interval = Math.Min(60, interval + 5); continue; }
                throw new Friendly("Twitch authorisation was declined, invalid or expired. Reconnect to try again.");
            }
            var token = await Response(r, "Twitch authorisation");
            var a = new JsonObject { ["client"] = client };
            TokenFields(a, token);
            var identity = await Get("https://id.twitch.tv/oauth2/validate", Need(a,"token"));
            a["id"] = NumericId(Need(identity, "user_id"));
            a["name"] = Need(identity, "login");
            RememberRegistration("twitch", client);
            Save("twitch", a);
            return Status();
        }
        throw new Friendly("Twitch authorisation timed out.");
    }
    private async Task<JsonObject> ValidTwitch()
    {
        var a = Account("twitch");
        if ((a["expires"]?.GetValue<long>() ?? 0) <= DateTimeOffset.UtcNow.AddMinutes(5).ToUnixTimeSeconds())
        {
            var token = await Form("https://id.twitch.tv/oauth2/token", ("grant_type","refresh_token"), ("refresh_token",Need(a,"refresh")), ("client_id",Need(a,"client")));
            TokenFields(a, token);
            Save("twitch", a);
        }
        var identity = await Get("https://id.twitch.tv/oauth2/validate", Need(a,"token"));
        if (Text(identity,"user_id") != Need(a,"id")) throw new Friendly("Twitch account changed; reconnect.");
        return a;
    }
    private static Task<JsonObject> TwitchGet(JsonObject a, string path) => Get("https://api.twitch.tv/helix/" + path, Need(a,"token"), Need(a,"client"));
    private async Task<object> SyncTwitch(JsonObject request)
    {
        var a = await ValidTwitch();
        var id = Need(a, "id");
        int days = Math.Clamp(request["days"]?.GetValue<int>() ?? 7, 1, 30);
        var limit = Math.Clamp(request["limit"]?.GetValue<int>() ?? 20, 1, 100);
        var collected = new List<object>();
        var failures = new List<string>();
        string cursor = "";
        int downloaded = 0;
        for (int page = 0; page < 5 && downloaded < limit; page++)
        {
            string query = Query(("broadcaster_id", id), ("first","100"), ("started_at",Timestamp(DateTimeOffset.UtcNow.AddDays(-days))),
                ("ended_at",Timestamp(DateTimeOffset.UtcNow)));
            if (cursor.Length > 0) query += "&after=" + E(cursor);
            var list = await TwitchGet(a, "clips?" + query);
            foreach (var clip in Array(list,"data").OfType<JsonObject>())
            {
                string cid = Need(clip,"id");
                try
                {
                    var dir = Path.Combine(root, "Media", "Twitch");
                    Directory.CreateDirectory(dir);
                    string path = Path.Combine(dir, Digest(cid) + ".mp4");
                    if (!File.Exists(path))
                    {
                        if (downloaded >= limit) continue;
                        await DownloadClip(a, cid, path);
                        downloaded++;
                    }
                    collected.Add(new { id = "twitch:" + cid, source = "Twitch", title = Text(clip,"title"),
                        creator = Text(clip,"creator_name"), url = Text(clip,"url"), created = Text(clip,"created_at"),
                        duration = clip["duration"]?.GetValue<double>() ?? 0, views = clip["view_count"]?.GetValue<long>() ?? 0, path });
                }
                catch (Friendly ex) { failures.Add(ex.Message); }
                catch (Exception ex) { failures.Add("Clip download failed (" + ex.GetType().Name + ")."); }
            }
            cursor = Text(list["pagination"],"cursor");
            if (string.IsNullOrEmpty(cursor)) break;
        }
        return new { entries = collected, downloaded, errors = failures };
    }
    private static async Task DownloadClip(JsonObject a, string clip, string target)
    {
        string id = Need(a,"id");
        var urls = await TwitchGet(a, "clips/downloads?" + Query(("broadcaster_id",id),("editor_id",id),("clip_id",clip)));
        string url = Text(Array(urls,"data").FirstOrDefault(),"landscape_download_url");
        if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) || uri.Scheme != "https")
            throw new Friendly("Twitch did not provide an authorised clip download.");
        string temp = target + "." + Guid.NewGuid().ToString("N") + ".partial";
        try
        {
            using var response = await Media.GetAsync(uri, HttpCompletionOption.ResponseHeadersRead);
            if (!response.IsSuccessStatusCode) throw new Friendly("Clip download failed (HTTP " + (int)response.StatusCode + ").");
            const long max = 1024L * 1024 * 1024;
            if (response.Content.Headers.ContentLength > max) throw new Friendly("Clip exceeds download size limit.");
            using var src = await response.Content.ReadAsStreamAsync();
            await using (var dst = File.Open(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                byte[] buffer = new byte[65536];
                long total = 0;
                int read;
                while ((read = await src.ReadAsync(buffer)) > 0)
                {
                    total += read;
                    if (total > max) throw new Friendly("Clip exceeds download size limit.");
                    await dst.WriteAsync(buffer.AsMemory(0,read));
                }
                if (total < 1024 || response.Content.Headers.ContentLength is long expected && total != expected)
                    throw new Friendly("Clip download was incomplete.");
            }
            File.Move(temp, target);
        }
        finally { if (File.Exists(temp)) File.Delete(temp); }
    }
    private async Task<object> ListVods()
    {
        var a = await ValidTwitch();
        var r = await TwitchGet(a, "videos?" + Query(("user_id",Need(a,"id")),("first","50"),("type","archive")));
        return Array(r,"data").OfType<JsonObject>().Select(x => new { id = Text(x,"id"), title = Text(x,"title"), url = Text(x,"url"), duration = Text(x,"duration"), created = Text(x,"created_at") }).ToArray();
    }
    private async Task<object> ClipVod(JsonObject request)
    {
        var a = await ValidTwitch();
        string vod = NumericId(Need(request,"vodId"));
        string id = Need(a,"id");
        int end = request["endSeconds"]?.GetValue<int>() ?? 0;
        int duration = request["duration"]?.GetValue<int>() ?? 30;
        if (duration < 5 || duration > 60 || end < duration) throw new Friendly("Choose a valid 5–60 second VOD segment.");
        var check = await TwitchGet(a,"videos?id=" + E(vod));
        if (Text(Array(check,"data").FirstOrDefault(),"user_id") != id) throw new Friendly("Select a VOD belonging to the connected Twitch account.");
        using var r = new HttpRequestMessage(HttpMethod.Post, "https://api.twitch.tv/helix/videos/clips?" + Query(
            ("editor_id",id),("broadcaster_id",id),("vod_id",vod),("vod_offset",end.ToString(CultureInfo.InvariantCulture)),
            ("duration",duration.ToString(CultureInfo.InvariantCulture)),("title",Need(request,"title"))));
        r.Headers.Authorization = new AuthenticationHeaderValue("Bearer",Need(a,"token")); r.Headers.Add("Client-Id",Need(a,"client"));
        using var response = await Api.SendAsync(r);
        var data = await Response(response,"Create Twitch clip");
        return new { message = "Twitch accepted the VOD clip. Refresh the inbox after processing.", clipId = Text(Array(data,"data").FirstOrDefault(),"id") };
    }

    // Google installed-app OAuth: loopback-only, random port, PKCE and state.
    private async Task<object> ConnectYouTube(JsonObject request)
    {
        string client, secret;
        if (request["useSaved"]?.GetValue<bool>() == true)
        {
            var registration = RequireRegistration("youtube");
            client = Need(registration,"client"); secret = Text(registration,"secret");
        }
        else
        {
            string file = Need(request,"clientFile");
            if (new FileInfo(file).Length > 100_000) throw new Friendly("Choose a Google desktop OAuth client JSON file.");
            var installed = JsonNode.Parse(await File.ReadAllTextAsync(file))?["installed"] ?? throw new Friendly("Google OAuth client must be of type Desktop app.");
            client = Need(installed,"client_id"); secret = Text(installed,"client_secret");
        }
        string verifier = Base64Url(RandomNumberGenerator.GetBytes(48)), state = Base64Url(RandomNumberGenerator.GetBytes(32));
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        string redirect = "http://127.0.0.1:" + ((IPEndPoint)listener.LocalEndpoint).Port + "/";
        using var cts = new CancellationTokenSource(TimeSpan.FromMinutes(5));
        string code = "";
        try
        {
            Open("https://accounts.google.com/o/oauth2/v2/auth?" + Query(("client_id",client),("redirect_uri",redirect),
                ("response_type","code"),("scope",GoogleScopes),("access_type","offline"),("prompt","consent"),
                ("state",state),("code_challenge",Base64Url(SHA256.HashData(Encoding.ASCII.GetBytes(verifier)))),("code_challenge_method","S256")));
            while (!cts.IsCancellationRequested && code.Length == 0)
            {
                using var tcp = await listener.AcceptTcpClientAsync(cts.Token);
                using var stream = tcp.GetStream();
                byte[] bytes = new byte[16384];
                int n = 0;
                while (n < bytes.Length)
                {
                    int got = await stream.ReadAsync(bytes.AsMemory(n, Math.Min(1024, bytes.Length-n)), cts.Token);
                    if (got == 0) break; n += got;
                    if (Encoding.ASCII.GetString(bytes,0,n).Contains("\r\n\r\n",StringComparison.Ordinal)) break;
                }
                string first = Encoding.ASCII.GetString(bytes,0,n).Split("\r\n")[0];
                string[] parts = first.Split(' ');
                bool valid = parts.Length >= 3 && parts[0] == "GET" && parts[1].StartsWith("/?",StringComparison.Ordinal);
                if (valid && Uri.TryCreate(redirect.TrimEnd('/') + parts[1],UriKind.Absolute,out var callback))
                {
                    var fields = callback.Query.TrimStart('?').Split('&').Select(x => x.Split('=',2)).Where(x => x.Length == 2)
                        .GroupBy(x=>Uri.UnescapeDataString(x[0])).ToDictionary(g=>g.Key,g=>Uri.UnescapeDataString(g.First()[1]));
                    if (fields.TryGetValue("state",out var received) && received == state)
                    {
                        if (fields.ContainsKey("error")) throw new Friendly("YouTube authorisation was declined.");
                        fields.TryGetValue("code",out code); code ??= "";
                    }
                }
                string body = code.Length > 0 ? "JackCraft received authorisation. You can close this tab." : "Not a valid JackCraft authorisation callback.";
                string reply = "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\nContent-Length: " + Encoding.UTF8.GetByteCount(body) + "\r\n\r\n" + body;
                await stream.WriteAsync(Encoding.UTF8.GetBytes(reply),cts.Token);
            }
        }
        finally { listener.Stop(); }
        if (code.Length == 0) throw new Friendly("YouTube authorisation timed out.");
        var token = await Form("https://oauth2.googleapis.com/token", ("client_id",client),("client_secret",secret),("code",code),
            ("code_verifier",verifier),("redirect_uri",redirect),("grant_type","authorization_code"));
        var a = new JsonObject { ["client"] = client, ["secret"] = secret };
        TokenFields(a,token);
        var channel = await Get("https://youtube.googleapis.com/youtube/v3/channels?part=snippet&mine=true",Need(a,"token"));
        var firstChannel = Array(channel,"items").FirstOrDefault() ?? throw new Friendly("No YouTube channel was found for this login.");
        a["id"] = Need(firstChannel,"id"); a["name"] = Need(firstChannel["snippet"]!,"title");
        RememberRegistration("youtube", client, secret);
        Save("youtube",a);
        return Status();
    }
    private async Task<JsonObject> ValidYouTube()
    {
        var a = Account("youtube");
        if ((a["expires"]?.GetValue<long>() ?? 0) <= DateTimeOffset.UtcNow.AddMinutes(5).ToUnixTimeSeconds())
        {
            var token = await Form("https://oauth2.googleapis.com/token",("client_id",Need(a,"client")),("client_secret",Text(a,"secret")),
                ("refresh_token",Need(a,"refresh")),("grant_type","refresh_token"));
            TokenFields(a,token); Save("youtube",a);
        }
        return a;
    }
    private static FileStream Video(JsonObject request)
    {
        string path = Need(request,"path");
        if (!string.Equals(Path.GetExtension(path),".mp4",StringComparison.OrdinalIgnoreCase)) throw new Friendly("Choose a rendered MP4 first.");
        var stream = File.OpenRead(path);
        if (stream.Length <= 0) { stream.Dispose(); throw new Friendly("The exported MP4 is empty."); }
        return stream;
    }
    private async Task<object> PublishYouTube(JsonObject request)
    {
        var a = await ValidYouTube();
        if (Text(request,"account") != Need(a,"id")) throw new Friendly("The publishing account changed. Review the queue again.");
        string title = Need(request,"title");
        string privacy = Text(request,"privacy");
        if (title.Length > 100 || !new[]{"private","unlisted","public"}.Contains(privacy)) throw new Friendly("Check the YouTube title and privacy setting.");
        using var file = Video(request);
        var status = new JsonObject { ["privacyStatus"] = privacy, ["selfDeclaredMadeForKids"] = request["madeForKids"]?.GetValue<bool>() ?? false };
        string publishAt = Text(request,"publishAt");
        if (publishAt.Length > 0)
        {
            if (privacy != "private" || !DateTimeOffset.TryParse(publishAt,CultureInfo.InvariantCulture,DateTimeStyles.AssumeUniversal,out var when) || when <= DateTimeOffset.UtcNow)
                throw new Friendly("Scheduled uploads must be private and have a future ISO date and time.");
            status["publishAt"] = Timestamp(when);
        }
        var metadata = new JsonObject { ["snippet"] = new JsonObject { ["title"] = title, ["description"] = Text(request,"description"), ["categoryId"]="22" }, ["status"] = status };
        using var start = new HttpRequestMessage(HttpMethod.Post, "https://youtube.googleapis.com/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status");
        start.Headers.Authorization = new AuthenticationHeaderValue("Bearer",Need(a,"token"));
        start.Headers.Add("X-Upload-Content-Length",file.Length.ToString(CultureInfo.InvariantCulture));
        start.Headers.Add("X-Upload-Content-Type","video/mp4");
        start.Content = new StringContent(metadata.ToJsonString(),Encoding.UTF8,"application/json");
        using var session = await Api.SendAsync(start);
        if (!session.IsSuccessStatusCode) throw new Friendly("YouTube upload setup failed (HTTP " + (int)session.StatusCode + ").");
        var location = session.Headers.Location;
        if (location == null || !location.IsAbsoluteUri || location.Scheme != "https" || !new[]{"www.googleapis.com","youtube.googleapis.com","upload.youtube.com"}.Contains(location.Host))
            throw new Friendly("YouTube returned an unexpected upload address.");
        using var upload = new HttpRequestMessage(HttpMethod.Put,location);
        upload.Headers.Authorization = new AuthenticationHeaderValue("Bearer",Need(a,"token"));
        upload.Content = new StreamContent(file); upload.Content.Headers.ContentType = new MediaTypeHeaderValue("video/mp4");
        upload.Content.Headers.ContentLength = file.Length;
        using var r = await Api.SendAsync(upload);
        var result = await Response(r,"YouTube upload (check Studio before retrying)");
        string videoId = Need(result,"id");
        return new { id = videoId, message = "YouTube accepted the upload; processing may continue.", url = "https://studio.youtube.com/video/" + E(videoId) + "/edit" };
    }

    // Meta requires an approved app and a professional Instagram account / Page.
    // Tokens are provided by the account owner from official developer tools.
    private async Task<object> ConnectMeta(string provider, JsonObject request)
    {
        string token = Need(request,"token");
        string host = provider == "instagram" ? "https://graph.instagram.com/" : "https://graph.facebook.com/";
        var me = await Get(host + MetaVersion + "/me?fields=" + (provider == "instagram" ? "user_id,username" : "id,name"),token);
        string id = NumericId(Text(me,provider == "instagram" ? "user_id" : "id"));
        string name = Need(me,provider == "instagram" ? "username" : "name");
        if (provider == "facebook" && id != NumericId(Need(request,"pageId"))) throw new Friendly("Use a Page access token for the specified Facebook Page.");
        Save(provider,new JsonObject { ["id"] = id, ["name"] = name, ["token"] = token });
        return Status();
    }
    private async Task<object> PublishInstagram(JsonObject request)
    {
        var a = Account("instagram");
        string id = Need(a,"id"), token = Need(a,"token");
        if (Text(request,"account") != id) throw new Friendly("The Instagram account changed. Review the queue again.");
        using var file = Video(request);
        string graph = "https://graph.instagram.com/" + MetaVersion + "/";
        var container = await Post(graph + id + "/media", token, ("media_type","REELS"),("upload_type","resumable"),("caption",Text(request,"description")));
        string cid = NumericId(Need(container,"id"));
        using var upload = new HttpRequestMessage(HttpMethod.Post,"https://rupload.facebook.com/ig-api-upload/" + MetaVersion + "/" + cid);
        upload.Headers.Authorization = new AuthenticationHeaderValue("OAuth",token);
        upload.Headers.Add("offset","0"); upload.Headers.Add("file_size",file.Length.ToString(CultureInfo.InvariantCulture));
        upload.Content = new StreamContent(file); upload.Content.Headers.ContentType = new MediaTypeHeaderValue("application/octet-stream");
        using var r = await Api.SendAsync(upload);
        var up = await Response(r,"Instagram upload");
        if (up["success"]?.GetValue<bool>() != true) throw new Friendly("Instagram did not accept the video.");
        for (int i=0;i<10;i++)
        {
            var check = await Get(graph + cid + "?fields=status_code",token);
            string state = Text(check,"status_code");
            if (state == "FINISHED")
            {
                var pub = await Post(graph + id + "/media_publish",token,("creation_id",cid));
                return new { id = Need(pub,"id"), message="Instagram accepted the Reel publication.", url="https://www.instagram.com/" };
            }
            if (state is "ERROR" or "EXPIRED") throw new Friendly("Instagram could not process this Reel.");
            await Task.Delay(TimeSpan.FromSeconds(30));
        }
        throw new Friendly("Instagram is still processing. Check your account before importing or publishing again.");
    }
    private async Task<object> PublishFacebook(JsonObject request)
    {
        var a = Account("facebook"); string id = Need(a,"id"), token = Need(a,"token");
        if (Text(request,"account") != id) throw new Friendly("The Facebook Page changed. Review the queue again.");
        using var file = Video(request);
        string endpoint = "https://graph.facebook.com/" + MetaVersion + "/" + id + "/video_reels";
        var start = await Post(endpoint,token,("upload_phase","START"));
        string video = NumericId(Need(start,"video_id"));
        if (!Uri.TryCreate(Need(start,"upload_url"),UriKind.Absolute,out var url) || url.Scheme != "https" || url.Host != "rupload.facebook.com")
            throw new Friendly("Facebook returned an unexpected upload address.");
        using var upload = new HttpRequestMessage(HttpMethod.Post,url);
        upload.Headers.Authorization = new AuthenticationHeaderValue("OAuth",token);
        upload.Headers.Add("offset","0"); upload.Headers.Add("file_size",file.Length.ToString(CultureInfo.InvariantCulture));
        upload.Content = new StreamContent(file); upload.Content.Headers.ContentType = new MediaTypeHeaderValue("application/octet-stream");
        using var r = await Api.SendAsync(upload); var up = await Response(r,"Facebook Reel upload");
        if (up["success"]?.GetValue<bool>() != true) throw new Friendly("Facebook did not accept the video.");
        var pub = await Post(endpoint,token,("upload_phase","FINISH"),("video_id",video),("video_state","PUBLISHED"),("description",Text(request,"description")),("title",Text(request,"title")));
        if (pub["success"]?.GetValue<bool>() != true) throw new Friendly("Facebook did not confirm publication. Check the Page before retrying.");
        return new { id=video, message="Facebook accepted the Reel; processing may continue.", url="https://www.facebook.com/" };
    }

    private static async Task SendWs(ClientWebSocket socket, object value, CancellationToken ct) =>
        await socket.SendAsync(new ArraySegment<byte>(Encoding.UTF8.GetBytes(JsonSerializer.Serialize(value))),WebSocketMessageType.Text,true,ct);
    private static async Task<JsonObject> ReceiveWs(ClientWebSocket socket, CancellationToken ct)
    {
        using var stream = new MemoryStream(); byte[] buffer = new byte[8192];
        WebSocketReceiveResult r;
        do
        {
            r=await socket.ReceiveAsync(new ArraySegment<byte>(buffer),ct);
            if (r.MessageType != WebSocketMessageType.Text) throw new Friendly("OBS closed the connection.");
            stream.Write(buffer,0,r.Count);
            if (stream.Length > 1024*1024) throw new Friendly("OBS response exceeds limit.");
        } while (!r.EndOfMessage);
        return JsonNode.Parse(stream.ToArray())?.AsObject() ?? throw new Friendly("Invalid OBS response.");
    }
    private static async Task<JsonObject> ObsRequest(ClientWebSocket socket, string type, CancellationToken ct)
    {
        string id = Guid.NewGuid().ToString("N");
        await SendWs(socket,new { op=6,d=new { requestType=type,requestId=id } },ct);
        while (true)
        {
            var r=await ReceiveWs(socket,ct);
            if (r["op"]?.GetValue<int>() != 7 || Text(r["d"],"requestId") != id) continue;
            if (r["d"]?["requestStatus"]?["result"]?.GetValue<bool>() != true)
                throw new Friendly("OBS could not perform " + type + ". Enable the requested output in OBS.");
            return r["d"]?["responseData"] as JsonObject ?? new JsonObject();
        }
    }
    private static async Task<ClientWebSocket> ObsSocket(JsonObject a, CancellationToken ct)
    {
        int port=a["port"]?.GetValue<int>() ?? 4455;
        if (port is < 1 or > 65535) throw new Friendly("Invalid OBS WebSocket port.");
        var socket=new ClientWebSocket();
        try
        {
            await socket.ConnectAsync(new Uri("ws://127.0.0.1:"+port),ct);
            var hello=await ReceiveWs(socket,ct);
            if (hello["op"]?.GetValue<int>() != 0) throw new Friendly("Expected OBS WebSocket v5.");
            var d=new JsonObject { ["rpcVersion"]=1,["eventSubscriptions"]=0 };
            var auth=hello["d"]?["authentication"];
            if (auth != null)
            {
                string password=Text(a,"password");
                string secret=Convert.ToBase64String(SHA256.HashData(Encoding.UTF8.GetBytes(password+Need(auth,"salt"))));
                d["authentication"]=Convert.ToBase64String(SHA256.HashData(Encoding.UTF8.GetBytes(secret+Need(auth,"challenge"))));
            }
            await SendWs(socket,new { op=1,d },ct);
            if ((await ReceiveWs(socket,ct))["op"]?.GetValue<int>() != 2) throw new Friendly("OBS authentication failed.");
            return socket;
        }
        catch { socket.Dispose(); throw; }
    }
    private async Task<object> ConnectObs(JsonObject request)
    {
        var a=new JsonObject { ["name"]="OBS on this PC",["port"]=request["port"]?.GetValue<int>()??4455,["password"]=Text(request,"password") };
        using var cts=new CancellationTokenSource(TimeSpan.FromSeconds(15));
        using var socket=await ObsSocket(a,cts.Token);
        await ObsRequest(socket,"GetVersion",cts.Token); Save("obs",a); return Status();
    }
    private async Task<object> SaveReplay()
    {
        var a=Account("obs"); using var cts=new CancellationTokenSource(TimeSpan.FromSeconds(30));
        using var socket=await ObsSocket(a,cts.Token);
        var status=await ObsRequest(socket,"GetReplayBufferStatus",cts.Token);
        if (status["outputActive"]?.GetValue<bool>() != true) throw new Friendly("Start the replay buffer in OBS first.");
        string old="";
        try { old=Text(await ObsRequest(socket,"GetLastReplayBufferReplay",cts.Token),"savedReplayPath"); } catch(Friendly) {}
        await ObsRequest(socket,"SaveReplayBuffer",cts.Token);
        for(int i=0;i<20;i++)
        {
            await Task.Delay(1000,cts.Token);
            string path;
            try { path=Text(await ObsRequest(socket,"GetLastReplayBufferReplay",cts.Token),"savedReplayPath"); } catch(Friendly) { continue; }
            if(path.Length>0 && path!=old && File.Exists(path) && new FileInfo(path).Length>0)
                return new { path, message="OBS replay saved." };
        }
        throw new Friendly("OBS has not reported a new replay yet. Check its recording folder.");
    }
    private const string KickRedirect = "http://localhost:47831/callback";
    // Per-profile developer registration: no shared client secret in the installer.
    // Authorize only user:read via the registered loopback callback and PKCE.
    private async Task<object> ConnectKickBrowser(JsonObject request)
    {
        var registration = request["useSaved"]?.GetValue<bool>() == true ? RequireRegistration("kick") : null;
        var client = (registration == null ? Need(request,"clientId") : Need(registration,"client")).Trim();
        var secret = (registration == null ? Need(request,"clientSecret") : Need(registration,"secret")).Trim();
        var verifier = Base64Url(RandomNumberGenerator.GetBytes(48));
        var state = Base64Url(RandomNumberGenerator.GetBytes(32));
        var listener = new TcpListener(IPAddress.Loopback,47831);
        try { listener.Start(); }
        catch (SocketException) { throw new Friendly("KICK callback port 47831 is in use. Close other apps using that port and try again."); }
        using var cts = new CancellationTokenSource(TimeSpan.FromMinutes(5));
        string code="";
        try
        {
            Open("https://id.kick.com/oauth/authorize?" + Query(("client_id",client),("redirect_uri",KickRedirect),
                ("response_type","code"),("scope","user:read"),("state",state),
                ("code_challenge",Base64Url(SHA256.HashData(Encoding.ASCII.GetBytes(verifier)))),("code_challenge_method","S256")));
            while (code.Length==0)
            {
                using var tcp=await listener.AcceptTcpClientAsync(cts.Token);
                using var stream=tcp.GetStream();
                byte[] bytes=new byte[16384];
                int n=0;
                while(n<bytes.Length){
                    int read=await stream.ReadAsync(bytes.AsMemory(n,Math.Min(1024,bytes.Length-n)),cts.Token);
                    if(read==0)break;
                    n+=read;
                    if(Encoding.ASCII.GetString(bytes,0,n).Contains("\r\n\r\n",StringComparison.Ordinal))break;
                }
                var parts=Encoding.ASCII.GetString(bytes,0,n).Split("\r\n")[0].Split(' ');
                if(parts.Length>=3&&parts[0]=="GET"&&parts[1].StartsWith("/callback?",StringComparison.Ordinal)&&
                    Uri.TryCreate("http://localhost:47831"+parts[1],UriKind.Absolute,out var uri)&&uri.AbsolutePath=="/callback"){
                    var values=uri.Query.TrimStart('?').Split('&').Select(x=>x.Split('=',2)).Where(x=>x.Length==2)
                        .GroupBy(x=>Uri.UnescapeDataString(x[0])).ToDictionary(g=>g.Key,g=>Uri.UnescapeDataString(g.First()[1]));
                    if(values.TryGetValue("state",out var received)&&received==state){
                        if(values.ContainsKey("error"))throw new Friendly("KICK authorisation was declined.");
                        if(values.TryGetValue("code",out var receivedCode))code=receivedCode;
                    }
                }
                string body=code.Length>0?"JackCraft received KICK authorisation. You can close this tab.":"Not a valid JackCraft authorisation callback.";
                string reply="HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\nContent-Length: "+Encoding.UTF8.GetByteCount(body)+"\r\n\r\n"+body;
                await stream.WriteAsync(Encoding.UTF8.GetBytes(reply),cts.Token);
            }
        }
        catch(OperationCanceledException){throw new Friendly("KICK authorisation timed out.");}
        finally {listener.Stop();}
        var token=await Form("https://id.kick.com/oauth/token",("client_id",client),("client_secret",secret),
            ("code",code),("code_verifier",verifier),("redirect_uri",KickRedirect),("grant_type","authorization_code"));
        var a=new JsonObject{["client"]=client,["secret"]=secret};
        TokenFields(a,token);
        var who=await Get("https://api.kick.com/public/v1/users",Need(a,"token"));
        var me=Array(who,"data").FirstOrDefault()??throw new Friendly("KICK returned no connected user.");
        a["id"]=NumericId(Need(me,"user_id"));a["name"]=Need(me,"name");
        RememberRegistration("kick",client,secret);
        Save("kick",a);return Status();
    }
    private async Task<object> VerifyAccount(string provider)
    {
        var a=Account(provider);
        switch(provider){
            case "twitch": await ValidTwitch();break;
            case "youtube":
                a=await ValidYouTube();
                var channels=await Get("https://youtube.googleapis.com/youtube/v3/channels?part=snippet&mine=true",Need(a,"token"));
                if(!Array(channels,"items").Any(x=>Text(x,"id")==Need(a,"id")))throw new Friendly("YouTube account does not match the saved channel. Reconnect.");
                break;
            case "instagram":
            case "facebook":
                bool ig=provider=="instagram";
                var me=await Get((ig?"https://graph.instagram.com/":"https://graph.facebook.com/")+MetaVersion+"/me?fields="+(ig?"user_id,username":"id,name"),Need(a,"token"));
                if(Text(me,ig?"user_id":"id")!=Need(a,"id"))throw new Friendly("Meta account does not match the saved account. Reconnect.");
                break;
            case "obs":
                using(var cts=new CancellationTokenSource(TimeSpan.FromSeconds(15))){
                    using var socket=await ObsSocket(a,cts.Token);await ObsRequest(socket,"GetVersion",cts.Token);
                }
                break;
            case "kick":
                if(a["expires"]?.GetValue<long>() is long exp&&exp<=DateTimeOffset.UtcNow.AddMinutes(5).ToUnixTimeSeconds()){
                    var token=await Form("https://id.kick.com/oauth/token",("client_id",Need(a,"client")),("client_secret",Need(a,"secret")),("refresh_token",Need(a,"refresh")),("grant_type","refresh_token"));
                    TokenFields(a,token);Save("kick",a);
                }
                var users=await Get("https://api.kick.com/public/v1/users",Need(a,"token"));
                if(!Array(users,"data").Any(x=>Text(x,"user_id")==Need(a,"id")))throw new Friendly("KICK account does not match the saved account. Reconnect.");
                break;
            default:throw new Friendly("Unsupported account.");
        }
        return new {message=provider+" connection verified for "+Text(a,"name")+". No content was posted."};
    }
    private async Task<object> ConnectKick(JsonObject request)
    {
        // KICK currently exposes channel/user metadata but not a public clip/VOD downloader.
        string token=Need(request,"token");
        var data=await Get("https://api.kick.com/public/v1/users",token);
        var me=Array(data,"data").FirstOrDefault()??throw new Friendly("KICK returned no connected user.");
        Save("kick",new JsonObject { ["id"]=NumericId(Need(me,"user_id")),["name"]=Need(me,"name"),["token"]=token });
        return Status();
    }
    private async Task<object> Dispatch(JsonObject r)
    {
        switch(Need(r,"op"))
        {
            case "status": return Status();
            case "disconnect": File.Delete(AccountFile(Need(r,"provider"))); return Status();
            case "connect_twitch": return await ConnectTwitch(r);
            case "sync_twitch": return await SyncTwitch(r);
            case "list_vods": return await ListVods();
            case "clip_vod": return await ClipVod(r);
            case "connect_youtube": return await ConnectYouTube(r);
            case "connect_instagram": return await ConnectMeta("instagram",r);
            case "connect_facebook": return await ConnectMeta("facebook",r);
            case "connect_kick": return await ConnectKick(r);
            case "connect_kick_browser": return await ConnectKickBrowser(r);
            case "verify_account": return await VerifyAccount(Need(r,"provider"));
            case "connect_obs": return await ConnectObs(r);
            case "save_replay": return await SaveReplay();
            case "publish_youtube": return await PublishYouTube(r);
            case "publish_instagram": return await PublishInstagram(r);
            case "publish_facebook": return await PublishFacebook(r);
            case "account_id":
                var a=Account(Need(r,"provider"));
                return new { id=Text(a,"id"), name=Text(a,"name") };
            default: throw new Friendly("Unknown Content Studio operation.");
        }
    }
}
