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
The transfer closes the removed span on its original track(s), then appends after the destination
group's last clip. Later material on those tracks is moved intact only if room is needed.
Unrelated tracks are not rippled. Transfers that would overlap existing material at the insertion
point, move a locked clip, or desynchronize another linked pair are refused without editing.
Separate clips that are no longer adjacent lose their shared transition; individual fades follow
the clip. Undo reverses the whole transfer. Group names are stored with the sequence in the project.
Previously unnamed groups (including HUD Studio imports and automatically copied groups) have a
generated group name; use Rename Group to give them a custom name.
