# FilmCraft Custom WIP

Based on FilmCraft v0.21.1. This is an unsigned experimental fork, not an official ArtCraft release.

## LUT Library
Open Window > LUT Library (also present in default Editing and Color workspaces). Import LUTs or Import folder. Files are validated and copied into the custom data directory's Global LUTs folder; identical file contents of the same format are reused. A folder import reads its immediate files, not nested folders. Select timeline video or adjustment clips and click a library entry to apply the creative look. Input LUT mode is optional. Applying embeds the LUT in the project through the existing project library.

## Media Converter
Open Window > Media Converter. Install a trusted FFmpeg distribution locally with libx264 and AAC, then either make ffmpeg available on PATH or use Locate FFmpeg. Choose media and convert to MP4/H.264/AAC. The converted files are separate files in the custom data directory's Converted Media folder; originals are never changed. Successful conversions are added automatically at the original playhead, on free tracks; when no sequence is open, the first imported media determines a new sequence. If you switch project or sequence during conversion, confirm the new destination in the converter panel. Failed files are reported; partially successful batches retain their successful outputs. This is an explicit conversion tool, not an automatic failure interceptor or a guarantee that corrupted files can be recovered. HDR-to-SDR tone mapping is not included.

## Automatic Captions
Open Window > Text, then Auto Captions. Download a local Whisper model from the included catalogue if needed. Select a model and generate captions from the timeline audio. FilmCraft's own Whisper implementation runs locally on CPU, rather than controlling the separate Whisper Desktop app. Model download and transcription currently run synchronously. Edit style in Captions, then switch to Profiles to save a named style or apply one to the selected track. Profiles contain static styling; they do not contain fonts themselves or caption animation presets.

## Isolation
The Windows custom data folder defaults to %APPDATA%\\FilmCraft Custom. Extract into a fresh folder, not over an official install or an old portable package. The official in-app updater and finish-update handler are disabled. Keep backups of media, projects, and the custom data directory. No production certification until Windows GUI and representative media tests pass.

## UFC HUD Studio
Open Window > UFC HUD Studio > Open UFC HUD Studio. This dockable launcher opens a dedicated native Windows WebView2 window (not an embedded egui tab). On first use select the original October 16 Rank Swatch Adjustment ZIP. The host verifies all 19 files against SHA-256 hashes from the approved archive and copies them without modification into the custom data directory. Original files, assets, JSZip, SVG exports, flags, rank artwork, animation and timer PNG export stay unchanged. A persistent browser profile retains local storage; the original standalone browser profile is not migrated. The original ProRes batch script remains available in the extracted studio folder and still requires FFmpeg on PATH. No automatic timeline insertion of HUD exports has been added. Requires Windows Edge WebView2 Runtime. The ZIP is user-supplied at setup, not redistributed in the public fork. Graphical rendering and actual downloads need Windows testing.

## Named timeline groups
Select clips and choose Group (or Ctrl+G) to name a group. Right-click any individual timeline
clip and choose Send to Group to append it to a named group in the same sequence. Linked audio/video
partners travel together when linked selection is enabled; the rest of the old group does not.
A normal left-click selects the whole group; right-click isolates the exact grouped member without
ungrouping it (dedicated trim tools still have edit-point menus). The transfer works on any timeline
clip, including adjustment layers and graphics, and closes the removed span as far as safe, then
appends after the destination group's last clip. Linked followers on other tracks move together as
needed; if a linked partner cannot move earlier without a collision, a partial gap remains and a
status message explains why. Existing clips are never trimmed or overwritten; locked tracks and
existing destination members are protected when making room.
Separate clips that are no longer adjacent lose their shared transition; individual fades follow
the clip. Undo reverses the whole transfer. Group names are stored with the sequence in the project.
Previously unnamed groups (including HUD Studio imports and automatically copied groups) have a
generated group name; use Rename Group to give them a custom name.

## Optional gap closure after moving clips
A regular timeline clip move that leaves a bounded empty span offers **Close gaps** on the
Timeline toolbar (also Sequence > Close Gaps From Last Move). Choose **Keep** or continue
editing to leave the gaps in place. Only time vacated by the last move is removed, not unrelated
blank spaces. Linked picture and audio remain synchronized, locked tracks are respected, and
closing gaps is a separate undoable edit. If the gaps cannot safely be closed, the editor explains why.

## JackCraft Content Studio

Open **Window > Content Studio** or switch to the **Content Studio** workspace. The new
panel uses the existing editor and export engine. Its inbox, profiles, publication queue,
downloads and exports are persistent in the custom data directory under `Content Studio`.
Source files are never deleted automatically. Windows is required for the account bridge.

* **Accounts:** connect Twitch with a registered public/device-flow Twitch app Client ID and
  follow the browser authorization. Connect YouTube with a Google Desktop OAuth client JSON
  file from your own configured developer project. For Instagram, use an authorized
  Instagram professional account token with content-publishing permission; for Facebook,
  use the Page access token and ID with Reels publishing permissions. These developer
  accounts and permissions must first be set up and authorized by the owner. The bridge
  stores credentials under Windows DPAPI CurrentUser; never send tokens in chat. Kick
  currently validates the account only; download paths use authorized local recordings.
  TikTok is explicitly a manual upload handoff, not an automated private posting tool.
* **Inbox / VODs:** Twitch clips from the connected broadcaster can be synced manually or
  periodically while JackCraft is open. The official clip download and VOD-clip endpoints
  require the applicable broadcaster/editor permission. VODs can also be imported locally
  and trimmed to a selected time range. OBS requires the local v5 WebSocket server enabled
  and replay buffer already running. A watched local folder finds stable video recordings
  without deleting or changing originals. Local files may be added manually as well.
* **Profiles:** save the current sequence size/rate and selected picture/audio edit stack,
  including the portable static grading look and first caption track style, or create a
  fresh vertical profile. The selected clip must be footage for a useful recipe. The
  preparation action creates a separate, editable sequence inside the current project.
  Fill/fit, optional Whisper transcription, editable captions and transcript-pause removal
  are supported. Download the chosen speech model first; review all automatically edited
  cuts/captions. Recognition uses the existing engine, not a new GPU transcription system.
  Captured effects follow existing edit-copy semantics and grades are static snapshots.
  Full multi-layer sequence templates, music beds, overlay transitions and destination
  analytics/semantic AI highlight selection are not implemented.
* **Publish:** render to MP4, review the result, choose connected destinations and enter
  metadata. Queue jobs and explicitly approve before uploading. Supported API destinations
  are YouTube (including its native scheduled publication), Instagram Reels and Facebook
  Reels. TikTok opens the manual upload destination. Platform approval, account type,
  media specs and API limits apply. Successful submission is distinct from final platform
  processing. Interrupted or uncertain uploads require manual reconciliation to avoid
  duplicate posts. The calendar tracks scheduled YouTube jobs and the local publishing
  history, not unattended scheduling when the editor is closed.
* Platform operations require live owner-authorized account testing after the Windows build.
  No credentials or published test posts are included in the automated build.

## Social account profiles and transparent media

The Content Studio now has a **Social account profile** selector above all tabs.
Existing Content Studio credentials, queue, editing profiles and media remain at the old
location under the default **My Socials** profile; existing project media references are
not moved. Expand **Manage social account profiles** to create or rename profiles.
Each additional profile owns its own DPAPI-encrypted account credentials, inbox, watch
folder, editable recipes, completed/scheduled publishing records and queue. Only the
active profile syncs or publishes; switching is blocked while an upload, export or
account request is running, and the current unsaved queue is committed before switching.
Profiles organize accounts within a Windows login; they are not separate OS security
boundaries. Never share a different person's account credentials without their consent.

Account setup: open the **Accounts** tab in the correct profile, expand **Account setup
guide**, and follow the official developer dashboard links. Twitch and YouTube use
the existing authorized browser flows; KICK now also accepts a locally registered developer
Client ID and masked Client Secret and runs OAuth with PKCE using the exact redirect
`http://localhost:47831/callback`, requesting only `user:read`. The original manual
KICK token entry remains available. Individual **Test connection** buttons verify the
saved account identity or local OBS connection without uploading anything. Instagram
and Facebook still require owner-authorized professional/Page tokens respectively.
Save a TikTok handle per profile to identify the intended account for manual handoff.
No actual tokens/secret files or personal account data are embedded in a build.
Developer application registration, consent, and live platform tests are performed by
the account owner on their own computer; KICK remains metadata-only, and TikTok is manual.

The Media Converter now uses local FFprobe's pixel format alpha flag and relevant
container hints rather than assuming all video is opaque. Opaque footage remains
H.264/AAC MP4. Transparent or uncertain formats default to ProRes 4444 MOV with
an alpha plane; an explicit **Always use ProRes 4444** option is available. Output
alpha format is probed before insertion; original sources are never overwritten.
Requires both FFmpeg and FFprobe. Source alpha lost in an earlier flattened MP4
cannot be recovered. Colour/HDR and proprietary or unsupported alpha codec variants
must still be checked against source footage. Native QuickTime imports now additionally
decode Animation RLE (16/24/32-bit, including ARGB delta frames and seeking) and PNG
video samples with alpha, using the same editor playback and compositing engine.
Existing native H.264/HEVC/ProRes MOV support remains. MOV is a container and not every
possible codec is supported natively. Synthetic FFmpeg-created transparent test movies
verify exact alpha for Animation/PNG and near-original alpha for ProRes; the converter
test makes and converts an actual transparent file, then decodes it in FilmCraft.
