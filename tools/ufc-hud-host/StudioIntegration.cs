using System.IO.Compression;
using System.Text.Json;
using Microsoft.Web.WebView2.Core;

namespace JackCraft.UfcHud;

/// Native controls around the verified original editor. No script bridge or host objects
/// are exposed to the page. The original timer export and original SVG renderer do the work.
internal sealed class StudioIntegration
{
    private const string Origin = "https://ufc-hud.jackcraft.invalid/";
    private const int MaxProfileBytes = 16 * 1024 * 1024;
    private readonly string profiles;
    private readonly string? inbox;
    private readonly Label status = new() { AutoSize = true, Text = "Save a HUD setup or add it to the timeline." };
    private readonly Button save = new() { AutoSize = true, Text = "Save profile…" };
    private readonly Button load = new() { AutoSize = true, Text = "Load profile…" };
    private readonly Button add = new() { AutoSize = true, Text = "Add to Timeline" };
    private CoreWebView2? core;
    private TaskCompletionSource<string>? pending;
    private string? pendingPath, pendingName;

    internal StudioIntegration(Form form, string data, string? inbox)
    {
        this.inbox = inbox;
        profiles = Path.Combine(data, "Profiles");
        var bar = new FlowLayoutPanel { Dock = DockStyle.Bottom, Height = 48, Padding = new Padding(8), WrapContents = false, AutoScroll = true };
        bar.Controls.Add(save);
        bar.Controls.Add(load);
        bar.Controls.Add(add);
        bar.Controls.Add(status);
        form.Controls.Add(bar);
        bar.BringToFront();
        save.Enabled = load.Enabled = add.Enabled = false;
        save.Click += async (_, _) => await Run(Save);
        load.Click += async (_, _) => await Run(Load);
        add.Click += async (_, _) => await Run(Add);
    }

    internal void Attach(CoreWebView2 core)
    {
        this.core = core;
        core.NavigationCompleted += (_, e) => {
            if (e.IsSuccess && core.Source == Origin + "UFC_HUD_Studio.html")
                Enable(true);
        };
        core.DownloadStarting += (_, e) => {
            if (pending == null || pendingPath == null || pendingName == null ||
                !Path.GetFileName(e.ResultFilePath).StartsWith(pendingName, StringComparison.Ordinal) ||
                !e.DownloadOperation.Uri.StartsWith("blob:" + Origin, StringComparison.Ordinal))
                return; // Original downloads remain untouched.
            var completion = pending;
            var destination = pendingPath;
            e.ResultFilePath = destination;
            e.Handled = true;
            var op = e.DownloadOperation;
            void Changed(object? sender, object args)
            {
                if (op.State == CoreWebView2DownloadState.Completed)
                    completion.TrySetResult(destination);
                else if (op.State == CoreWebView2DownloadState.Interrupted)
                    completion.TrySetException(new IOException("HUD rendering download interrupted: " + op.InterruptReason));
            }
            op.StateChanged += Changed;
            Changed(null, EventArgs.Empty);
        };
    }

    private void Enable(bool enabled)
    {
        save.Enabled = load.Enabled = enabled;
        add.Enabled = enabled && inbox != null;
    }
    private async Task Run(Func<Task> operation)
    {
        Enable(false);
        try { await operation(); }
        catch (Exception ex) { status.Text = ex.Message; MessageBox.Show(ex.Message, "UFC HUD Studio", MessageBoxButtons.OK, MessageBoxIcon.Warning); }
        finally { pending = null; pendingPath = pendingName = null; Enable(true); }
    }
    private async Task<JsonElement> Eval(string source)
    {
        if (core == null || core.Source != Origin + "UFC_HUD_Studio.html") throw new InvalidOperationException("Studio is not ready.");
        // The frame is same origin and part of the pinned archive. Eval in its global realm
        // can read the editable SVG editor's lexical state without altering its source.
        string wrapper = "(() => {try {const f=document.getElementById('editor');" +
            "if(!f || !['/Fight_Timer_HUD.html','/Editable_UFC_HUD/Editable_HUD_Editor.html'].includes(f.contentWindow.location.pathname) || f.contentDocument.readyState!=='complete') throw Error('Editor is loading');" +
            "return {ok:true,value:f.contentWindow.eval(" + JsonSerializer.Serialize(source) + ")};" +
            "}catch(e){return {ok:false,error:String(e.message||e)}}})()";
        using var doc = JsonDocument.Parse(await core.ExecuteScriptAsync(wrapper));
        var result = doc.RootElement;
        if (result.ValueKind != JsonValueKind.Object || !result.GetProperty("ok").GetBoolean())
            throw new InvalidOperationException(result.ValueKind == JsonValueKind.Object ? result.GetProperty("error").GetString() : "Editor is loading");
        return result.GetProperty("value").Clone();
    }

    private const string Capture = """
(() => {
 const g=id=>document.getElementById(id);
 if(location.pathname.endsWith('Fight_Timer_HUD.html')){
   const state={}; for(const k of ['name1','name2','colorName1','colorName2','color1','color2','division','customDivision','sponsor'])state[k]=g(k).value;
   Object.assign(state,{round:Number(g('round').value),roundLength:Number(g('roundLength').value),showSponsor:g('showSponsor').checked,layout:document.querySelector('input[name="layout"]:checked').value,width:Number(g('quality').value)});
   return {version:1,kind:'timer',state,part:g('exportPart').value};
 }
 return {version:1,kind:tab,decision:D,tko:T,flagData};
})()
""";

    private async Task Save()
    {
        var setup = await Eval(Capture);
        Directory.CreateDirectory(profiles);
        using var picker = new SaveFileDialog { Title = "Save reusable HUD profile", InitialDirectory = profiles, Filter = "HUD profile (*.json)|*.json", DefaultExt = "json", AddExtension = true, OverwritePrompt = true, FileName = "HUD Setup.json" };
        if (picker.ShowDialog() != DialogResult.OK) { status.Text = "Save cancelled."; return; }
        var bytes = JsonSerializer.SerializeToUtf8Bytes(setup);
        if (bytes.Length > MaxProfileBytes) throw new InvalidDataException("Profile exceeds the 16 MB size limit.");
        var tmp = picker.FileName + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try { File.WriteAllBytes(tmp, bytes); File.Move(tmp, picker.FileName, true); }
        finally { if (File.Exists(tmp)) File.Delete(tmp); }
        status.Text = "Saved profile: " + Path.GetFileNameWithoutExtension(picker.FileName);
    }

    private async Task Load()
    {
        Directory.CreateDirectory(profiles);
        using var picker = new OpenFileDialog { Title = "Load reusable HUD profile", InitialDirectory = profiles, Filter = "HUD profile (*.json)|*.json", CheckFileExists = true };
        if (picker.ShowDialog() != DialogResult.OK) { status.Text = "Load cancelled."; return; }
        if (new FileInfo(picker.FileName).Length > MaxProfileBytes) throw new InvalidDataException("Profile exceeds the 16 MB size limit.");
        using var doc = JsonDocument.Parse(File.ReadAllBytes(picker.FileName));
        var profile = doc.RootElement;
        if (profile.GetProperty("version").GetInt32() != 1) throw new InvalidDataException("Unsupported HUD profile version.");
        string kind = profile.GetProperty("kind").GetString() ?? "";
        string route = kind switch {
            "timer" => "Fight_Timer_HUD.html",
            "decision" => "Editable_UFC_HUD/Editable_HUD_Editor.html",
            "tko" => "Editable_UFC_HUD/Editable_HUD_Editor.html?tab=tko",
            _ => throw new InvalidDataException("Unknown HUD type.")
        };
        // Navigate using the existing studio tabs only if changing editor.
        var existing = await Eval(Capture);
        if (existing.GetProperty("kind").GetString() != kind)
        {
            if (core == null) throw new InvalidOperationException("Studio not ready.");
            await core.ExecuteScriptAsync("Array.from(document.querySelectorAll('nav button')).find(b=>b.dataset.src===" + JsonSerializer.Serialize(route) + ").click()");
            bool ready = false;
            for (int i = 0; i < 100; i++)
            {
                await Task.Delay(100);
                try { ready = (await Eval(Capture)).GetProperty("kind").GetString() == kind; } catch (InvalidOperationException) { }
                if (ready) break;
            }
            if (!ready) throw new InvalidOperationException("HUD editor did not load.");
        }
        // JSON is a quoted string, never interpolated as executable source.
        var payload = JsonSerializer.Serialize(profile.GetRawText());
        await Eval("(() => {const p=JSON.parse(" + payload + ");" + Restore + "})()");
        if (kind == "timer")
        {
            // The original setup loader uses a FileReader. Wait for the resulting state before
            // making the native Add button available again.
            bool loaded = false;
            for (int i = 0; i < 60; i++)
            {
                await Task.Delay(50);
                var actual = await Eval(Capture);
                var expected = profile.GetProperty("state");
                var observed = actual.GetProperty("state");
                loaded = expected.EnumerateObject().All(pair => observed.TryGetProperty(pair.Name, out var value) &&
                    value.ValueKind == pair.Value.ValueKind && (value.ValueKind == JsonValueKind.String
                        ? value.GetString() == pair.Value.GetString()
                        : value.GetRawText() == pair.Value.GetRawText()));
                if (loaded) break;
            }
            if (!loaded) throw new InvalidDataException("The original editor could not restore this timer setup.");
        }
        status.Text = "Loaded profile: " + Path.GetFileNameWithoutExtension(picker.FileName);
    }

    private const string Restore = """
const g=id=>document.getElementById(id);
const str=v=>{if(typeof v!=='string'||v.length>2048)throw Error('Invalid profile text');return v};
const choice=(v,options)=>{if(!options.includes(v))throw Error('Invalid profile option');return v};
if(p.kind==='timer'){
 const s=p.state, clean={};
 for(const k of ['name1','name2','colorName1','colorName2','customDivision','sponsor'])clean[k]=str(s[k]);
 for(const k of ['color1','color2']){if(!/^#[0-9a-f]{6}$/i.test(s[k]))throw Error('Invalid color');clean[k]=s[k]}
 clean.division=choice(s.division,Array.from(g('division').options,o=>o.value));
 clean.round=choice(s.round,[1,2,3,4,5]);clean.roundLength=choice(s.roundLength,[3,5]);
 clean.layout=choice(String(s.layout),['3','5']);clean.width=Number(choice(String(s.width),Array.from(g('quality').options,o=>o.value)));
 if(typeof s.showSponsor!=='boolean')throw Error('Invalid sponsor setting');clean.showSponsor=s.showSponsor;
 const part=choice(p.part,['full','intro','hold','exit']);
 // Use the original setup loader, including its state sync and preview update.
 const dt=new DataTransfer();dt.items.add(new File([JSON.stringify(clean)],'setup.json',{type:'application/json'}));
 g('configFile').files=dt.files;g('configFile').dispatchEvent(new Event('change'));g('exportPart').value=part;
}else{
 const align=v=>choice(v,['start','middle','end']);
 const rank=r=>({mode:choice(r.mode,['number','champion','interim']),value:str(r.value)});
 const d=p.decision,t=p.tko;
 const nextD={left:str(d.left),center:str(d.center),right:str(d.right),leftAlign:align(d.leftAlign),centerAlign:align(d.centerAlign),rightAlign:align(d.rightAlign),rankL:rank(d.rankL),rankR:rank(d.rankR)};
 const nextT={first:str(t.first),last:str(t.last),handle:str(t.handle),method:str(t.method),nameAlign:align(t.nameAlign),handleAlign:align(t.handleAlign),methodAlign:align(t.methodAlign),rank:rank(t.rank),country:str(t.country)};
 if(typeof p.flagData!=='string'||p.flagData.length>15000000||!/^data:image\/png;base64,[A-Za-z0-9+/=]+$/.test(p.flagData))throw Error('Invalid embedded flag');
 Object.assign(D,nextD);Object.assign(T,nextT);flagData=p.flagData;switchTab(p.kind);
}
return true;
""";

    private async Task Add()
    {
        if (inbox == null || !Directory.Exists(inbox)) throw new InvalidOperationException("Open the studio from JackCraft to add a HUD to the timeline.");
        using var contextDoc = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(inbox, "context.json")));
        var context = contextDoc.RootElement.Clone();
        if (context.GetProperty("sequence").ValueKind == JsonValueKind.Null)
            throw new InvalidOperationException("Open a timeline in JackCraft and position its playhead first.");
        var setup = await Eval(Capture);
        string kind = setup.GetProperty("kind").GetString() ?? "";
        string dir = Path.Combine(inbox, Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        string[] parts = [];
        bool handedOff = false;
        try
        {
            pending = new(TaskCreationOptions.RunContinuationsAsynchronously);
            if (kind == "timer")
            {
                var part = setup.GetProperty("part").GetString();
                parts = part switch {
                    "full" => ["intro", "hold", "exit"],
                    "intro" => ["intro"], "hold" => ["hold"], "exit" => ["exit"],
                    _ => throw new InvalidDataException("Unknown export section.")
                };
                pendingPath = Path.Combine(dir, "render.zip");
                pendingName = "UFC_Timer_HUD_";
                status.Text = "Rendering original alpha frames…";
                await Eval("(() => {const b=document.getElementById('export');if(b.disabled)throw Error('An export is already running');b.click();return true})()");
            }
            else if (kind is "decision" or "tko")
            {
                pendingPath = Path.Combine(dir, "HUD.png");
                pendingName = "JackCraft_HUD_";
                status.Text = "Rendering transparent HUD…";
                // Rasterize the existing SVG with the same Chromium renderer and its embedded images.
                await Eval("""
(() => {
 const svg=tab==='decision'?svgDecision():svgTko();
 const url=URL.createObjectURL(new Blob([svg],{type:'image/svg+xml;charset=utf-8'}));
 const img=new Image();img.onload=()=>{const c=document.createElement('canvas');c.width=W;c.height=H;
 c.getContext('2d').drawImage(img,0,0);URL.revokeObjectURL(url);
 c.toBlob(b=>{if(!b)return;const a=document.createElement('a');a.href=URL.createObjectURL(b);a.download='JackCraft_HUD_Alpha.png';a.click();setTimeout(()=>URL.revokeObjectURL(a.href),5000)},'image/png')};
 img.onerror=()=>URL.revokeObjectURL(url);img.src=url;return true;
})()
""");
            }
            else throw new InvalidDataException("Unknown HUD type.");

            // Original timer progress and cancel still work. If export is cancelled or fails,
            // do not wait forever for a download that will never start.
            var task = pending.Task;
            var deadline = DateTime.UtcNow.AddMinutes(kind == "timer" ? 30 : 1);
            while (!task.IsCompleted && DateTime.UtcNow < deadline)
            {
                await Task.WhenAny(task, Task.Delay(500));
                if (kind == "timer" && !task.IsCompleted)
                {
                    try {
                        var state = await Eval("(() => ({disabled:document.getElementById('export').disabled,status:document.getElementById('status').textContent}))()");
                        var message = state.GetProperty("status").GetString() ?? "";
                        if (!state.GetProperty("disabled").GetBoolean() && (message.Contains("cancelled", StringComparison.OrdinalIgnoreCase) || message.Contains("failed", StringComparison.OrdinalIgnoreCase) || message.Contains("missing", StringComparison.OrdinalIgnoreCase)))
                            throw new IOException(message);
                    } catch (InvalidOperationException) { /* Original export may be navigating. */ }
                }
            }
            if (!task.IsCompleted) throw new TimeoutException("The HUD renderer did not finish. Try Add to Timeline again.");
            string rendered = await task;
            if (kind == "timer")
            {
                status.Text = "Preparing transparent timeline media…";
                int round = setup.GetProperty("state").GetProperty("roundLength").GetInt32();
                await Task.Run(() => ExtractTimer(rendered, dir, parts, round));
                File.Delete(rendered);
            }
            else ValidatePng(rendered);
            string ready = Path.Combine(dir, "ready.json");
            File.WriteAllText(ready + ".tmp", JsonSerializer.Serialize(new { context, kind, parts }));
            File.Move(ready + ".tmp", ready);
            handedOff = true;
            status.Text = "Waiting for JackCraft to import the HUD…";
            string ack = Path.Combine(dir, "ack.json");
            for (int i = 0; i < 240; i++)
            {
                if (File.Exists(ack))
                {
                    using var response = JsonDocument.Parse(File.ReadAllBytes(ack));
                    if (!response.RootElement.GetProperty("ok").GetBoolean())
                        throw new InvalidOperationException(response.RootElement.GetProperty("error").GetString());
                    status.Text = "HUD added to your timeline.";
                    return;
                }
                await Task.Delay(500);
            }
            throw new TimeoutException("HUD was rendered, but JackCraft did not acknowledge the import. Media is retained at " + dir);
        }
        finally {
            if (!handedOff && Directory.Exists(dir))
                try { Directory.Delete(dir, true); } catch (IOException) { /* Download may still be closing. */ }
        }
    }

    private static void ValidatePng(string path)
    {
        using var f = File.OpenRead(path);
        Span<byte> signature = stackalloc byte[8];
        f.ReadExactly(signature);
        if (!signature.SequenceEqual(new byte[] {137,80,78,71,13,10,26,10}))
            throw new InvalidDataException("Invalid rendered PNG.");
    }
    internal static bool SelfTest()
    {
        // A generated fixture, not studio artwork. Check ordered countdown extraction and
        // rejection of a missing frame. No WebView2 or installed studio required.
        string dir = Path.Combine(Path.GetTempPath(), "jackcraft-hud-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var png = Convert.FromBase64String("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==");
            string zip = Path.Combine(dir, "hold.zip");
            using (var archive = ZipFile.Open(zip, ZipArchiveMode.Create))
                for (int i = 0; i < 163; i++)
                {
                    using var stream = archive.CreateEntry($"hold/{i:D6}.png").Open();
                    stream.Write(png);
                }
            string valid = Path.Combine(dir, "valid");
            ExtractTimer(zip, valid, ["hold"], 3);
            if (!File.ReadAllBytes(Path.Combine(valid, "hold", "hold_000162.png")).SequenceEqual(png)) return false;
            using (var archive = ZipFile.Open(zip, ZipArchiveMode.Update)) archive.GetEntry("hold/000005.png")!.Delete();
            try { ExtractTimer(zip, Path.Combine(dir, "invalid"), ["hold"], 3); }
            catch (InvalidDataException) { return true; }
            return false;
        }
        finally { Directory.Delete(dir, true); }
    }

    internal static void ExtractTimer(string zipPath, string dir, string[] parts, int round)
    {
        if (round is not (3 or 5)) throw new InvalidDataException("Invalid round length.");
        using var zip = ZipFile.OpenRead(zipPath);
        var expected = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (string part in parts)
        {
            int count = part switch { "intro" => 540, "hold" => round * 60 - 18 + 1, "exit" => 108, _ => throw new InvalidDataException("Invalid section.") };
            Directory.CreateDirectory(Path.Combine(dir, part));
            for (int i = 0; i < count; i++)
                expected.Add($"{part}/{i:D6}.png", Path.Combine(dir, part, $"{part}_{i:D6}.png"));
        }
        long bytes = 0;
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var entry in zip.Entries)
        {
            if (entry.FullName.EndsWith("/") || entry.FullName is "SETUP.json" or "EXPORT_README.txt") continue;
            if (!expected.TryGetValue(entry.FullName, out string? target) || !seen.Add(entry.FullName))
                throw new InvalidDataException("Unexpected or duplicate HUD frame.");
            if (entry.Length <= 8 || entry.Length > 32 * 1024 * 1024 || (bytes += entry.Length) > 8L * 1024 * 1024 * 1024)
                throw new InvalidDataException("HUD frame export exceeds size limit.");
            entry.ExtractToFile(target);
            ValidatePng(target);
        }
        if (seen.Count != expected.Count) throw new InvalidDataException("The HUD frame export is incomplete.");
    }
}
